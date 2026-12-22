//! One agent runs on every worker. It guards the protected machines of its own worker, and takes over those of a worker
//! whose agent has gone silent.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tokio::time::{interval, sleep, timeout};
use virtax::{
    Client, Conflict, Device, DiskId, Error, Health, HostTarget, Machine, MachineHandle, MachineId, Member, Missing,
    NodeName, Phase, Point, PointState, Target,
};

use crate::flows;
use crate::hold::{Hold, tap_name};

/// The label that asks for protection: `understudy=on`. A point has its machine's labels, and so has the machine made
/// from it, so protection goes on after a takeover.
const LABEL: &str = "understudy";
/// What the label says on a machine whose place another one took.
const REPLACED: &str = "replaced";
/// The label of a point that says which epoch it ends. The machine a takeover makes goes on counting.
const EPOCH: &str = "understudy.epoch";

const PORT: u16 = 7415;
const BEAT: Duration = Duration::from_millis(200);
const LOOK: Duration = Duration::from_millis(250);
const ANSWER: Duration = Duration::from_secs(5);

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
    /// The machines a task of this agent looks after.
    busy: Mutex<HashSet<MachineId>>,
    /// Where the agents of the other workers are, and when each was last heard.
    others: Mutex<HashMap<NodeName, (SocketAddr, Instant)>>,
    /// Since when the control node has answered without a break, and when it last did.
    answered: Mutex<Option<(Instant, Instant)>>,
}

