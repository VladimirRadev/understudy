//! One agent runs on every worker. It guards the protected machines of its own worker, and takes over those of a worker
//! whose agent has gone silent.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tokio::time::{interval, sleep, timeout};
use virtax::{
    Client, Conflict, Device, DiskId, Doing, Egress, Error, Health, HostTarget, Machine, MachineHandle, MachineId,
    Member, Missing, NodeName, Overcommit, Phase, Point, PointId, PointState, Shape, Target, Worker,
};
use virtax_control_api::cluster::{EventsRequest, event::What};

use crate::flows;
use crate::hold::{self, Hold, Noted, Passed, tap_name};

/// The label that asks for protection: `understudy=on`. The machine a takeover makes has it too.
const LABEL: &str = "understudy";
/// What the label says on a machine whose place another one took.
const REPLACED: &str = "replaced";

// Labels of a point: the epoch it ends, the worker it was taken on, and that server's start.
const EPOCH: &str = "understudy.epoch";
const AT: &str = "understudy.at";
const BOOT: &str = "understudy.boot";
// Labels of a machine that took another one's place, beside `AT` and `BOOT`: that machine, the first one of all that took
// one another's place, which is on their points too, and that its hold was closed before it said anything.
const FROM: &str = "understudy.from";
const FIRST: &str = "understudy.first";
const HELD: &str = "understudy.held";
/// A takeover is taking the nets of this machine away.
const TAKEN: &str = "understudy.taken";
/// The boot disk of the machine that these labels are about, wherever there is one of them, but for `REPLACED`. A machine that
/// somebody makes from a point gets the point's labels from virtax, but a disk of its own (see `without_inherited`).
const DISK: &str = "understudy.disk";

/// Where an agent notes for each machine which point it has let something out for last, and which process ran the machine then.
/// It outlives the agent and not this start of the server.
const NOTES: &str = "run/understudy";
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

#[cfg(test)]
mod tests;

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

/// The control node has answered every look `since` then, the `last` one after it `took` so long.
#[derive(Clone, Copy)]
struct Answered {
    since: Instant,
    last: Instant,
    took: Duration,
}

struct Agent {
    client: Client,
    settings: Settings,
    /// This start of this server, as its kernel names it.
    boot: String,
    /// Where `NOTES` and `proc` are. A test has a place of its own.
    root: PathBuf,
    /// The machines a task of this agent looks after.
    busy: Mutex<HashSet<MachineId>>,
    /// Where the agents of the other workers are, and when each was last heard.
    others: Mutex<HashMap<NodeName, (SocketAddr, Instant)>>,
    answered: Mutex<Option<Answered>>,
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
        root: PathBuf::from("/"),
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
        if looked.is_ok() && began.elapsed() > agent.settings.patience {
            let took = began.elapsed();
            eprintln!("the control node took {took:.1?} to answer; a server that dies now is noticed that much later");
        }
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
                    let answered = lock(&self.answered).is_some_and(|noted| noted.last.elapsed() < self.settings.patience);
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

    /// Notes whether the control node answered the look that `began` then. After a look without an answer, or a pause of this
    /// agent itself, it begins to listen anew: it may not have heard the others either.
    fn note(&self, answered: bool, began: Instant) {
        let now = Instant::now();
        let mut noted = lock(&self.answered);
        let before = noted.filter(|noted| began - noted.last < self.settings.patience);
        let since = before.map_or(now, |before| before.since);
        *noted = answered.then(|| Answered { since, last: now, took: now - began });
    }

    /// Whether the agent of `worker` had been silent for too long when this look `began`. The time that the look before had
    /// to wait for its answer does not count, because this agent may have been the one without a connection.
    fn silent(&self, worker: &NodeName, began: Instant) -> bool {
        let patience = self.settings.patience;
        let Some(Answered { since, last, took }) = *lock(&self.answered) else { return false };
        let connected = began - last < patience && began - since > patience;
        connected && lock(&self.others).get(worker).is_some_and(|(_, heard)| began - *heard > patience + took)
    }

