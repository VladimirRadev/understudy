//! The agent against an imitated control node, for orders of events that a real cluster does not give on demand. The node has
//! the rules of virtax 0.1.21 (`cluster/src/apply.rs`) for the few calls the agent makes, and gates that hold back a call of
//! one agent, so that this agent is late. Written by a reviewer of this agent to prove its faults, and turned into tests.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use prost::Message;
use tokio::sync::Semaphore;
use tonic::{Request, Response, Status};
use virtax_cluster_proto as cp;
use virtax_control_api as api;
use virtax_machine::proto as mp;

use super::*;

mod chains;
mod processes;
mod refusals;

const RUNNING: i32 = mp::Phase::Running as i32;
const STOPPED: i32 = mp::Phase::Stopped as i32;

#[derive(Default)]
struct World {
    machines: Vec<cp::Placed>,
    points: Vec<mp::Point>,
    ports: Vec<cp::PublicPort>,
    count: usize,
    copies: usize,
    /// The points that a machine was asked from, whether it was made or not.
    asked: Vec<String>,
    /// The machines that were made, each with its point. virtax forgets that once a machine has started.
    made: Vec<(String, String)>,
    /// The points of these machines do not get ready for now.
    slow: Vec<String>,
    /// Workers need a while to start a machine: it runs only after `Control::worker_starts`.
    slow_start: bool,
    /// No worker has room for a machine, so none is made (`place` in virtax's cluster/src/apply/place.rs, all releases).
    no_room: bool,
    /// The worker calls each start off for lack of memory. The machine is made, and it keeps the point it was to start from (`too_little_for` in
    /// worker/bin/src/work.rs and `stayed` in cluster/src/apply.rs of 0.1.24; since 0.1.22 also for a start that has failed five times). 0.1.21
    /// calls a start off only when its point is gone.
    calls_off: bool,
    /// What the node remembers of each machine (`control/bin/src/events.rs`).
    events: Vec<(String, What)>,
}

struct Gate {
    key: String,
    skip: AtomicUsize,
    after: bool,
    fail: bool,
    reached: Semaphore,
    go: Semaphore,
}

impl Gate {
    async fn reached(&self) {
        timeout(Duration::from_secs(20), self.reached.acquire()).await.expect(&self.key).unwrap().forget();
    }
    fn open(&self) {
        self.go.add_permits(1);
    }
}

#[derive(Default)]
struct Control {
    world: Mutex<World>,
    gates: Mutex<Vec<Arc<Gate>>>,
}

fn status(code: tonic::Code, name: &str, detail: impl Message) -> Status {
    #[derive(Clone, PartialEq, prost::Message)]
    struct Rpc {
        #[prost(int32, tag = "1")]
        code: i32,
        #[prost(string, tag = "2")]
        message: String,
        #[prost(message, repeated, tag = "3")]
        details: Vec<prost_types::Any>,
    }
    let any = prost_types::Any { type_url: format!("t/{name}"), value: detail.encode_to_vec() };
    Status::with_details(
        code,
        name,
        Rpc { code: code as i32, message: name.into(), details: vec![any] }.encode_to_vec().into(),
    )
}
fn no_point(point: &str) -> Status {
    status(tonic::Code::NotFound, "virtax.machine.NoSuchPoint", mp::NoSuchPoint { point: point.into() })
}
fn no_machine(machine: &str) -> Status {
    status(tonic::Code::NotFound, "virtax.machine.NoSuchMachine", mp::NoSuchMachine { machine: machine.into() })
}
fn who<T>(request: &Request<T>) -> String {
    request
        .metadata()
        .get("authorization")
        .map_or("?".into(), |v| v.to_str().unwrap().trim_start_matches("Bearer ").into())
}
fn net_of(device: &mp::Device) -> Option<&mp::NetDevice> {
    match &device.kind {
        Some(mp::device::Kind::Net(net)) => Some(net),
        _ => None,
    }
}
fn addresses(shape: &Option<mp::Shape>) -> Vec<String> {
    shape.iter().flat_map(|s| &s.devices).filter_map(net_of).filter_map(|n| n.address.clone()).collect()
}
fn matches(matching: &Option<mp::Matching>, labels: &HashMap<String, String>) -> bool {
    matching.iter().flat_map(|m| &m.labels).all(|(k, v)| labels.get(k) == Some(v))
}