pub async fn run(client: Client, settings: Settings) -> Result<()> {
    let agent = Arc::new(Agent {
        client,
        settings,
        busy: Mutex::default(),
        others: Mutex::default(),
        answered: Mutex::default(),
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

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Agent {
    /// Tells the other agents that this one is there, and hears them. An agent that the control node does not answer says
    /// nothing: it cannot let out what its machines send, so somebody else had better take them.
    async fn beat(self: Arc<Self>, socket: UdpSocket) {
        let mut beat = interval(BEAT);
        let mut byte = [0; 1];
        loop {
            tokio::select! {
                _ = beat.tick() => {
                    if lock(&self.answered).is_some_and(|(_, last)| last.elapsed() < self.settings.patience) {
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

    /// Notes whether the control node answered a look that `began` then.
    fn note(&self, answered: bool, began: Instant) {
        let mut noted = lock(&self.answered);
        *noted = answered.then(|| (noted.map_or(began, |(since, _)| since), Instant::now()));
    }

    /// Whether the agent of `worker` has been silent for longer than it may, all of which time this one was connected.
    fn silent(&self, worker: &NodeName) -> bool {
        let patience = self.settings.patience;
        lock(&self.answered).is_some_and(|(since, _)| since.elapsed() > patience)
            && lock(&self.others).get(worker).is_some_and(|(_, last)| last.elapsed() > patience)
    }

    async fn look(self: &Arc<Self>) -> Result<()> {
        for member in self.client.nodes().await?.members {
            if let Member::Worker(worker) = member
                && worker.name != self.settings.worker
            {
                let at = SocketAddr::new(worker.at.parse()?, PORT);
                lock(&self.others).entry(worker.name).or_insert((at, Instant::now())).0 = at;
            }
        }
        for machine in self.client.machines().list().label(LABEL, "on").await? {
            let Some(on) = machine.on.clone() else { continue };
            let mine = on == self.settings.worker
                && (machine.phase, machine.wanted) == (Phase::Running, Phase::Running)
                && machine.shape.nets().count() > 0;
            if !(mine || self.silent(&on)) || !self.take(&machine.id) {
                continue;
            }
            let agent = Arc::clone(self);
            tokio::spawn(async move {
                let id = machine.id.clone();
                let done = if mine { agent.guard(machine, None).await } else { agent.take_over(machine).await };
                if let Err(error) = done {
                    eprintln!("{id}: {error:#}");
                }
                agent.busy().remove(&id);
            });
        }
        for machine in self.client.machines().list().label(LABEL, REPLACED).phase(Phase::Stopped).await? {
            // Its worker is back and has ended it. virtax would take it away earlier, from a worker it calls dead. But a
            // worker that comes back to nothing has nothing to report, and virtax 0.1.18 then waits for that report
            // before it opens another disk there. Its disks stay: what it wrote after its last point is on them alone.
            match self.client.machine(machine.id).remove().await {
                Ok(_) | Err(Error::Conflict(Conflict::WrongPhase { .. }) | Error::Missing(_)) => {}
                Err(error) => return Err(error).context("a replaced machine is not removed"),
            }
        }
        Ok(())
    }

    fn busy(&self) -> MutexGuard<'_, HashSet<MachineId>> {
        lock(&self.busy)
    }

    /// Whether no task here looked after `machine`; from now on one does.
    fn take(&self, machine: &MachineId) -> bool {
        self.busy().insert(machine.clone())
    }

    fn close_holds(&self, machine: &Machine) -> Result<Vec<Hold>> {
        if self.settings.no_hold.is_some() {
            return Ok(Vec::new());
        }
        nets(machine).iter().map(|net| Hold::close(&tap_name(machine.id.as_ref(), net))).collect()
    }

    /// Holds what `machine` sends, and lets out each epoch once a point that covers it is safe, for as long as the
    /// machine is protected and here.
    async fn guard(&self, machine: Machine, holds: Option<Vec<Hold>>) -> Result<()> {
        let handle = self.client.machine(machine.id.clone());
        let nets = nets(&machine);
        let holds = match holds {
            Some(holds) => holds,
            None => self.close_holds(&machine)?,
        };
        let sent = || holds.iter().map(Hold::sent).sum::<Result<u64>>();
        let mut points = self.points_of(&machine).await?;
        let mut epoch = points.iter().map(epoch_of).max().unwrap_or(0);
        println!("{}: guarded from epoch {}", machine.id, epoch + 1);
        let mut before = None;
        loop {
            let rested = Instant::now();
            if let Some(pace) = self.settings.no_hold {
                sleep(pace).await;
            }
            while !holds.is_empty() && before == Some(sent()?) && rested.elapsed() < self.settings.rest {
                sleep(Duration::from_millis(1)).await;
            }
            epoch += 1;
            before = Some(sent()?);
            // The mark comes before the point is asked for. So everything it closes in was sent before the machine was
            // held still for the point, and the point covers it.
            for hold in &holds {
                hold.mark()?;
            }
            let asked = Instant::now();
            // Labels given to a point replace the machine's, so they are all given.
            let point = handle.capture().labels(machine.labels.clone()).label(EPOCH, epoch.to_string()).await?;
            let taken = asked.elapsed();
            self.client.point(point.id.clone()).ready().await?;
            let ready = asked.elapsed();
            // First the point, then the machine, on the same control node. A machine that has its nets now had them when
            // the point became ready, so a takeover, which begins by taking the nets away, finds this point.
            let now = handle.get().await?;
            if self::nets(&now) != nets || now.on.as_ref() != Some(&self.settings.worker) {
                bail!("another worker has its place; what it sent after epoch {} is never let out", epoch - 1);
            }
            if !self.settings.late.is_zero() {
                println!("{}: epoch {epoch} confirmed, let out in {:?}", machine.id, self.settings.late);
                sleep(self.settings.late).await;
            }
            for hold in &holds {
                hold.let_go()?;
            }
            let safe = asked.elapsed();
            println!(
                "{}: epoch {epoch} safe in {safe:.0?}, asked for in {taken:.0?}, ready after {ready:.0?}",
                machine.id
            );
            for old in std::mem::replace(&mut points, vec![point]) {
                self.client.point(old.id).remove().await?;
            }
            if now.labels.get(LABEL).map(String::as_str) != Some("on") {
                return holds.into_iter().try_for_each(Hold::open);
            }
        }
    }

    /// Starts `old`, whose worker is silent, again on this worker from its newest safe point, and guards it.
    async fn take_over(&self, old: Machine) -> Result<()> {
        let began = Instant::now();
        let mut point = self.newest_safe(&old).await?.context("its worker is silent, and it has no safe point yet")?;
        println!("{}: its worker is silent; taking it over", old.id);
        // Copied before the fence, so that as little as possible is left to do while its public ports lead nowhere.
        let mut disks = self.copy_disks(&old, &point).await?;
        // The fence. From here on nothing the old machine sends is ever let out (see `guard`), and its addresses are free.
        let handle = self.client.machine(old.id.clone());
        for net in nets(&old) {
            match handle.unplug(&net).await {
                Ok(_) | Err(Error::Missing(Missing::NoSuchDevice { .. })) => {}
                Err(error) => return Err(error).context("its net is not unplugged"),
            }
        }
        while handle.get().await?.shape.nets().count() > 0 {
            sleep(Duration::from_millis(5)).await;
        }
        // Read after the fence, so that every point an epoch was let out for is there to be found.
        let newest = self.newest_safe(&old).await?.context("its safe point is gone")?;
        if newest.id != point.id {
            point = newest;
            disks = self.copy_disks(&old, &point).await?;
        }
        // An earlier try may have got as far as the new machine.
        let protected = self.client.machines().list().label(LABEL, "on").await?;
        let new = match protected.into_iter().find(|machine| machine.from.as_ref() == Some(&point.id)) {
            Some(new) => new,
            None => self.start(&old, &point, disks).await?,
        };
        self.take(&new.id);
        let guarded = self.succeed(&old, new.clone(), &point, began).await;
        self.busy().remove(&new.id);
        guarded
    }

    /// Copies of the disks `point` froze, by the names it has for them.
    async fn copy_disks(&self, old: &Machine, point: &Point) -> Result<HashMap<String, DiskId>> {
        let mut disks = HashMap::new();
        for disk in &point.disks {
            let copy = self.client.disk(disk.disk.clone()).copy().name(format!("{}-{}", old.name, disk.name)).await?;
            disks.insert(disk.name.clone(), copy.id);
        }
        Ok(disks)
    }

    /// A machine that carries on from `point` with the devices `old` had: its addresses, and `disks`.
    async fn start(&self, old: &Machine, point: &Point, mut disks: HashMap<String, DiskId>) -> Result<Machine> {
        let boot = disks.remove("boot").context("its point has no boot disk")?;
        let mut making = self.client.machines().create_from_point(point.id.clone(), boot);
        making = making.name(&old.name).on(self.settings.worker.clone());
        for (key, value) in &old.labels {
            making = making.label(key, value);
        }
        for device in &point.shape.devices {
            making = match device {
                Device::Net(net) => making.net(net.clone()),
                Device::Block(block) if block.is_boot() => making,
                Device::Block(block) => {
                    let mut block = block.clone();
                    block.disk = disks.remove(&block.name).context("a disk of its point is missing")?;
                    making.block(block)
                }
            };
        }
        Ok(making.await?)
    }

    /// Gives `new` the place of `old`: its public ports, its hold before its first packet, and its callers.
    async fn succeed(&self, old: &Machine, new: Machine, point: &Point, began: Instant) -> Result<()> {
        let (ports, holds) = tokio::try_join!(self.lead_to(old, &new), self.close_early(&new))?;
        let early = holds.iter().map(Hold::sent).sum::<Result<u64>>()?;
        println!(
            "{}: carries on as {} from epoch {}, its hold closed after {} ms and {early} packets",
            old.id,
            new.id,
            epoch_of(point),
            began.elapsed().as_millis()
        );
        // Its worker must not start the old machine again when it comes back.
        let handle = self.client.machine(old.id.clone());
        handle.stop().force().await?;
        handle.update().label(LABEL, REPLACED).await?;
        let handle = self.client.machine(new.id.clone());
        handle.until(Phase::Running).await?;
        if !ports.is_empty() {
            // The machine runs a moment before its init answers. Until the first point of `guard` all it says is held.
            let mut callers = self.carry_callers(&handle, &new, &ports).await;
            while callers.is_err() && began.elapsed() < Duration::from_secs(15) {
                sleep(Duration::from_millis(50)).await;
                callers = self.carry_callers(&handle, &new, &ports).await;
            }
            println!("{}: runs after {} ms; its callers: {callers:?}", new.id, began.elapsed().as_millis());
        }
        self.guard(new, Some(holds)).await
    }

    /// Leads what is public of `old` to `new`. Answers the ports of the machine that public ports lead to.
    async fn lead_to(&self, old: &Machine, new: &Machine) -> Result<Vec<u16>> {
        let mut ports = Vec::new();
        for port in self.client.ports().list().await? {
            if let Some(to) = port.to.filter(|to| to.machine == old.id) {
                ports.push(to.port);
                self.client.port(port.id).point(Some(Target::new(new.id.clone(), to.net, to.port))).await?;
            }
        }
        for host in self.client.hosts().list().await? {
            if let Some(to) = host.to.filter(|to| to.machine == old.id) {
                self.client.host(host.id).point(HostTarget::new(new.id.clone(), to.port)).await?;
            }
        }
        Ok(ports)
    }

    /// Closes the holds of a machine that starts here, as soon as its taps are there.
    async fn close_early(&self, new: &Machine) -> Result<Vec<Hold>> {
        let began = Instant::now();
        let taps: Vec<String> = nets(new).iter().map(|net| tap_name(new.id.as_ref(), net)).collect();
        while !taps.iter().all(|tap| Path::new("/sys/class/net").join(tap).exists()) {
            if began.elapsed() > Duration::from_secs(30) {
                bail!("{} does not start on this worker", new.id);
            }
            sleep(Duration::from_millis(1)).await;
        }
        self.close_holds(new)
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
            callers += flows::carry(handle, address.parse()?, ports, ingress).await?;
        }
        Ok(callers)
    }

    /// The points taken of `machine` here, and those of the machine it carries on from: until it has a safe point of its
    /// own it has let nothing out, so theirs are its own.
    async fn points_of(&self, machine: &Machine) -> Result<Vec<Point>> {
        let mut machines = vec![machine.id.clone()];
        if let Some(from) = &machine.from
            && let Ok(from) = self.client.point(from.clone()).get().await
        {
            machines.push(from.of);
        }
        let mut points = Vec::new();
        for machine in machines {
            points.extend(self.client.points().list().of(machine).await?);
        }
        points.retain(|point| point.labels.contains_key(EPOCH));
        Ok(points)
    }

    async fn newest_safe(&self, machine: &Machine) -> Result<Option<Point>> {
        let mut points = self.points_of(machine).await?;
        points.retain(|point| point.state == PointState::Ready);
        Ok(points.into_iter().max_by_key(epoch_of))
    }
}

fn nets(machine: &Machine) -> Vec<String> {
    machine.shape.nets().map(|net| net.name.clone()).collect()
}

fn epoch_of(point: &Point) -> u64 {
    point.labels.get(EPOCH).and_then(|epoch| epoch.parse().ok()).unwrap_or(0)
}