    async fn look(self: &Arc<Self>) -> Result<()> {
        let began = Instant::now();
        for worker in self.workers().await? {
            if worker.name != self.settings.worker {
                let at = SocketAddr::new(worker.at.parse()?, PORT);
                lock(&self.others).entry(worker.name).or_insert((at, Instant::now())).0 = at;
            }
        }
        let mut guarded = false;
        let protected = self.labelled("on").await?;
        for machine in protected.clone() {
            if lock(&self.busy).contains(&machine.id) {
                guarded = true;
                continue;
            }
            let runs = (machine.phase, machine.wanted) == (Phase::Running, Phase::Running);
            let fenced = nets(&machine).is_empty();
            let others = || protected.iter().any(|other| other.id != machine.id && are_one(other, &machine));
            if !fenced && can_never_start(&machine) && others() {
                self.tend(machine, |agent, machine| async move { agent.fence(&machine).await.map(drop) });
            } else if !fenced && matches!(machine.wanted, Phase::Stopped | Phase::Hibernated) {
                // Somebody stopped it on purpose. What it is when it runs again has nothing to do with its last point. But one that has
                // not run since it was made starts from its point then, and that is the one before's.
                if machine.wanted == Phase::Hibernated || machine.from.is_none() {
                    self.drop_points(&machine).await?;
                }
            } else if machine.on.as_ref() == Some(&self.settings.worker) && !fenced && runs {
                guarded = true;
                // Somebody began to take its nets away and has not gone on. Nobody asked for a machine with some of them.
                let halved = machine.labels.contains_key(TAKEN)
                    && self.newest_safe(&machine).await?.is_some_and(|p| p.shape.nets().count() > nets(&machine).len());
                // The agent that made it may have ended before it was done. Without its callers it must not be heard.
                let done = !machine.labels.contains_key(FROM)
                    || self.newest_safe(&machine).await?.is_some_and(|point| point.of == machine.id);
                self.tend(machine, move |agent, machine| async move {
                    let Some(restarted) = agent.restarted(&machine).await? else { return Ok(()) };
                    if restarted || halved {
                        agent.take_over(machine).await
                    } else if done {
                        agent.guard(machine, None).await
                    } else {
                        agent.succeed(machine, Instant::now(), true).await
                    }
                });
            } else if fenced && (machine.wanted == Phase::Stopped || machine.labels.contains_key(TAKEN))
                || machine.on.as_ref().is_some_and(|on| self.silent(on, began))
            {
                self.tend(machine, |agent, machine| async move { agent.take_over(machine).await });
            }
        }
        if !guarded {
            self.well.store(true, Ordering::Relaxed);
        }
        for machine in self.client.machines().list().on(self.settings.worker.clone()).await? {
            let machine = without_inherited(machine);
            // Nobody asks for its protection any more.
            let asks = machine.labels.get(LABEL).is_some_and(|label| label == "on" || label == REPLACED);
            let taps = taps(&machine);
            let free = !asks && !nets(&machine).is_empty() && !lock(&self.busy).contains(&machine.id);
            if free && taps.iter().any(|tap| hold::is_closed(tap)) {
                self.drop_points(&machine).await?;
                taps.iter().try_for_each(|tap| hold::open(tap))?;
            }
        }
        let mut ending = false;
        for machine in self.labelled(REPLACED).await? {
            ending |= machine.on.as_ref() == Some(&self.settings.worker) && machine.phase != Phase::Stopped;
            let handle = self.client.machine(machine.id.clone());
            if machine.wanted != Phase::Stopped {
                handle.stop().force().await?;
            } else if machine.phase == Phase::Stopped {
                // Its worker is back and has ended it. Its disks stay: what it wrote after its last point is on them alone.
                // So do its points: the machine that went on from one of them removes them all when it needs them no more.
                // And so does it as long as something public leads to it, because virtax would forget that with it.
                let last = protected.iter().find(|last| are_one(last, &machine) && !nets(last).is_empty());
                match last {
                    Some(last) => drop(self.lead_to(std::slice::from_ref(&machine.id), last).await?),
                    None if self.is_public(&machine.id).await? => continue,
                    None => {}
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

    /// Looks after `machine` in a task of its own, one at a time. A takeover may have begun with it in the meantime.
    fn tend<F: Future<Output = Result<()>> + Send>(
        self: &Arc<Self>,
        machine: Machine,
        work: impl FnOnce(Arc<Self>, Machine) -> F + Send + 'static,
    ) {
        let agent = Arc::clone(self);
        let id = machine.id.clone();
        if !lock(&self.busy).insert(id.clone()) {
            return;
        }
        tokio::spawn(async move {
            if let Err(error) = work(Arc::clone(&agent), machine).await {
                eprintln!("{id}: {error:#}");
                sleep(Duration::from_secs(1)).await;
            }
            lock(&agent.busy).remove(&id);
        });
    }

    /// The machines whose label `LABEL` says `what`.
    async fn labelled(&self, what: &str) -> Result<Vec<Machine>> {
        let machines = self.client.machines().list().label(LABEL, what).await?;
        Ok(machines.into_iter().map(without_inherited).collect())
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
        let ended = self.guard_while_here(machine, held).await;
        if self.settings.no_hold.is_none() {
            hold::forget_those_without_a_tap()?;
        }
        ended
    }

    async fn guard_while_here(&self, machine: Machine, held: Option<Vec<Hold>>) -> Result<()> {
        let handle = self.client.machine(machine.id.clone());
        let nets = nets(&machine);
        let taps = taps(&machine);
        let is_closed = || taps.iter().all(|tap| hold::is_closed(tap));
        let (proc, process) = (self.root.join("proc"), self.process(&machine));
        let lives = || process.as_ref().is_some_and(|process| hold::lives(&proc, process));
        let was = self.last_let_out(&machine).await?.map(|(_, process)| process);
        if was.is_some() && process != was && !(process.is_none() && is_closed()) {
            bail!("it runs anew since it was looked at");
        }
        let holds = match held {
            Some(holds) => holds,
            None if self.settings.no_hold.is_some() => Vec::new(),
            None => {
                if !is_closed() {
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
            let asking = asking.label(AT, self.settings.worker.as_ref()).label(BOOT, &self.boot);
            let point = asking.label(DISK, boot_disk(&machine.shape)).await?;
            let taken = asked.elapsed();
            // Its process can die. If its worker stays away too, this waits until another server shall take the machine. But once it is
            // started again, or is about to be, this run of it is over (see `restarted`).
            let is_the_last = || lives() || self.process(&machine).is_none() && (holds.is_empty() || is_closed());
            let asked_for = self.client.point(point.id.clone());
            let safe = tokio::select! {
                safe = timeout(SAFE, asked_for.ready()) => safe,
                () = async { while is_the_last() { sleep(Duration::from_millis(50)).await } } => bail!("its process is dead"),
            };
            let safe = match safe {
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
            // First the point, then the machine. A machine that has its nets now had them when the point became ready, so
            // a takeover, which begins by taking the nets away, finds this point. So nobody needs the points of the machines
            // before it any more, nor its own with other nets, and nobody may go on from them, also no agent that is late.
            // They go before anything is let out, and then it looks once more: one could have been used until then
            // (src/model.rs).
            let now = loop {
                let now = without_inherited(handle.get().await?);
                if now.on.as_ref() != Some(&self.settings.worker) || self::nets(&now).is_empty() {
                    bail!("another machine or another worker has its place; it is not heard after epoch {}", epoch - 1);
                }
                if self::nets(&now) != nets {
                    // A net that came later was not held until now. Its machine is guarded anew, with all its nets. When one
                    // is gone, that may be the first half of a takeover's fence, and the takeover needs the points.
                    if self::nets(&now).iter().any(|net| !nets.contains(net)) {
                        self.drop_points(&now).await?;
                    }
                    bail!("its nets are others now");
                }
                let mine = |point: &Point| point.of == machine.id && nets_of(&point.shape) == nets;
                let (own, earlier): (Vec<_>, Vec<_>) = points.into_iter().partition(mine);
                points = own;
                if earlier.is_empty() {
                    break now;
                }
                for old in earlier {
                    self.remove_point(old.id).await?;
                }
            };
            if !self.settings.late.is_zero() {
                println!("{}: epoch {epoch} confirmed, let out in {:?}", machine.id, self.settings.late);
                sleep(self.settings.late).await;
            }
            // If its process lives, the point was taken of this run. Noted before anything is let out, so nothing was after the point that
            // the note names (src/model.rs).
            let noted = match &process {
                Some(process) if lives() => self.note_last(&machine.id, point.id.as_ref(), process)?,
                None if holds.is_empty() => Noted,
                _ => bail!("its process is dead, and nothing is let out for epoch {epoch}"),
            };
            opened = passed(&holds)?;
            for hold in &holds {
                hold.let_go(&noted)?;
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
        let protected = self.labelled("on").await?;
        let chain = || protected.iter().filter(|other| other.id != old.id && are_one(other, &old));
        // The one that has the address came after all the others.
        let new = match chain().find(|other| !nets(other).is_empty()) {
            Some(last) if last.on.as_ref() != Some(&self.settings.worker) => return Ok(()),
            // That one was started from its disks since, so it is not what it was. `look` takes it back.
            Some(last) if self.restarted(last).await? != Some(false) => return Ok(()),
            Some(last) => last.clone(),
            // One that came after `old` is fenced too, so it is that one that somebody goes on from.
            None if chain().any(|other| {
                label(&other.labels, FROM) == Some(old.id.as_ref()) || first_of(&old) == old.id.as_ref()
            }) =>
            {
                return Ok(());
            }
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
        // It is somebody's already when an earlier takeover got this far.
        let mine = lock(&self.busy).insert(new.id.clone());
        let id = new.id.clone();
        let done = self.succeed(new, began, mine).await;
        if mine {
            lock(&self.busy).remove(&id);
        }
        done
    }

    /// The machines whose place `machine` took, one after the other, and those that took it in vain. Every one that is there
    /// while `machine` has its net came before it, because they have the same address.
    async fn before(&self, machine: &Machine) -> Result<Vec<Machine>> {
        let mut all = self.labelled("on").await?;
        all.extend(self.labelled(REPLACED).await?);
        all.retain(|other| other.id != machine.id && are_one(other, machine));
        Ok(all)
    }

    /// Waits until it is certain that `new` can never start. Fails when another machine has its place.
    async fn is_stranded(&self, new: &Machine) -> Result<()> {
        loop {
            let now = self.client.machine(new.id.clone()).get().await?;
            if nets(&now).is_empty() {
                bail!("another machine has its place already");
            }
            if can_never_start(&now) {
                return Ok(());
            }
            sleep(LOOK).await;
        }
    }

    /// The fence: takes the nets of `machine` away. From here on nothing it sends is ever let out (see `guard`), and its
    /// addresses are free. Answers the machine as it is then.
    async fn fence(&self, machine: &Machine) -> Result<Machine> {
        let handle = self.client.machine(machine.id.clone());
        let mut plugged = nets(machine);
        if !plugged.is_empty() {
            // If this agent ends in the middle, the next one to look finishes it, and gives the new machine all nets. Without the
            // mark nobody would: somebody may have taken a net away on purpose.
            let mut update = handle.update();
            for (key, value) in &without_inherited(handle.get().await?).labels {
                update = update.label(key, value);
            }
            update.label(TAKEN, "yes").label(DISK, boot_disk(&machine.shape)).await?;
        }
        let fenced = loop {
            for net in plugged {
                match handle.unplug(&net).await {
                    Ok(_) | Err(Error::Missing(Missing::NoSuchDevice { .. })) => {}
                    Err(error) => return Err(error).context("its net is not unplugged"),
                }
            }
            let now = without_inherited(handle.get().await?);
            plugged = nets(&now);
            if plugged.is_empty() {
                break now;
            }
            sleep(Duration::from_millis(5)).await;
        };
        handle.stop().force().await?;
        Ok(fenced)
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
        let fenced = self.fence(old).await?;
        // Read after the fence, so that every point an epoch was let out for is there to be found.
        let newest = self.newest_safe(&fenced).await?.context("its safe point is gone")?;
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
                made => {
                    let new = made.context("no machine is made in its place")?;
                    println!(
                        "{}: made in the place of {}, from epoch {} of {}",
                        new.id,
                        old.id,
                        epoch_of(&point),
                        point.of
                    );
                    return Ok(new);
                }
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
        for (key, value) in old.labels.iter().filter(|(key, _)| ![HELD, TAKEN].contains(&key.as_str())) {
            making = making.label(key, value);
        }
        making = making.label(FROM, old.id.to_string()).label(FIRST, first_of(old));
        making = making.label(AT, self.settings.worker.as_ref()).label(BOOT, &self.boot);
        making = making.label(DISK, disk("boot").to_string());
        for device in &point.shape.devices {
            making = match device {
                // It keeps the address for itself, but what it says to the outside goes nowhere until its hold is closed.
                Device::Net(net) => making.net(net.clone().egress(Egress::Nothing)),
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

    /// Gives `new` the place of those before it: its hold before its first packet, then what is public, and its callers.
    /// Only one task may close and open its hold, which is this one if it is `mine`.
    async fn succeed(&self, new: Machine, began: Instant, mine: bool) -> Result<()> {
        let done = tokio::select! {
            done = self.succeed_as(&new, began, mine) => done,
            stranded = self.is_stranded(&new) => match stranded {
                Ok(()) => self.fence(&new).await.and_then(|_| bail!("the point it was made from is gone, so it makes way")),
                Err(error) => Err(error),
            },
        };
        match done {
            Ok(held) if mine => self.guard(new, held).await,
            done => done.map(|_| ()),
        }
    }

    async fn succeed_as(&self, new: &Machine, began: Instant, mine: bool) -> Result<Option<Vec<Hold>>> {
        let handle = self.client.machine(new.id.clone());
        let mut held = None;
        if mine {
            let mut early = 0;
            // An agent that ended has closed it already, and all it said since is held.
            let was_held = new.labels.contains_key(HELD) && taps(new).iter().all(|tap| hold::is_closed(tap));
            if self.settings.no_hold.is_none() {
                let holds = Self::close_early(&taps(new)).await?;
                if !was_held {
                    early = passed(&holds)?.sent.packets;
                }
                println!("{}: its hold is closed after {} ms and {early} packets", new.id, began.elapsed().as_millis());
                held = (early == 0).then_some(holds);
            }
            if early > 0 {
                // Not before it runs: a machine that has not started stops when its point is gone.
                timeout(Duration::from_secs(60), handle.until(Phase::Running)).await.context("it does not run")??;
                self.drop_points(new).await?;
            } else if !was_held {
                // It has said nothing yet, and says nothing before it has a point. So it may be taken back.
                let mut update = handle.update();
                for (key, value) in &new.labels {
                    update = update.label(key, value);
                }
                update.label(HELD, "yes").await?;
            }
        }
        // First the others, then this one: if it has its net now, none of them came after it.
        let before = self.before(new).await?;
        if nets(&handle.get().await?).is_empty() {
            bail!("another machine has its place already");
        }
        let olds: Vec<MachineId> = before.iter().map(|old| old.id.clone()).collect();
        let ports = self.lead_to(&olds, new).await?;
        if nets(&handle.get().await?).is_empty() {
            // It was taken over meanwhile. If something public was led here too late, `look` leads it on.
            bail!("another machine has its place already");
        }
        timeout(Duration::from_secs(60), handle.until(Phase::Running)).await.context("it does not run")??;
        // Not before it runs. One that can never start has replaced nobody.
        for old in before.iter().filter(|old| label(&old.labels, LABEL) == Some("on")) {
            let update = self.client.machine(old.id.clone()).update();
            match update.label(LABEL, REPLACED).label(FIRST, first_of(old)).await {
                Ok(_) | Err(Error::Missing(_)) => {}
                Err(error) => return Err(error).context("a replaced machine is not marked"),
            }
        }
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
                    label(&new.labels, FROM).unwrap_or("another"),
                    began.elapsed().as_millis()
                ),
                Err(error) => {
                    eprintln!("{}: its callers are not known, and their connections may end: {error:#}", new.id)
                }
            }
        }
        if mine {
            self.let_send(new).await?;
        }
        Ok(held)
    }

    /// Gives each net of `new` back what it may send to the outside, as the points of those before it have it. That comes last:
    /// the server of the one before may still let out what it had confirmed, and must not send that under its own address.
    async fn let_send(&self, new: &Machine) -> Result<()> {
        let handle = self.client.machine(new.id.clone());
        let mut points = self.points_of(new).await?;
        points.sort_by_key(epoch_of);
        for net in nets(&handle.get().await?) {
            let had = points.iter().rev().find_map(|point| point.shape.nets().find(|had| had.name == net));
            if let Some(had) = had {
                handle.egress(&net, had.egress.clone()).await?;
            }
        }
        Ok(())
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

    /// Whether `machine`, which runs here, was started from its disks although nobody asked for that: because this server had lost
    /// its power, so that its newest safe point is of an earlier start of the server, or because its worker came back and found its
    /// process dead. Then only points that it may be taken back to are left. None: that is not clear, because its process is gone and virtax
    /// has not said yet whether it starts it again or calls it stopped, or because virtax does not remember.
    async fn restarted(&self, machine: &Machine) -> Result<Option<bool>> {
        let Some(point) = self.newest_safe(machine).await? else { return Ok(Some(false)) };
        let taken_by = if point.of == machine.id { &point.labels } else { &machine.labels };
        if taken_by.get(BOOT) != Some(&self.boot) {
            return Ok(Some(true));
        }
        let Some((last, process)) = self.last_let_out(machine).await? else { return Ok(Some(false)) };
        let (taps, now) = (taps(machine), self.process(machine));
        if now.as_ref() == Some(&process) || now.is_none() && taps.iter().all(|tap| hold::is_closed(tap)) {
            return Ok(Some(false));
        }
        // What a new run says belongs to nothing that anybody has heard before, whatever it is.
        for tap in taps.iter().filter(|tap| now.is_some() && self.settings.no_hold.is_none() && !hold::is_closed(tap)) {
            Hold::close(tap)?;
        }
        // Nothing was let out for a point that was asked for after the last one, and virtax can take it of the new run (its issue 2414). It
        // goes before that starts, if there is time, and in any case before the fence: from there on any agent goes on from the newest.
        for point in self.points_of(machine).await?.into_iter().filter(|point| point.of == machine.id) {
            if point.id.as_ref() != last {
                self.remove_point(point.id).await?;
            }
        }
        if now.is_none() {
            // It was noted every few seconds at least while the machine ran. If this lasts, another server shall take it.
            if self.note_of(&machine.id).metadata()?.modified()?.elapsed().is_ok_and(|ago| ago > SAFE) {
                self.well.store(false, Ordering::Relaxed);
            }
            return Ok(None);
        }
        let left = self.left(machine, &last).await?;
        if left == Some(true) {
            self.drop_points(machine).await?;
        }
        if left.is_none() {
            let why = "virtax does not remember why it runs anew, so it is not heard";
            let what = "For what it had in memory make a machine from it. Then take the label off";
            eprintln!("{}: {why}. Its last point {last} is kept. {what}", machine.id);
            sleep(SAFE).await; // virtax will not know it later either
        }
        Ok(left.map(|left| !left))
    }

    /// Whether virtax has noted since `point` was asked for that `machine` stopped, was hibernated or moved, for however short.
    /// It notes nothing when a process dies while its worker is dead too. None: it does not remember that point any more.
    async fn left(&self, machine: &Machine, point: &str) -> Result<Option<bool>> {
        let asked =
            EventsRequest { after: Some(0), follow: Some(false), machine: Some(machine.id.to_string()), node: None };
        let mut events = self.client.services().cluster.clone().events(asked).await?.into_inner();
        let mut left = None;
        while let Some(event) = events.message().await? {
            match event.what {
                Some(What::PointCaptured(captured)) if captured.point == point => left = Some(false),
                Some(What::MachinePhase(_) | What::MachineMoved(_)) if left.is_some() => left = Some(true),
                _ => {}
            }
        }
        Ok(left)
    }

    /// The last point that something of `machine` was let out for since this server's start, if it is still there, and the
    /// process that ran the machine then.
    async fn last_let_out(&self, machine: &Machine) -> Result<Option<(String, String)>> {
        let note = match std::fs::read_to_string(self.note_of(&machine.id)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            note => note.context("its note is not read")?,
        };
        let Some((last, process)) = note.split_once(' ') else { return Ok(None) };
        let is_there = self.points_of(machine).await?.iter().any(|point| point.id.as_ref() == last && is_safe(point));
        Ok(is_there.then(|| (last.to_owned(), process.to_owned())))
    }

    fn note_of(&self, machine: &MachineId) -> PathBuf {
        self.root.join(NOTES).join(machine.as_ref())
    }

    /// Notes that something is let out for the point `last` of `machine`. If that fails, the old note goes, and it is as if there were
    /// none: when its process dies, its memory is lost. If the old note stays too, somebody could go back too far, so nothing is let out.
    fn note_last(&self, machine: &MachineId, last: &str, process: &str) -> Result<Noted> {
        let (note, new) = (self.note_of(machine), self.note_of(machine).with_extension("new"));
        let write = || {
            std::fs::create_dir_all(self.root.join(NOTES))?;
            std::fs::write(&new, format!("{last} {process}"))?;
            std::fs::rename(&new, &note)
        };
        let Err(error) = write() else { return Ok(Noted) };
        eprintln!("{machine}: its last point is not noted: {error}");
        match std::fs::remove_file(&note) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                self.well.store(false, Ordering::Relaxed);
                Err(error).context("its old note is not removed")
            }
            _ => Ok(Noted),
        }
    }

    /// The process that runs `machine` here now.
    fn process(&self, machine: &Machine) -> Option<String> {
        taps(machine).iter().find_map(|tap| hold::process_of(&self.root.join("proc"), tap))
    }

    /// Whether a public port or a host leads to `machine`.
    async fn is_public(&self, machine: &MachineId) -> Result<bool> {
        let ports = self.client.ports().list().await?;
        let hosts = self.client.hosts().list().await?;
        Ok(ports.iter().any(|port| port.to.as_ref().is_some_and(|to| to.machine == *machine))
            || hosts.iter().any(|host| host.to.as_ref().is_some_and(|to| to.machine == *machine)))
    }

    /// The points taken of `machine`, and those of all machines before it.
    async fn points_of(&self, machine: &Machine) -> Result<Vec<Point>> {
        let first = first_of(machine);
        let mut points = self.client.points().list().label(FIRST, first).await?;
        for of in [machine.id.as_ref(), first, label(&machine.labels, FROM).unwrap_or(first)] {
            points.extend(self.client.points().list().of(MachineId::from(of.to_owned())).await?);
        }
        points.sort_by(|one, other| one.id.as_ref().cmp(other.id.as_ref()));
        points.dedup_by(|one, other| one.id == other.id);
        // One that somebody took of a fork has the labels of the point that this was made from.
        points.retain(|point| point.labels.contains_key(EPOCH) && !is_inherited(&point.labels, &point.shape));
        Ok(points)
    }

    /// The newest point `machine` may be taken back to: nothing it said after that point was let out. That is so for the
    /// points taken on the worker it is on. Until it has one there, it has said nothing, if its hold was closed in time, on
    /// the worker it was made on. Then every point that is left of the machines before it will do, because none of them
    /// has let anything out since (src/model.rs). The more nets, the better: a point can be taken when a fence has taken away
    /// the first of two, and nothing was let out after that as long as there is one with both.
    async fn newest_safe(&self, machine: &Machine) -> Result<Option<Point>> {
        let mut points = self.points_of(machine).await?;
        points.retain(|point| is_safe(point) && point.shape.nets().count() > 0);
        points.sort_by_key(|point| std::cmp::Reverse((point.shape.nets().count(), epoch_of(point))));
        // Fenced by a takeover that was cut short, and ended by its worker since: it is on none, but it was on the last one.
        let own = points.iter().filter(|point| point.of == machine.id);
        let last =
            own.clone().find_map(|point| label(&point.labels, AT)).or(label(&machine.labels, AT)).map(str::to_owned);
        let on = machine.on.as_ref().map(NodeName::to_string).or(last);
        let on = on.as_deref();
        // If its server has lost its power since and is back, its memory is gone, with whatever it may have said.
        let is_back = on == Some(self.settings.worker.as_ref()) && label(&machine.labels, BOOT) != Some(&self.boot);
        // One whose point was gone before it started has not said anything either.
        let is_mute = machine.labels.contains_key(HELD) || can_never_start(machine);
        let silent = label(&machine.labels, AT) == on && (is_mute || is_back);
        let is_good = |point: &Point| if point.of == machine.id { label(&point.labels, AT) == on } else { silent };
        Ok(points.iter().find(|point| is_good(point)).cloned())
    }

    /// Removes every point `machine` could be taken back to, if it is still the last one: one that came after it needs them.
    async fn drop_points(&self, machine: &Machine) -> Result<()> {
        let points = self.points_of(machine).await?;
        if nets(&self.client.machine(machine.id.clone()).get().await?).is_empty() {
            bail!("another machine has its place already");
        }
        if !points.is_empty() && points.iter().all(|point| point.of != machine.id) {
            // Its takeover was not done, so its nets may still be shut, and only these points say what it may send.
            self.let_send(machine).await?;
        }
        for point in points {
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
    nets_of(&machine.shape)
}

fn nets_of(shape: &Shape) -> Vec<String> {
    shape.nets().map(|net| net.name.clone()).collect()
}

fn taps(machine: &Machine) -> Vec<String> {
    machine.shape.nets().map(|net| tap_name(machine.id.as_ref(), &net.name)).collect()
}

fn label<'a>(labels: &'a std::collections::BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    labels.get(key).map(String::as_str)
}

fn boot_disk(shape: &Shape) -> &str {
    shape.blocks().find(|block| block.is_boot()).map_or("", |block| block.disk.as_ref())
}

/// Whether these labels are about another machine than the one of this shape.
fn is_inherited(labels: &std::collections::BTreeMap<String, String>, shape: &Shape) -> bool {
    label(labels, DISK).is_some_and(|disk| disk != boot_disk(shape))
}

/// `machine` without the labels that are about another one. Somebody made it from a point of that one, and it is a machine of its
/// own. Every machine whose labels this agent goes by comes through here.
fn without_inherited(mut machine: Machine) -> Machine {
    if is_inherited(&machine.labels, &machine.shape) {
        machine.labels.retain(|key, _| !key.starts_with("understudy."));
    }
    machine
}

/// The first machine of those that took one another's place, `machine` among them.
fn first_of(machine: &Machine) -> &str {
    label(&machine.labels, FIRST).unwrap_or(machine.id.as_ref())
}

/// Whether one of two machines took the other's place, at once or after others. An older agent did not name the first one.
fn are_one(one: &Machine, other: &Machine) -> bool {
    let after = |one: &Machine, other: &Machine| label(&one.labels, FROM) == Some(other.id.as_ref());
    first_of(one) == first_of(other) || after(one, other) || after(other, one)
}

/// Whether the point that `machine` was made from was gone before it started. An agent was late then, and another machine had
/// got further. virtax wants it stopped, but it keeps the address, and as long as it does nobody can go on.
fn can_never_start(machine: &Machine) -> bool {
    let called_off = machine.called_off.as_ref().is_some_and(|off| off.doing == Doing::Start);
    let is_off = (machine.phase, machine.wanted) == (Phase::Stopped, Phase::Stopped);
    machine.labels.contains_key(FROM) && called_off && is_off
}

fn is_safe(point: &Point) -> bool {
    point.state == PointState::Ready && point.doubtful.is_none()
}

fn epoch_of(point: &Point) -> u64 {
    label(&point.labels, EPOCH).and_then(|epoch| epoch.parse().ok()).unwrap_or(0)
}