impl Control {
    fn gate(&self, key: &str, skip: usize, after: bool, fail: bool) -> Arc<Gate> {
        let gate = Arc::new(Gate {
            key: key.into(),
            skip: skip.into(),
            after,
            fail,
            reached: Semaphore::new(0),
            go: Semaphore::new(0),
        });
        lock(&self.gates).push(Arc::clone(&gate));
        gate
    }
    async fn pass(&self, who: &str, call: &str, on: &str, after: bool) -> Result<(), Status> {
        let key = format!("{who} {call} {on}");
        let found = {
            let mut gates = lock(&self.gates);
            let at = gates.iter().position(|g| {
                g.after == after
                    && key.starts_with(&g.key)
                    && g.skip.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_err()
            });
            at.map(|at| gates.remove(at))
        };
        if let Some(gate) = found {
            gate.reached.add_permits(1);
            if gate.fail {
                return Err(Status::unavailable("not now"));
            }
            gate.go.acquire().await.unwrap().forget();
        }
        Ok(())
    }
    fn machine(&self, id: &str) -> Result<cp::Placed, Status> {
        lock(&self.world).machines.iter().find(|m| m.id == id).cloned().ok_or_else(|| no_machine(id))
    }
    fn change(&self, id: &str, change: impl FnOnce(&mut cp::Placed)) -> Result<cp::Placed, Status> {
        let mut world = lock(&self.world);
        let machine = world.machines.iter_mut().find(|m| m.id == id).ok_or_else(|| no_machine(id))?;
        change(machine);
        Ok(machine.clone())
    }
    /// What the worker of a machine does once it hears that it is wanted stopped.
    fn worker_ends(&self, id: &str) {
        let ends =
            |machine: &mut cp::Placed| machine.phase = if machine.wanted == STOPPED { STOPPED } else { machine.phase };
        self.change(id, ends).unwrap();
    }
    fn points(&self) -> Vec<(String, String, bool)> {
        lock(&self.world).points.iter().map(|p| (p.id.clone(), p.of.clone(), p.ready)).collect()
    }
    fn port(&self) -> Option<String> {
        lock(&self.world).ports[0].to.as_ref().map(|to| to.machine.clone())
    }
    /// The machine that has a net, if any, and the point it was made from.
    fn heard(&self) -> Vec<(String, String)> {
        let world = lock(&self.world);
        world
            .machines
            .iter()
            .filter(|m| !addresses(&m.shape).is_empty())
            .map(|m| {
                (m.id.clone(), world.made.iter().find(|(id, _)| *id == m.id).map_or(String::new(), |(_, p)| p.clone()))
            })
            .collect()
    }
}

struct Served(Arc<Control>);
type Answer<T> = Result<Response<T>, Status>;

