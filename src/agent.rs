//! One agent runs on every worker. It guards the protected machines of its own worker, and takes over those of a worker
//! whose agent has gone silent.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;
use tokio::time::sleep;
use virtax::{
    Client, Device, Error, HostTarget, Machine, MachineId, Member, Missing, NodeName, Phase, Point, PointState, Target,
};

use crate::hold::{self, Hold};

/// The label that asks for protection: `understudy=on`. A point has its machine's labels, and so has the machine made
/// from it, so protection goes on after a takeover.
pub const LABEL: &str = "understudy";
/// The label of a point that says which epoch it ends.
const EPOCH: &str = "understudy.epoch";

const PORT: u16 = 7415;
const BEAT: Duration = Duration::from_millis(200);
const LOOK: Duration = Duration::from_millis(250);

pub struct Settings {
    pub worker: NodeName,
    /// How long an agent may be silent before its machines are taken over.
    pub patience: Duration,
    /// How long a machine that sends nothing goes without a new point.
    pub rest: Duration,
    /// For the lab alone: take points but hold nothing, to see what the hold is for.
    pub no_hold: bool,
}

pub async fn run(client: Client, settings: Settings) -> Result<()> {
    let settings = Arc::new(settings);
    let socket = UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, PORT)).await?;
    let mut others: HashMap<NodeName, (SocketAddr, Instant)> = HashMap::new();
    let mut guards: HashMap<MachineId, JoinHandle<()>> = HashMap::new();
    let mut beat = tokio::time::interval(BEAT);
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut heard = [0; 1];
    loop {
        tokio::select! {
            _ = beat.tick() => {
                for (at, _) in others.values() {
                    let _ = socket.send_to(&[1], at).await;
                }
            }
            got = socket.recv_from(&mut heard) => {
                if let Ok((_, from)) = got {
                    for (_, last) in others.values_mut().filter(|(at, _)| *at == from) {
                        *last = Instant::now();
                    }
                }
            }
            _ = look.tick() => {
                match tokio::time::timeout(Duration::from_secs(5), find(&client, &mut others, &settings.worker)).await {
                    Ok(Ok(machines)) => tend(&client, &settings, machines, &others, &mut guards),
                    Ok(Err(error)) => eprintln!("the control node does not answer: {error:#}"),
                    Err(_) => eprintln!("the control node does not answer in time"),
                }
            }
        }
    }
}

/// The protected machines, and in `others` where the other workers' agents are.
async fn find(
    client: &Client,
    others: &mut HashMap<NodeName, (SocketAddr, Instant)>,
    me: &NodeName,
) -> Result<Vec<Machine>> {
    for member in client.nodes().await?.members {
        let Member::Worker(worker) = member else { continue };
        if worker.name != *me && !others.contains_key(&worker.name) {
            others.insert(worker.name.clone(), (SocketAddr::new(worker.at.parse()?, PORT), Instant::now()));
        }
    }
    Ok(client.machines().list().label(LABEL, "on").await?)
}

fn tend(
    client: &Client,
    settings: &Arc<Settings>,
    machines: Vec<Machine>,
    others: &HashMap<NodeName, (SocketAddr, Instant)>,
    guards: &mut HashMap<MachineId, JoinHandle<()>>,
) {
    guards.retain(|_, guard| !guard.is_finished());
    for machine in machines {
        let Some(on) = &machine.on else { continue };
        if guards.contains_key(&machine.id) {
            continue;
        }
        let id = machine.id.clone();
        let (client, settings) = (client.clone(), Arc::clone(settings));
        if *on == settings.worker {
            if machine.phase == Phase::Running && machine.wanted == Phase::Running && machine.shape.nets().count() > 0 {
                guards.insert(
                    id,
                    tokio::spawn(async move {
                        if let Err(error) = guard(&client, &settings, &machine).await {
                            eprintln!("{}: no longer guarded: {error:#}", machine.id);
                        }
                    }),
                );
            }
        } else if others.get(on).is_some_and(|(_, last)| last.elapsed() > settings.patience) {
            guards.insert(
                id,
                tokio::spawn(async move {
                    if let Err(error) = take_over(&client, &settings, &machine).await {
                        eprintln!("{}: not taken over: {error:#}", machine.id);
                    }
                }),
            );
        }
    }
}

