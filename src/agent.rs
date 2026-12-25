//! One agent runs on every worker. It guards the protected machines of its own worker, and takes over those of a worker
//! whose agent has gone silent.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tokio::time::{interval, sleep, timeout};
use virtax::{
    Client, Conflict, Device, DiskId, Error, Health, HostTarget, Machine, MachineHandle, MachineId, Member, Missing,
    NodeName, Overcommit, Phase, Point, PointId, PointState, Target, Worker,
};

use crate::flows;
use crate::hold::{self, Hold, Passed, tap_name};

/// The label that asks for protection: `understudy=on`. The machine a takeover makes has it too.
const LABEL: &str = "understudy";
/// What the label says on a machine whose place another one took.
const REPLACED: &str = "replaced";

// Labels of a point: the epoch it ends, the worker it was taken on, and that server's start.
const EPOCH: &str = "understudy.epoch";
const AT: &str = "understudy.at";
const BOOT: &str = "understudy.boot";
// Labels of a machine that took another one's place, beside `AT` and `BOOT`: that machine, and the point it goes on from.
const FROM: &str = "understudy.from";
const POINT: &str = "understudy.point";

const PORT: u16 = 7415;
const BEAT: Duration = Duration::from_millis(200);
const LOOK: Duration = Duration::from_millis(250);
/// The longest a control node may take to answer a look.
const ANSWER: Duration = Duration::from_secs(5);
/// The longest a point may take to be safe. After that this server cannot let anything out, and another one had better try.
const SAFE: Duration = Duration::from_secs(20);
/// What the last opening of a hold set off, such as the next question of a client, shall be answered in the next epoch: a
/// machine held still for its point just as it begins to answer would make the client wait for one epoch more. So the
/// epoch waits for the answer to begin, at most the first span, and then for a moment as long as the second one without
/// a packet, at most the third.
const GATHER: [Duration; 3] = [Duration::from_millis(250), Duration::from_millis(10), Duration::from_millis(100)];
/// How long this worker may take to begin or to end a machine before it counts as stuck.
const STUCK: Duration = Duration::from_secs(30);
/// What was wrong each time that happened (docs/correctness.md, "Two failures in a row").
const STANDS_STILL: &str =
    "after a power cut virtax 0.1.18 did not always bring a worker up to date: start virtax-control again";

pub struct Settings {
    pub worker: NodeName,
    /// How long an agent may be silent before its machines are taken over.
    pub patience: Duration,
    /// How long a machine that sends nothing goes without a new point.
    pub rest: Duration,
    /// For the lab alone: hold nothing and take a point this often, to see what the hold is for.
    pub no_hold: Option<Duration>,
    /// For the lab alone: wait this long between the last look at the machine and the opening of the hold, the moment in
    /// which a cut is nastiest.
    pub late: Duration,
}

struct Agent {
    client: Client,
    settings: Settings,
    /// This start of this server, as its kernel names it.
    boot: String,
    /// The machines a task of this agent looks after.
    busy: Mutex<HashSet<MachineId>>,
    /// Where the agents of the other workers are, and when each was last heard.
    others: Mutex<HashMap<NodeName, (SocketAddr, Instant)>>,
    /// Since when the control node has answered without a break, and when it last did.
    answered: Mutex<Option<(Instant, Instant)>>,
    /// Whether points of this worker's machines become safe.
    well: AtomicBool,
    /// Since when this worker has not ended a machine it should have.
    ending: Mutex<Option<Instant>>,
}

pub async fn run(client: Client, settings: Settings) -> Result<()> {
    let agent = Arc::new(Agent {
        client,
        settings,
        boot: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim().to_owned(),
        busy: Mutex::default(),
        others: Mutex::default(),
        answered: Mutex::default(),
        well: AtomicBool::new(true),
        ending: Mutex::default(),
    });
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
    tokio::spawn(Arc::clone(&agent).beat(socket));
    loop {
        let began = Instant::now();
        let looked = timeout(ANSWER, agent.look()).await.context("no answer in time").flatten();
        if let Err(error) = &looked {
            eprintln!("the control node: {error:#}");
        }
        agent.note(looked.is_ok(), began);
        sleep(LOOK).await;
    }
}