#[tonic::async_trait]
impl api::machine::machine_server::Machine for Served {
    async fn create(&self, request: Request<api::machine::CreateRequest>) -> Answer<cp::Placed> {
        let agent = who(&request);
        let asked = request.into_inner();
        let Some(mp::Start { from: Some(mp::start::From::Point(from)) }) = asked.start else { panic!() };
        self.0.pass(&agent, "create", &from.point, false).await?;
        let made = {
            let mut world = lock(&self.0.world);
            let result = (|| {
                let point =
                    world.points.iter().find(|p| p.id == from.point).ok_or_else(|| no_point(&from.point))?.clone();
                let nets = Some(mp::Shape { devices: asked.devices.clone(), ..Default::default() });
                for address in addresses(&nets) {
                    if world.machines.iter().any(|m| addresses(&m.shape).contains(&address)) {
                        return Err(status(
                            tonic::Code::FailedPrecondition,
                            "virtax.machine.AddressTaken",
                            mp::AddressTaken { address },
                        ));
                    }
                }
                if world.no_room {
                    let why = Some("every worker lacks memory it may still give".into());
                    let refusal = mp::NoRoom { why, ..Default::default() };
                    return Err(status(tonic::Code::ResourceExhausted, "virtax.machine.NoRoom", refusal));
                }
                world.count += 1;
                let mut devices = vec![boot(&from.disk)];
                devices.extend(asked.devices.clone());
                let described = asked.described.clone().unwrap_or_default();
                let machine = cp::Placed {
                    id: format!("m{}", world.count),
                    shape: Some(mp::Shape { devices, ..point.shape.clone().unwrap() }),
                    on: asked.on.clone(),
                    phase: if world.slow_start { STOPPED } else { RUNNING },
                    wanted: RUNNING,
                    name: described.name.unwrap_or_default(),
                    labels: described.labels.map(|l| l.labels).unwrap_or(point.labels),
                    from: Some(from.point.clone()),
                    ..Default::default()
                };
                world.made.push((machine.id.clone(), from.point.clone()));
                world.machines.push(machine.clone());
                let calls_off = world.calls_off;
                let last = world.machines.last_mut().unwrap();
                if calls_off {
                    (last.phase, last.wanted, last.on) = (STOPPED, STOPPED, None);
                    let (doing, why) = (cp::Doing::Start as i32, "the host has too little memory for it".into());
                    last.called_off = Some(cp::LastCalledOff { doing, why, at: None });
                } else if last.phase == RUNNING {
                    last.from = None;
                }
                Ok(machine)
            })();
            world.asked.push(from.point.clone());
            result
        }?;
        self.0.pass(&agent, "create", &from.point, true).await?;
        Ok(Response::new(made))
    }
    async fn get(&self, request: Request<api::machine::GetRequest>) -> Answer<cp::Placed> {
        let agent = who(&request);
        let id = request.into_inner().machine;
        self.0.pass(&agent, "get", &id, false).await?;
        let machine = self.0.machine(&id)?;
        self.0.pass(&agent, "get", &id, true).await?;
        Ok(Response::new(machine))
    }
    async fn list(&self, request: Request<api::machine::ListRequest>) -> Answer<api::machine::ListAnswer> {
        let agent = who(&request);
        let asked = request.into_inner();
        let by = asked.matching.iter().flat_map(|m| m.labels.keys()).next().cloned().unwrap_or_default();
        self.0.pass(&agent, "list", &by, false).await?;
        let machines = lock(&self.0.world)
            .machines
            .iter()
            .filter(|m| {
                matches(&asked.matching, &m.labels) && asked.on.as_ref().is_none_or(|on| m.on.as_ref() == Some(on))
            })
            .cloned()
            .collect();
        self.0.pass(&agent, "list", &by, true).await?;
        Ok(Response::new(api::machine::ListAnswer { machines }))
    }
    async fn update(&self, request: Request<api::machine::UpdateRequest>) -> Answer<cp::Placed> {
        let agent = who(&request);
        let asked = request.into_inner();
        let labels = asked.described.and_then(|d| d.labels).unwrap().labels;
        self.0.pass(&agent, "update", &format!("{} {}", asked.machine, labels[LABEL]), false).await?;
        Ok(Response::new(self.0.change(&asked.machine, |m| m.labels = labels)?))
    }
    async fn unplug(&self, request: Request<api::machine::UnplugRequest>) -> Answer<cp::Placed> {
        let agent = who(&request);
        let asked = request.into_inner();
        self.0.pass(&agent, "unplug", &asked.machine, false).await?;
        let had = self.0.machine(&asked.machine)?;
        let named = |d: &mp::Device| net_of(d).is_some_and(|n| n.name == asked.name);
        if !had.shape.iter().flat_map(|s| &s.devices).any(named) {
            return Err(status(
                tonic::Code::NotFound,
                "virtax.machine.NoSuchDevice",
                mp::NoSuchDevice { name: asked.name.clone() },
            ));
        }
        Ok(Response::new(self.0.change(&asked.machine, |m| m.shape.as_mut().unwrap().devices.retain(|d| !named(d)))?))
    }
    async fn egress(&self, request: Request<api::machine::EgressRequest>) -> Answer<cp::Placed> {
        let asked = request.into_inner();
        Ok(Response::new(self.0.change(&asked.machine, |m| {
            for device in &mut m.shape.as_mut().unwrap().devices {
                if let Some(mp::device::Kind::Net(net)) = &mut device.kind
                    && net.name == asked.net
                {
                    net.egress = asked.egress.clone();
                }
            }
        })?))
    }
    async fn stop(&self, request: Request<api::machine::StopRequest>) -> Answer<cp::Wanted> {
        let agent = who(&request);
        let id = request.into_inner().machine;
        self.0.pass(&agent, "stop", &id, false).await?;
        self.0.change(&id, |m| {
            m.wanted = STOPPED;
            if m.phase == STOPPED {
                m.on = None
            }
        })?;
        Ok(Response::new(cp::Wanted { machine: id, wanted: STOPPED, gently: None }))
    }
    async fn remove(&self, request: Request<api::machine::RemoveRequest>) -> Answer<api::machine::RemoveAnswer> {
        let id = request.into_inner().machine;
        let mut world = lock(&self.0.world);
        world.machines.retain(|m| m.id != id);
        // `forget_machine` in virtax's cluster/src/apply/public.rs.
        for port in &mut world.ports {
            if port.to.as_ref().is_some_and(|to| to.machine == id) {
                port.to = None
            }
        }
        Ok(Response::new(api::machine::RemoveAnswer { removed: id, left: vec![] }))
    }
    async fn capture(&self, request: Request<api::machine::CaptureRequest>) -> Answer<mp::Point> {
        let agent = who(&request);
        let asked = request.into_inner();
        self.0.pass(&agent, "capture", &asked.machine, false).await?;
        let machine = self.0.machine(&asked.machine)?;
        if (machine.phase, machine.wanted) != (RUNNING, RUNNING) {
            return Err(status(
                tonic::Code::FailedPrecondition,
                "virtax.machine.WrongPhase",
                mp::WrongPhase { phase: machine.phase, toward: Some(machine.wanted) },
            ));
        }
        let mut world = lock(&self.0.world);
        world.count += 1;
        let point =
            point(&format!("p{}", world.count), &machine, asked.described.and_then(|d| d.labels).unwrap().labels);
        world.points.push(point.clone());
        let captured = api::cluster::PointCaptured { point: point.id.clone(), of: point.of.clone() };
        world.events.push((asked.machine, What::PointCaptured(captured)));
        Ok(Response::new(point))
    }
}