/// Holds what `machine` sends, and lets out each epoch once a point that covers it is safe, for as long as the machine
/// is protected and here.
async fn guard(client: &Client, settings: &Settings, machine: &Machine) -> Result<()> {
    let handle = client.machine(machine.id.clone());
    let nets = nets(machine);
    let labels = machine.labels.clone();
    let holds =
        nets.iter().map(|net| Hold::close(&hold::tap_name(machine.id.as_ref(), net))).collect::<Result<Vec<_>>>()?;
    let sent = |holds: &[Hold]| holds.iter().map(Hold::sent).sum::<Result<u64>>();
    let mut points = points_of(client, &machine.id).await?;
    let mut epoch = points.iter().map(epoch_of).max().unwrap_or(0);
    println!("{}: guarded from epoch {}", machine.id, epoch + 1);
    let mut before = None;
    loop {
        let rested = Instant::now();
        while !settings.no_hold && before == Some(sent(&holds)?) && rested.elapsed() < settings.rest {
            sleep(Duration::from_millis(1)).await;
        }
        epoch += 1;
        before = Some(sent(&holds)?);
        // The mark comes before the point is asked for. So everything it closes in was sent before the machine was held
        // still for the point, and the point covers it.
        for hold in &holds {
            hold.mark()?;
        }
        let asked = Instant::now();
        // Labels given to a point replace the machine's, so they are all given.
        let point = handle.capture().labels(labels.clone()).label(EPOCH, epoch.to_string()).await?;
        client.point(point.id.clone()).ready().await?;
        // First the point, then the machine, on the same control node. A machine that has its nets now had them when the
        // point became ready, so a takeover, which begins by taking the nets away, finds this point.
        let now = handle.get().await?;
        if self::nets(&now) != nets || now.on.as_ref() != Some(&settings.worker) {
            bail!("the machine is another worker's now; what it sent after epoch {} is never let out", epoch - 1);
        }
        for hold in &holds {
            hold.let_go()?;
        }
        println!("{}: epoch {epoch} safe in {} ms", machine.id, asked.elapsed().as_millis());
        if now.labels.get(LABEL).map(String::as_str) != Some("on") {
            return holds.into_iter().try_for_each(Hold::open);
        }
        for old in std::mem::replace(&mut points, vec![point]) {
            client.point(old.id).remove().await?;
        }
    }
}

/// Starts `machine`, whose worker is silent, again on this worker from its newest safe point.
async fn take_over(client: &Client, settings: &Settings, machine: &Machine) -> Result<()> {
    let began = Instant::now();
    let old = client.machine(machine.id.clone());
    if !points_of(client, &machine.id).await?.iter().any(|point| point.state == PointState::Ready) {
        bail!("it has no safe point yet");
    }
    println!("{}: its worker is silent; taking it over", machine.id);
    // The fence. From here on nothing the old machine sends is ever let out (see `guard`), and its addresses are free.
    for net in nets(machine) {
        match old.unplug(&net).await {
            Ok(_) | Err(Error::Missing(Missing::NoSuchDevice { .. })) => {}
            Err(error) => return Err(error).context("the old machine's net is not unplugged"),
        }
    }
    while old.get().await?.shape.nets().count() > 0 {
        sleep(Duration::from_millis(5)).await;
    }
    // Read after the fence, so that every point an epoch was let out for is in the list.
    let point = points_of(client, &machine.id)
        .await?
        .into_iter()
        .filter(|point| point.state == PointState::Ready)
        .max_by_key(epoch_of)
        .context("its safe point is gone")?;
    let mut disks = HashMap::new();
    for disk in &point.disks {
        let copy = client.disk(disk.disk.clone()).copy().name(format!("{}-{}", machine.name, disk.name)).await?;
        disks.insert(disk.name.clone(), copy.id);
    }
    let boot = disks.remove("boot").context("its point has no boot disk")?;
    let mut making =
        client.machines().create_from_point(point.id.clone(), boot).name(&machine.name).on(settings.worker.clone());
    for (key, value) in &machine.labels {
        making = making.label(key, value);
    }
    for device in &point.shape.devices {
        making = match device {
            Device::Net(net) => making.net(net.clone()),
            Device::Block(block) if block.is_boot() => making,
            Device::Block(block) => {
                let mut block = block.clone();
                block.disk = disks.remove(&block.name).context("a disk of the point is missing")?;
                making.block(block)
            }
        };
    }
    let new = making.await?;
    for port in client.ports().list().await? {
        if let Some(to) = port.to.filter(|to| to.machine == machine.id) {
            client.port(port.id).point(Some(Target::new(new.id.clone(), to.net, to.port))).await?;
        }
    }
    for host in client.hosts().list().await? {
        if let Some(to) = host.to.filter(|to| to.machine == machine.id) {
            client.host(host.id).point(HostTarget::new(new.id.clone(), to.port)).await?;
        }
    }
    println!(
        "{}: carries on as {} from epoch {} after {} ms",
        machine.id,
        new.id,
        epoch_of(&point),
        began.elapsed().as_millis()
    );
    // Its worker must not start the old machine again when it comes back. Its disks stay, for whoever wants to look.
    old.stop().force().await?;
    old.update().label(LABEL, "replaced").await?;
    Ok(())
}

fn nets(machine: &Machine) -> Vec<String> {
    machine.shape.nets().map(|net| net.name.clone()).collect()
}

async fn points_of(client: &Client, machine: &MachineId) -> Result<Vec<Point>> {
    let mut points = client.points().list().of(machine.clone()).await?;
    points.retain(|point| point.labels.contains_key(EPOCH));
    Ok(points)
}

fn epoch_of(point: &Point) -> u64 {
    point.labels.get(EPOCH).and_then(|epoch| epoch.parse().ok()).unwrap_or(0)
}