/// What has passed the taps of all these holds.
fn passed(holds: &[Hold]) -> Result<Passed> {
    holds.iter().try_fold(Passed::default(), |sum, hold| Ok(sum + hold.passed()?))
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Agent {
    /// Tells the other agents that this one is there and can do its work, and hears them. One that cannot let out what its
    /// machines send says nothing, so that somebody else takes them.
    async fn beat(self: Arc<Self>, socket: UdpSocket) {
        let mut beat = interval(BEAT);
        let mut byte = [0; 1];
        loop {
            tokio::select! {
                _ = beat.tick() => {
                    let answered = lock(&self.answered).is_some_and(|(_, last)| last.elapsed() < self.settings.patience);
                    if answered && self.well.load(Ordering::Relaxed) {
                        let all: Vec<SocketAddr> = lock(&self.others).values().map(|(at, _)| *at).collect();
                        for at in all {
                            let _ = socket.send_to(&[1], at).await;
                        }
                    }
                }
                heard = socket.recv_from(&mut byte) => {
                    if let Ok((_, from)) = heard {
                        for (_, last) in lock(&self.others).values_mut().filter(|(at, _)| *at == from) {
                            *last = Instant::now();
                        }
                    }
                }
            }
        }
    }

    /// Notes whether the control node answered a look that `began` then. An answer that took longer than the others may be
    /// silent ends a time without a connection: this agent may not have heard them either, so it begins to listen anew.
    fn note(&self, answered: bool, began: Instant) {
        let now = Instant::now();
        let mut noted = lock(&self.answered);
        let before = noted.filter(|_| now - began < self.settings.patience);
        *noted = answered.then(|| (before.map_or(now, |(since, _)| since), now));
    }

    /// Whether the agent of `worker` has been silent for longer than it may, all of which time this one was connected.
    fn silent(&self, worker: &NodeName) -> bool {
        let patience = self.settings.patience;
        lock(&self.answered).is_some_and(|(since, _)| since.elapsed() > patience)
            && lock(&self.others).get(worker).is_some_and(|(_, last)| last.elapsed() > patience)
    }

    async fn look(self: &Arc<Self>) -> Result<()> {
        for worker in self.workers().await? {
            if worker.name != self.settings.worker {
                let at = SocketAddr::new(worker.at.parse()?, PORT);
                lock(&self.others).entry(worker.name).or_insert((at, Instant::now())).0 = at;
            }
        }
        let mut guarded = false;
        let protected = self.client.machines().list().label(LABEL, "on").await?;
        for machine in protected.clone() {
            if lock(&self.busy).contains(&machine.id) {
                guarded = true;
                continue;
            }
            let runs = (machine.phase, machine.wanted) == (Phase::Running, Phase::Running);
            let fenced = nets(&machine).is_empty();
            if !fenced && matches!(machine.wanted, Phase::Stopped | Phase::Hibernated) {
                // Somebody stopped it on purpose. What it is when it runs again has nothing to do with its last point.
                self.drop_points(&machine).await?;
            } else if machine.on.as_ref() == Some(&self.settings.worker) && !fenced && runs {
                guarded = true;
                let closed = taps(&machine).iter().all(|tap| hold::is_closed(tap));
                let restarted = !closed && self.restarted(&machine).await?;
                self.tend(machine, move |agent, machine| async move {
                    if restarted { agent.take_over(machine).await } else { agent.guard(machine, None).await }
                });
            } else if fenced && machine.wanted == Phase::Stopped
                || machine.on.as_ref().is_some_and(|on| self.silent(on))
            {
                self.tend(machine, |agent, machine| async move { agent.take_over(machine).await });
            }
        }
        if !guarded {
            self.well.store(true, Ordering::Relaxed);
        }
        for machine in self.client.machines().list().on(self.settings.worker.clone()).await? {
            // Nobody asks for its protection any more.
            let asks = machine.labels.get(LABEL).is_some_and(|label| label == "on" || label == REPLACED);
            let taps = taps(&machine);
            if !asks && !lock(&self.busy).contains(&machine.id) && taps.iter().any(|tap| hold::is_closed(tap)) {
                self.drop_points(&machine).await?;
                taps.iter().try_for_each(|tap| hold::open(tap))?;
            }
        }
        let mut ending = false;
        for machine in self.client.machines().list().label(LABEL, REPLACED).await? {
            ending |= machine.on.as_ref() == Some(&self.settings.worker) && machine.phase != Phase::Stopped;
            let handle = self.client.machine(machine.id);
            if machine.wanted != Phase::Stopped {
                handle.stop().force().await?;
            } else if machine.phase == Phase::Stopped {
                // Its worker is back and has ended it. Its disks stay: what it wrote after its last point is on them alone.
                // A point of it that is left is some machine's last resort or nobody's.
                for point in self.client.points().list().of(handle.id().clone()).await? {
                    let needed = protected
                        .iter()
                        .any(|machine| machine.labels.get(POINT).is_some_and(|of| of == point.id.as_ref()));
                    if point.labels.contains_key(EPOCH) && !needed {
                        self.remove_point(point.id).await?;
                    }
                }
                match handle.remove().await {
                    Ok(_) | Err(Error::Conflict(Conflict::WrongPhase { .. }) | Error::Missing(_)) => {}
                    Err(error) => return Err(error).context("a replaced machine is not removed"),
                }
            }
        }
        let mut since = lock(&self.ending);
        *since = ending.then(|| since.unwrap_or_else(Instant::now));
        if since.is_some_and(|since| since.elapsed() > STUCK) {
            eprintln!("this worker has not ended a machine for {STUCK:?}; {STANDS_STILL}");
            *since = None;
        }
        Ok(())
    }

    /// Looks after `machine` in a task of its own, one at a time.
    fn tend<F: Future<Output = Result<()>> + Send>(
        self: &Arc<Self>,
        machine: Machine,
        work: impl FnOnce(Arc<Self>, Machine) -> F + Send + 'static,
    ) {
        let agent = Arc::clone(self);
        let id = machine.id.clone();
        lock(&self.busy).insert(id.clone());
        tokio::spawn(async move {
            if let Err(error) = work(Arc::clone(&agent), machine).await {
                eprintln!("{id}: {error:#}");
                sleep(Duration::from_secs(1)).await;
            }
            lock(&agent.busy).remove(&id);
        });
    }

    async fn workers(&self) -> Result<Vec<Worker>> {
        let members = self.client.nodes().await?.members.into_iter();
        Ok(members
            .filter_map(|member| if let Member::Worker(worker) = member { Some(*worker) } else { None })
            .collect())
    }

    /// Holds what `machine` sends, and lets out each epoch once a point that covers it is safe, for as long as the
    /// machine is protected and here. `held` are its holds, if they were closed before it said anything.
    async fn guard(&self, machine: Machine, held: Option<Vec<Hold>>) -> Result<()> {
        let taps = taps(&machine);
        let ended = self.guard_while_here(machine, held).await;
        for tap in taps.iter().filter(|tap| !Path::new("/sys/class/net").join(tap).exists()) {
            hold::forget(tap)?;
        }
        ended
    }

    async fn guard_while_here(&self, machine: Machine, held: Option<Vec<Hold>>) -> Result<()> {
        let handle = self.client.machine(machine.id.clone());
        let nets = nets(&machine);
        let taps = taps(&machine);
        let holds = match held {
            Some(holds) => holds,
            None if self.settings.no_hold.is_some() => Vec::new(),
            None => {
                if !taps.iter().all(|tap| hold::is_closed(tap)) {
                    // It may have said anything since its last point, so it must not be taken back to it.
                    self.drop_points(&machine).await?;
                }
                taps.iter().map(|tap| Hold::close(tap)).collect::<Result<_>>()?
            }
        };
        let [think, quiet, longest] = GATHER;
        let mut opened = passed(&holds)?;
        let mut points = self.points_of(&machine).await?;
        let mut epoch = points.iter().map(epoch_of).max().unwrap_or(0);
        println!("{}: guarded from epoch {}", machine.id, epoch + 1);
        let mut before = None;
        loop {
            let rested = Instant::now();
            if let Some(pace) = self.settings.no_hold {
                sleep(pace).await;
            }
            while !holds.is_empty() && before == Some(passed(&holds)?.sent) && rested.elapsed() < self.settings.rest {
                sleep(Duration::from_millis(1)).await;
            }
            let gathering = Instant::now();
            while passed(&holds)?.owes(opened) && gathering.elapsed() < think {
                sleep(Duration::from_millis(1)).await;
            }
            let gathering = Instant::now();
            let mut last = (passed(&holds)?, Instant::now());
            while !holds.is_empty() && last.1.elapsed() < quiet && gathering.elapsed() < longest {
                sleep(Duration::from_millis(1)).await;
                let now = passed(&holds)?;
                if now != last.0 {
                    last = (now, Instant::now());
                }
            }
            epoch += 1;
            before = Some(passed(&holds)?.sent);
            // The mark comes before the point is asked for. So everything it closes in was sent before the machine was
            // held still for the point, and the point covers it.
            for hold in &holds {
                hold.mark()?;
            }
            let asked = Instant::now();
            // Labels given to a point replace the machine's, so they are all given.
            let asking = handle.capture().labels(machine.labels.clone()).label(EPOCH, epoch.to_string());
            let point = asking.label(AT, self.settings.worker.as_ref()).label(BOOT, &self.boot).await?;
            let taken = asked.elapsed();
            let safe = match timeout(SAFE, self.client.point(point.id.clone()).ready()).await {
                Ok(safe) => safe?,
                Err(_) => {
                    self.well.store(false, Ordering::Relaxed);
                    let why = handle.get().await?.waiting.unwrap_or_default();
                    let _ = self.client.point(point.id).remove().await;
                    bail!("epoch {epoch} is not safe after {SAFE:?}, so nothing is let out: {why}");
                }
            };
            if !is_safe(&safe) {
                bail!("the point of epoch {epoch} is no good: {:?} {:?}", safe.state, safe.doubtful);
            }
            let ready = asked.elapsed();
            // The machine has a safe point of its own now, so nobody may go on from a point of the machines before it any
            // more, also no agent that is late. They go before the look, or one could be used behind it (src/model.rs).
            let (own, earlier): (Vec<_>, Vec<_>) = points.into_iter().partition(|point| point.of == machine.id);
            points = own;
            for old in earlier {
                self.remove_point(old.id).await?;
            }
            // First the point, then the machine. A machine that has its nets now had them when the point became ready, so
            // a takeover, which begins by taking the nets away, finds this point.
            let now = handle.get().await?;
            if now.on.as_ref() != Some(&self.settings.worker) || self::nets(&now).is_empty() {
                bail!("another machine or another worker has its place; it is not heard after epoch {}", epoch - 1);
            }
            if self::nets(&now) != nets {
                // A net that came later was not held until now. Its machine is guarded anew, with all its nets.
                self.drop_points(&now).await?;
                bail!("its nets are others now");
            }
            if !self.settings.late.is_zero() {
                println!("{}: epoch {epoch} confirmed, let out in {:?}", machine.id, self.settings.late);
                sleep(self.settings.late).await;
            }
            opened = passed(&holds)?;
            for hold in &holds {
                hold.let_go()?;
            }
            self.well.store(true, Ordering::Relaxed);
            let out = asked.elapsed();
            println!(
                "{}: epoch {epoch} safe in {out:.0?}, asked for in {taken:.0?}, ready after {ready:.0?}",
                machine.id
            );
            for old in std::mem::replace(&mut points, vec![point]) {
                self.remove_point(old.id).await?;
            }
            if now.labels.get(LABEL).map(String::as_str) != Some("on") {
                self.drop_points(&machine).await?;
                return taps.iter().try_for_each(|tap| hold::open(tap));
            }
        }
    }

    /// Starts `old` again on this worker from its newest safe point, and guards it. Its worker is silent, or it is this one,
    /// which lost its power and has started the machine from its disks, or an earlier takeover was cut short.
    async fn take_over(&self, old: Machine) -> Result<()> {
        let began = Instant::now();
        let protected = self.client.machines().list().label(LABEL, "on").await?;
        let new = protected
            .into_iter()
            .find(|machine| machine.labels.get(FROM).is_some_and(|from| *from == old.id.to_string()));
        let new = match new {
            Some(new) if new.on.as_ref() != Some(&self.settings.worker) => return Ok(()),
            Some(new) => new,
            None if self.went_on(&old).await? => return Ok(()),
            None => {
                let mut copies = Vec::new();
                match self.replace(&old, &mut copies).await {
                    Ok(new) => new,
                    Err(error) => {
                        for disk in copies {
                            let _ = self.client.disk(disk).remove().await;
                        }
                        return Err(error);
                    }
                }
            }
        };
        self.succeed(&old, new, began).await
    }

    /// Whether another machine went on from a point of `old`, although the one made in its place is no longer there: that
    /// one was taken over in turn before it was done. The last one leads here what is public of all of them.
    async fn went_on(&self, old: &Machine) -> Result<bool> {
        let points = self.client.points().list().of(old.id.clone()).await?;
        let all = self.client.machines().list().await?;
        Ok(all.iter().any(|machine| {
            let from = label(&machine.labels, POINT);
            points.iter().any(|point| from == Some(point.id.as_ref()))
        }))
    }

    /// The machines that `new` stands for: `old`, and when that one had no point of its own yet, the others that went on from
    /// the same point, down to the machine it was taken of.
    async fn stands_for(&self, old: &Machine, new: &Machine) -> Result<Vec<MachineId>> {
        let mut all = vec![old.id.clone()];
        if let Some(from) = new.labels.get(POINT) {
            let same = self.client.machines().list().label(POINT, from).await?;
            all.extend(same.into_iter().map(|machine| machine.id));
            match self.client.point(PointId::from(from.clone())).get().await {
                Ok(point) => all.push(point.of),
                // `new` has let something out, so all of this was done before.
                Err(Error::Missing(_)) => {}
                Err(error) => return Err(error).context("the point it goes on from is not known"),
            }
        }
        all.retain(|id| *id != new.id);
        Ok(all)
    }

    /// Makes the machine that carries on in the place of `old`. `copies` are the disks made for it on the way.
    async fn replace(&self, old: &Machine, copies: &mut Vec<DiskId>) -> Result<Machine> {
        let mut point = self.newest_safe(old).await?.context("there is no safe point to go on from")?;
        if old.on.as_ref() != Some(&self.settings.worker) && !self.has_room(old).await? {
            bail!("this worker has no room for it");
        }
        println!("{}: taken over from epoch {}", old.id, epoch_of(&point));
        // Copied before the fence, so that as little as possible is left to do while its public ports lead nowhere.
        let mut disks = self.copy_disks(old, &point, copies).await?;
        // The fence. From here on nothing the old machine sends is ever let out (see `guard`), and its addresses are free.
        let handle = self.client.machine(old.id.clone());
        for net in nets(old) {
            match handle.unplug(&net).await {
                Ok(_) | Err(Error::Missing(Missing::NoSuchDevice { .. })) => {}
                Err(error) => return Err(error).context("its net is not unplugged"),
            }
        }
        while !nets(&handle.get().await?).is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
        handle.stop().force().await?;
        // Read after the fence, so that every point an epoch was let out for is there to be found.
        let newest = self.newest_safe(old).await?.context("its safe point is gone")?;
        if newest.id != point.id {
            for disk in copies.drain(..) {
                self.client.disk(disk).remove().await?;
            }
            point = newest;
            disks = self.copy_disks(old, &point, copies).await?;
        }
        let began = Instant::now();
        loop {
            match self.start(old, &point, &disks).await {
                // The room of a machine that ends on this very worker is free a moment later.
                Err(Error::Exhausted(_)) if began.elapsed() < Duration::from_secs(10) => {
                    sleep(Duration::from_millis(100)).await;
                }
                made => return made.context("no machine is made in its place"),
            }
        }
    }

    /// Copies of the disks `point` froze, by the names it has for them.
    async fn copy_disks(
        &self,
        old: &Machine,
        point: &Point,
        copies: &mut Vec<DiskId>,
    ) -> Result<HashMap<String, DiskId>> {
        let mut disks = HashMap::new();
        for disk in &point.disks {
            let copy = self.client.disk(disk.disk.clone()).copy().name(format!("{}-{}", old.name, disk.name)).await?;
            copies.push(copy.id.clone());
            disks.insert(disk.name.clone(), copy.id);
        }
        Ok(disks)
    }

    /// A machine that carries on from `point` with the devices it names: its addresses, and `disks`.
    async fn start(&self, old: &Machine, point: &Point, disks: &HashMap<String, DiskId>) -> Result<Machine, Error> {
        let disk = |name: &str| disks.get(name).cloned().unwrap_or_else(|| DiskId::from(String::new()));
        let mut making = self.client.machines().create_from_point(point.id.clone(), disk("boot"));
        making = making.name(&old.name).on(self.settings.worker.clone());
        for (key, value) in &old.labels {
            making = making.label(key, value);
        }
        making = making.label(FROM, old.id.to_string()).label(POINT, point.id.to_string());
        making = making.label(AT, self.settings.worker.as_ref()).label(BOOT, &self.boot);
        for device in &point.shape.devices {
            making = match device {
                Device::Net(net) => making.net(net.clone()),
                Device::Block(block) if block.is_boot() => making,
                Device::Block(block) => {
                    let mut block = block.clone();
                    block.disk = disk(&block.name);
                    making.block(block)
                }
            };
        }
        making.await
    }

    /// Gives `new` the place of `old`: its hold before its first packet, then what is public, and its callers.
    async fn succeed(&self, old: &Machine, new: Machine, began: Instant) -> Result<()> {
        // It is somebody's already when an earlier takeover got this far.
        let mine = lock(&self.busy).insert(new.id.clone());
        let done = self.succeed_as(old, &new, began, mine).await;
        let guarded = match done {
            Ok(held) if mine => self.guard(new.clone(), held).await,
            done => done.map(|_| ()),
        };
        if mine {
            lock(&self.busy).remove(&new.id);
        }
        guarded
    }

    async fn succeed_as(&self, old: &Machine, new: &Machine, began: Instant, mine: bool) -> Result<Option<Vec<Hold>>> {
        let mut held = None;
        if mine && self.settings.no_hold.is_none() {
            let holds = Self::close_early(&taps(new)).await?;
            let early = passed(&holds)?.sent.packets;
            println!("{}: its hold is closed after {} ms and {early} packets", new.id, began.elapsed().as_millis());
            held = (early == 0).then_some(holds);
            if held.is_none() {
                self.drop_points(new).await?;
            }
        }
        let olds = self.stands_for(old, new).await?;
        let ports = self.lead_to(&olds, new).await?;
        let handle = self.client.machine(new.id.clone());
        if nets(&handle.get().await?).is_empty() {
            // It was taken over meanwhile. What was led to it just now is led on, if its successor looked before that.
            let protected = self.client.machines().list().label(LABEL, "on").await?;
            let same =
                |next: &&Machine| label(&next.labels, POINT) == label(&new.labels, POINT) && !nets(next).is_empty();
            if let Some(next) = protected.iter().find(same) {
                self.lead_to(std::slice::from_ref(&new.id), next).await?;
            }
            bail!("another machine has its place already");
        }
        for old in olds {
            match self.client.machine(old).update().label(LABEL, REPLACED).await {
                Ok(_) | Err(Error::Missing(_)) => {}
                Err(error) => return Err(error).context("a replaced machine is not marked"),
            }
        }
        timeout(Duration::from_secs(60), handle.until(Phase::Running)).await.context("it does not run")??;
        if !ports.is_empty() {
            // The machine runs a moment before its init answers. Until the first point of `guard` all it says is held.
            let mut callers = self.carry_callers(&handle, new, &ports).await;
            while callers.is_err() && began.elapsed() < Duration::from_secs(15) {
                sleep(Duration::from_millis(50)).await;
                callers = self.carry_callers(&handle, new, &ports).await;
            }
            match callers {
                Ok(n) => println!(
                    "{}: in the place of {} after {} ms; {n} callers",
                    new.id,
                    old.id,
                    began.elapsed().as_millis()
                ),
                Err(error) => {
                    eprintln!("{}: its callers are not known, and their connections may end: {error:#}", new.id)
                }
            }
        }
        Ok(held)
    }

    /// Closes the holds of a machine that starts here, as soon as its taps are there.
    async fn close_early(taps: &[String]) -> Result<Vec<Hold>> {
        let began = Instant::now();
        while !taps.iter().all(|tap| Path::new("/sys/class/net").join(tap).exists()) {
            if began.elapsed() > STUCK {
                bail!("the machine in its place does not start here; {STANDS_STILL}");
            }
            sleep(Duration::from_millis(1)).await;
        }
        taps.iter().map(|tap| Hold::close(tap)).collect()
    }

    /// Leads what is public of `olds` to `new`. Answers the ports of the machine that public ports lead to.
    async fn lead_to(&self, olds: &[MachineId], new: &Machine) -> Result<Vec<u16>> {
        let mut ports = Vec::new();
        for port in self.client.ports().list().await? {
            let Some(to) = port.to else { continue };
            if olds.contains(&to.machine) {
                self.client.port(port.id).point(Some(Target::new(new.id.clone(), to.net, to.port))).await?;
            } else if to.machine != new.id {
                continue;
            }
            ports.push(to.port);
        }
        for host in self.client.hosts().list().await? {
            if let Some(to) = host.to.filter(|to| olds.contains(&to.machine)) {
                self.client.host(host.id).point(HostTarget::new(new.id.clone(), to.port)).await?;
            }
        }
        Ok(ports)
    }

    /// Tells this worker by which ingress node the callers of `new` came in. With several, one of them: the worker learns
    /// the right one from a caller's next packet, and until then any of them writes the public address on an answer.
    async fn carry_callers(&self, handle: &MachineHandle, new: &Machine, ports: &[u16]) -> Result<usize> {
        let nodes = self.client.nodes().await?;
        let ingress = nodes.members.into_iter().find_map(|member| match member {
            Member::Ingress(ingress) if ingress.health == Health::Alive => Some(ingress.at),
            _ => None,
        });
        let ingress = ingress.context("no ingress node is alive")?.parse()?;
        let mut callers = 0;
        for address in new.shape.nets().filter_map(|net| net.address.as_ref()) {
            callers += timeout(ANSWER, flows::carry(handle, address.parse()?, ports, ingress)).await??;
        }
        Ok(callers)
    }

    /// Whether this worker can take a machine of the size of `machine`, as far as its figures say. virtax has the last word,
    /// but after the fence.
    async fn has_room(&self, machine: &Machine) -> Result<bool> {
        let me = self.workers().await?.into_iter().find(|worker| worker.name == self.settings.worker);
        let Some((given, total)) = me.as_ref().and_then(|me| me.memory_given.zip(me.memory_total)) else {
            return Ok(true);
        };
        let times = match me.and_then(|me| me.overcommit) {
            Some(Overcommit::Times(times)) => times,
            _ => 1.0,
        };
        Ok((given.whole() + machine.shape.memory.whole()) as f64 <= total.whole() as f64 * times)
    }

    /// Whether `machine`, which runs here with no hold, was started from its disks because this server had lost its power:
    /// its newest safe point is of an earlier start of the server.
    async fn restarted(&self, machine: &Machine) -> Result<bool> {
        let Some(point) = self.newest_safe(machine).await? else { return Ok(false) };
        let taken_by = if point.of == machine.id { &point.labels } else { &machine.labels };
        Ok(taken_by.get(BOOT) != Some(&self.boot))
    }

    /// The points taken of `machine` here, and the ones of the machine whose place it took.
    async fn points_of(&self, machine: &Machine) -> Result<Vec<Point>> {
        let mut points = self.client.points().list().of(machine.id.clone()).await?;
        if let Some(from) = machine.labels.get(FROM) {
            points.extend(self.client.points().list().of(MachineId::from(from.clone())).await?);
        }
        // After two failures in a row it goes on from a point of the machine before that one, which may have others too.
        if let Some(from) = machine.labels.get(POINT)
            && points.iter().all(|point| point.id.as_ref() != from)
        {
            match self.client.point(PointId::from(from.clone())).get().await {
                Ok(point) => points.extend(self.client.points().list().of(point.of).await?),
                Err(Error::Missing(_)) => {}
                Err(error) => return Err(error).context("the point it goes on from is not known"),
            }
        }
        points.retain(|point| point.labels.contains_key(EPOCH));
        Ok(points)
    }

    /// The newest point `machine` may be taken back to: nothing it said after that point was let out. That is so for the
    /// points taken on the worker it is on. Until it has one there, it is so for the point it was made from, on the worker
    /// it was made on.
    async fn newest_safe(&self, machine: &Machine) -> Result<Option<Point>> {
        let mut points = self.points_of(machine).await?;
        points.retain(|point| is_safe(point) && point.shape.nets().count() > 0);
        points.sort_by_key(|point| std::cmp::Reverse(epoch_of(point)));
        // Fenced by a takeover that was cut short, and ended by its worker since: it is on none, but it was on the last one.
        let own = points.iter().filter(|point| point.of == machine.id);
        let last =
            own.clone().find_map(|point| label(&point.labels, AT)).or(label(&machine.labels, AT)).map(str::to_owned);
        let on = machine.on.as_ref().map(NodeName::to_string).or(last);
        let on = on.as_deref();
        if let Some(own) = own.clone().find(|point| label(&point.labels, AT) == on) {
            return Ok(Some(own.clone()));
        }
        let made_here = label(&machine.labels, AT) == on;
        Ok(points.into_iter().find(|point| made_here && label(&machine.labels, POINT) == Some(point.id.as_ref())))
    }

    /// Removes every point `machine` could be taken back to.
    async fn drop_points(&self, machine: &Machine) -> Result<()> {
        for point in self.points_of(machine).await? {
            self.remove_point(point.id).await?;
        }
        Ok(())
    }

    async fn remove_point(&self, point: PointId) -> Result<()> {
        match self.client.point(point).remove().await {
            Ok(_) | Err(Error::Missing(_)) => Ok(()),
            Err(error) => Err(error).context("an old point is not removed"),
        }
    }
}

fn nets(machine: &Machine) -> Vec<String> {
    machine.shape.nets().map(|net| net.name.clone()).collect()
}

fn taps(machine: &Machine) -> Vec<String> {
    machine.shape.nets().map(|net| tap_name(machine.id.as_ref(), &net.name)).collect()
}

fn label<'a>(labels: &'a std::collections::BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    labels.get(key).map(String::as_str)
}

fn is_safe(point: &Point) -> bool {
    point.state == PointState::Ready && point.doubtful.is_none()
}

fn epoch_of(point: &Point) -> u64 {
    label(&point.labels, EPOCH).and_then(|epoch| epoch.parse().ok()).unwrap_or(0)
}