#[tonic::async_trait]
impl api::point::point_server::Point for Served {
    async fn get(&self, request: Request<api::point::GetRequest>) -> Answer<mp::Point> {
        let id = request.into_inner().point;
        let found = lock(&self.0.world).points.iter().find(|p| p.id == id).cloned();
        found.map(Response::new).ok_or_else(|| no_point(&id))
    }
    async fn list(&self, request: Request<api::point::ListRequest>) -> Answer<api::point::ListAnswer> {
        let asked = request.into_inner();
        let points = lock(&self.0.world)
            .points
            .iter()
            .filter(|p| matches(&asked.matching, &p.labels) && asked.of.as_ref().is_none_or(|of| *of == p.of))
            .cloned()
            .collect();
        Ok(Response::new(api::point::ListAnswer { points }))
    }
    async fn ready(&self, request: Request<api::point::ReadyRequest>) -> Answer<mp::Point> {
        let agent = who(&request);
        let id = request.into_inner().point;
        loop {
            {
                let mut world = lock(&self.0.world);
                let slow = world.slow.clone();
                let point = world.points.iter_mut().find(|p| p.id == id).ok_or_else(|| no_point(&id))?;
                if !slow.contains(&point.of) || point.ready {
                    point.ready = true;
                    break;
                }
            }
            sleep(Duration::from_millis(2)).await;
        }
        self.0.pass(&agent, "ready", "", true).await?;
        self.get(Request::new(api::point::GetRequest { point: id })).await
    }
    async fn remove(&self, request: Request<api::point::RemoveRequest>) -> Answer<api::point::RemoveAnswer> {
        let agent = who(&request);
        let id = request.into_inner().point;
        self.0.pass(&agent, "forget", &id, false).await?;
        let mut world = lock(&self.0.world);
        if !world.points.iter().any(|p| p.id == id) {
            return Err(no_point(&id));
        }
        world.points.retain(|p| p.id != id);
        // `stop_unstartable` in virtax's cluster/src/apply.rs.
        for machine in world.machines.iter_mut().filter(|m| m.from.as_ref() == Some(&id)) {
            (machine.wanted, machine.on, machine.from) = (STOPPED, None, None);
            let doing = cp::Doing::Start as i32;
            machine.called_off = Some(cp::LastCalledOff { doing, why: "its point is gone".into(), at: None });
        }
        Ok(Response::new(api::point::RemoveAnswer { removed: id }))
    }
}

