//! One agent runs on every worker. It guards the protected machines of its own worker, and takes over those of a worker
//! whose agent has gone silent.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use virtax::{
    Client, Conflict, Device, Error, HostTarget, Machine, MachineId, Member, Missing, NodeName, Phase, Point,
    PointState, Target,
};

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
    /// For the lab alone: take points but hold nothing, to see what the hold is for.
    pub no_hold: bool,
}

struct Agent {
    client: Client,
    settings: Settings,
    /// The machines a task of this agent looks after.
    busy: Mutex<HashSet<MachineId>>,
}

/// Where the agent of another worker is, and when it was last heard.
type Others = HashMap<NodeName, (SocketAddr, Instant)>;

pub async fn run(client: Client, settings: Settings) -> Result<()> {
    let agent = Arc::new(Agent { client, settings, busy: Mutex::default() });
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
    let mut others = Others::new();
    let mut beat = interval(BEAT);
    let mut look = interval(LOOK);
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut byte = [0; 1];
    loop {
        tokio::select! {
            _ = beat.tick() => {
                for (at, _) in others.values() {
                    let _ = socket.send_to(&[1], at).await;
                }
            }
            heard = socket.recv_from(&mut byte) => {
                if let Ok((_, from)) = heard {
                    for (_, last) in others.values_mut().filter(|(at, _)| *at == from) {
                        *last = Instant::now();
                    }
                }
            }
            _ = look.tick() => match timeout(ANSWER, agent.look(&mut others)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("the control node does not answer: {error:#}"),
                Err(_) => eprintln!("the control node does not answer in time"),
            }
        }
    }
}

impl Agent {
    async fn look(self: &Arc<Self>, others: &mut Others) -> Result<()> {
        for member in self.client.nodes().await?.members {
            if let Member::Worker(worker) = member
                && worker.name != self.settings.worker
                && !others.contains_key(&worker.name)
            {
                others.insert(worker.name, (SocketAddr::new(worker.at.parse()?, PORT), Instant::now()));
            }
        }
        for machine in self.client.machines().list().label(LABEL, "on").await? {
            let Some(on) = machine.on.clone() else { continue };
            let silent = others.get(&on).is_some_and(|(_, last)| last.elapsed() > self.settings.patience);
            let mine = on == self.settings.worker
                && (machine.phase, machine.wanted) == (Phase::Running, Phase::Running)
                && machine.shape.nets().count() > 0;
            if !(silent || mine) || !self.take(&machine.id) {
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
        for machine in self.client.machines().list().label(LABEL, REPLACED).await? {
            // Its worker is back and has ended it, or is marked dead; until then virtax refuses. Its disks stay: what it
            // wrote after its last point is on them and nowhere else.
            match self.client.machine(machine.id).remove().await {
                Ok(_) | Err(Error::Conflict(Conflict::WrongPhase { .. }) | Error::Missing(_)) => {}
                Err(error) => return Err(error).context("a replaced machine is not removed"),
            }
        }
        Ok(())
    }

    fn busy(&self) -> std::sync::MutexGuard<'_, HashSet<MachineId>> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether no task here looked after `machine`; from now on one does.
    fn take(&self, machine: &MachineId) -> bool {
        self.busy().insert(machine.clone())
    }

    fn close_holds(&self, machine: &Machine) -> Result<Vec<Hold>> {
        if self.settings.no_hold {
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
            self.client.point(point.id.clone()).ready().await?;
            // First the point, then the machine, on the same control node. A machine that has its nets now had them when
            // the point became ready, so a takeover, which begins by taking the nets away, finds this point.
            let now = handle.get().await?;
            if self::nets(&now) != nets || now.on.as_ref() != Some(&self.settings.worker) {
                bail!("another worker has its place; what it sent after epoch {} is never let out", epoch - 1);
            }
            for hold in &holds {
                hold.let_go()?;
            }
            println!("{}: epoch {epoch} safe in {} ms", machine.id, asked.elapsed().as_millis());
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
        if self.newest_safe(&old).await?.is_none() {
            bail!("its worker is silent, and it has no safe point yet");
        }
        println!("{}: its worker is silent; taking it over", old.id);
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
        let point = self.newest_safe(&old).await?.context("its safe point is gone")?;
        // An earlier try may have got as far as the new machine.
        let protected = self.client.machines().list().label(LABEL, "on").await?;
        let new = match protected.into_iter().find(|machine| machine.from.as_ref() == Some(&point.id)) {
            Some(new) => new,
            None => self.start(&old, &point).await?,
        };
        self.take(&new.id);
        let guarded = self.succeed(&old, &new, &point, began).await;
        self.busy().remove(&new.id);
        guarded
    }

    /// A machine that carries on from `point` with the devices `old` had: its addresses, and copies of its disks.
    async fn start(&self, old: &Machine, point: &Point) -> Result<Machine> {
        let mut disks = HashMap::new();
        for disk in &point.disks {
            let copy = self.client.disk(disk.disk.clone()).copy().name(format!("{}-{}", old.name, disk.name)).await?;
            disks.insert(disk.name.clone(), copy.id);
        }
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

    /// Gives `new` the place of `old`: its hold before its first packet, then its public ports and hosts.
    async fn succeed(&self, old: &Machine, new: &Machine, point: &Point, began: Instant) -> Result<()> {
        let taps: Vec<String> = nets(new).iter().map(|net| tap_name(new.id.as_ref(), net)).collect();
        while !taps.iter().all(|tap| Path::new("/sys/class/net").join(tap).exists()) {
            if began.elapsed() > Duration::from_secs(30) {
                bail!("{} does not start on this worker", new.id);
            }
            sleep(Duration::from_millis(1)).await;
        }
        let holds = self.close_holds(new)?;
        let early: u64 = holds.iter().map(Hold::sent).sum::<Result<u64>>()?;
        for port in self.client.ports().list().await? {
            if let Some(to) = port.to.filter(|to| to.machine == old.id) {
                self.client.port(port.id).point(Some(Target::new(new.id.clone(), to.net, to.port))).await?;
            }
        }
        for host in self.client.hosts().list().await? {
            if let Some(to) = host.to.filter(|to| to.machine == old.id) {
                self.client.host(host.id).point(HostTarget::new(new.id.clone(), to.port)).await?;
            }
        }
        // Its worker must not start the old machine again when it comes back.
        let handle = self.client.machine(old.id.clone());
        handle.stop().force().await?;
        handle.update().label(LABEL, REPLACED).await?;
        println!(
            "{}: carries on as {} from epoch {} after {} ms; {early} packets went out before its hold was closed",
            old.id,
            new.id,
            epoch_of(point),
            began.elapsed().as_millis()
        );
        self.client.machine(new.id.clone()).until(Phase::Running).await?;
        self.guard(new.clone(), Some(holds)).await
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