#[tonic::async_trait]
impl api::disk::disk_server::Disk for Served {
    async fn copy(&self, _: Request<api::disk::CopyRequest>) -> Answer<mp::Disk> {
        let mut world = lock(&self.0.world);
        world.copies += 1;
        Ok(Response::new(mp::Disk { id: format!("copy-{}", world.copies), ready: true, ..Default::default() }))
    }
    async fn remove(&self, request: Request<api::disk::RemoveRequest>) -> Answer<api::disk::RemoveAnswer> {
        Ok(Response::new(api::disk::RemoveAnswer { removed: request.into_inner().disk }))
    }
}

#[tonic::async_trait]
impl api::port::port_server::Port for Served {
    async fn list(&self, request: Request<api::port::ListRequest>) -> Answer<api::port::ListAnswer> {
        self.0.pass(&who(&request), "ports", "", false).await?;
        let ports = lock(&self.0.world).ports.clone();
        self.0.pass(&who(&request), "ports", "", true).await?;
        Ok(Response::new(api::port::ListAnswer { ports }))
    }
    async fn point(&self, request: Request<api::port::PointRequest>) -> Answer<cp::PublicPort> {
        let to = request.into_inner().to;
        let mut world = lock(&self.0.world);
        world.ports[0].to = to;
        Ok(Response::new(world.ports[0].clone()))
    }
}

#[tonic::async_trait]
impl api::host::host_server::Host for Served {
    async fn list(&self, _: Request<api::host::ListRequest>) -> Answer<api::host::ListAnswer> {
        Ok(Response::new(api::host::ListAnswer { hosts: vec![] }))
    }
}

#[tonic::async_trait]
impl api::cluster::cluster_server::Cluster for Served {
    async fn nodes(&self, _: Request<api::cluster::NodesRequest>) -> Answer<api::cluster::NodesAnswer> {
        let member = |name: &str| cp::Member {
            node: Some(cp::Learner {
                kind: Some(cp::learner::Kind::Worker(cp::Worker { name: name.into(), at: "127.0.0.1".into() })),
            }),
            ..Default::default()
        };
        Ok(Response::new(api::cluster::NodesAnswer {
            members: ["w0", "w1", "w2"].map(member).into(),
            ..Default::default()
        }))
    }
    async fn events(
        &self,
        request: Request<api::cluster::EventsRequest>,
    ) -> Answer<tonic::codegen::BoxStream<api::cluster::Event>> {
        let agent = who(&request);
        let asked = request.into_inner();
        if asked.follow != Some(false) {
            return Ok(Response::new(Box::pin(tokio_stream::pending())));
        }
        self.0.pass(&agent, "events", "", false).await?;
        let events =
            lock(&self.0.world).events.clone().into_iter().filter(move |(of, _)| Some(of) == asked.machine.as_ref());
        let events = events.map(|(_, what)| Ok(api::cluster::Event { what: Some(what), ..Default::default() }));
        Ok(Response::new(Box::pin(tokio_stream::iter(events))))
    }
}

fn boot(disk: &str) -> mp::Device {
    mp::Device {
        kind: Some(mp::device::Kind::Block(mp::BlockDevice { name: "boot".into(), disk: disk.into(), mount_at: None })),
    }
}
fn net(name: &str, address: &str) -> mp::Device {
    mp::Device {
        kind: Some(mp::device::Kind::Net(mp::NetDevice {
            name: name.into(),
            network: "n".into(),
            address: Some(address.into()),
            ..Default::default()
        })),
    }
}
fn point(id: &str, of: &cp::Placed, labels: HashMap<String, String>) -> mp::Point {
    mp::Point {
        id: id.into(),
        of: of.id.clone(),
        shape: of.shape.clone(),
        disks: vec![mp::PointDisk { name: "boot".into(), disk: format!("disk-of-{id}") }],
        labels,
        ..Default::default()
    }
}
fn text(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

/// A cluster whose first machine `m1` runs on w0 with the ready point `p1` of epoch 1 and a public port. The agents A, B and C
/// are those of w0, w1 and w2.
async fn cluster(nets: &[(&str, &str)]) -> (Arc<Control>, Running) {
    let alone = ALONE.lock().await;
    TEST.fetch_add(1, SeqCst);
    let control = Arc::new(Control::default());
    let mut devices = vec![boot("d1")];
    devices.extend(nets.iter().map(|(n, a)| net(n, a)));
    let m1 = cp::Placed {
        id: "m1".into(),
        shape: Some(mp::Shape { cpus: 1, memory: 1 << 30, devices, ..Default::default() }),
        on: Some("w0".into()),
        phase: RUNNING,
        wanted: RUNNING,
        name: "redis".into(),
        labels: text(&[(LABEL, "on")]),
        ..Default::default()
    };
    let mut p1 = point("p1", &m1, text(&[(LABEL, "on"), (EPOCH, "1"), (AT, "w0"), (BOOT, "boot-w0")]));
    p1.ready = true;
    {
        let mut world = lock(&control.world);
        world.count = 1;
        world.points.push(p1);
        world.machines.push(m1);
        world.ports.push(cp::PublicPort {
            id: "port".into(),
            address: "1.2.3.4".into(),
            port: 80,
            to: Some(cp::Target { machine: "m1".into(), net: "eth0".into(), port: 80 }),
            ..Default::default()
        });
    }
    while std::net::TcpListener::bind("127.0.0.1:7400").is_err() {
        sleep(Duration::from_millis(20)).await; // the one of the test before
    }
    let served = || Served(Arc::clone(&control));
    let server = tonic::transport::Server::builder()
        .add_service(api::machine::machine_server::MachineServer::new(served()))
        .add_service(api::point::point_server::PointServer::new(served()))
        .add_service(api::disk::disk_server::DiskServer::new(served()))
        .add_service(api::port::port_server::PortServer::new(served()))
        .add_service(api::host::host_server::HostServer::new(served()))
        .add_service(api::cluster::cluster_server::ClusterServer::new(served()))
        .serve("127.0.0.1:7400".parse().unwrap());
    let task = tokio::spawn(async move { server.await.unwrap() });
    (control, Running { task, _alone: alone })
}

/// The client knows one port only, so one test runs after the other.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// The number of the test that runs.
static TEST: AtomicUsize = AtomicUsize::new(0);

struct Running {
    task: tokio::task::JoinHandle<()>,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The place of a server in this test: what its agents note, and the processes it has.
fn root_of(worker: &str) -> PathBuf {
    let place = format!("understudy-{}-{}-{worker}", std::process::id(), TEST.load(SeqCst));
    let root = std::env::temp_dir().join(place);
    std::fs::create_dir_all(root.join(NOTES)).unwrap();
    root
}

async fn agent(name: &str, worker: &str) -> Arc<Agent> {
    let client = Client::connect(&"127.0.0.1".parse().unwrap(), name.parse::<virtax::ApiKey>().unwrap()).await.unwrap();
    Arc::new(Agent {
        client,
        settings: Settings {
            worker: worker.into(),
            patience: Duration::from_secs(1),
            rest: Duration::ZERO,
            // No hold on this computer, so "let out" is the line "epoch N safe" that `guard` prints.
            no_hold: Some(Duration::from_millis(20)),
            late: Duration::ZERO,
        },
        boot: format!("boot-{worker}"),
        root: root_of(worker),
        busy: Mutex::default(),
        others: Mutex::default(),
        answered: Mutex::default(),
        well: AtomicBool::new(true),
        ending: Mutex::default(),
    })
}

/// Has `agent` take a machine over, in a task that a test can end, as if the agent had died.
fn go(agent: &Arc<Agent>, old: Machine) -> tokio::task::JoinHandle<()> {
    let agent = Arc::clone(agent);
    tokio::spawn(async move {
        if let Err(error) = agent.take_over(old).await {
            println!("{}: {error:#}", agent.settings.worker);
        }
    })
}
async fn seen(agent: &Arc<Agent>, id: &str) -> Machine {
    agent.client.machine(MachineId::from(id.to_owned())).get().await.unwrap()
}
async fn wait_for(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..4000 {
        if is() {
            return;
        }
        sleep(Duration::from_millis(5)).await;
    }
    panic!("waited in vain: {what}");
}
