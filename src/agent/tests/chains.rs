//! Machines that are taken over again before they were done, and agents that are late or die on the way.

use super::*;

/// One look of an agent that has been connected for long and has not heard the agents of `silent`.
async fn look(agent: &Arc<Agent>, silent: &[&str]) {
    let (now, long) = (Instant::now(), Instant::now() - Duration::from_secs(9));
    *lock(&agent.answered) = Some(Answered { since: long, last: now, took: Duration::ZERO });
    let heard = |worker: &&str| if silent.contains(worker) { long } else { now };
    *lock(&agent.others) = ["w0", "w1", "w2"]
        .iter()
        .map(|worker| (NodeName::from(*worker), ("127.0.0.1:7415".parse().unwrap(), heard(worker))))
        .collect();
    if let Err(error) = agent.look().await {
        println!("{}: look: {error:#}", agent.settings.worker);
    }
}

/// Some looks of both agents, which hear each other.
async fn looks(a: &Arc<Agent>, b: &Arc<Agent>, times: usize) {
    for _ in 0..times {
        sleep(LOOK).await;
        look(a, &[]).await;
        look(b, &[]).await;
    }
}

/// The machine that was made in the place of `machine`.
fn after(control: &Control, machine: &str) -> Option<String> {
    let world = lock(&control.world);
    world.machines.iter().find(|m| m.labels.get(FROM).is_some_and(|from| from == machine)).map(|m| m.id.clone())
}

fn mark(control: &Control, machine: &str) -> Option<String> {
    control.machine(machine).ok().and_then(|machine| machine.labels.get(LABEL).cloned())
}

/// The newest epoch asked for of `machine`. All before it were let out.
fn epoch(control: &Control, machine: &str) -> u64 {
    let world = lock(&control.world);
    let epochs = world.points.iter().filter(|point| point.of == machine).filter_map(|point| point.labels.get(EPOCH));
    epochs.filter_map(|epoch| epoch.parse().ok()).max().unwrap_or(0)
}

fn epoch_of_point(control: &Control, point: &str) -> u64 {
    let world = lock(&control.world);
    world.points.iter().find(|p| p.id == point).and_then(|p| p.labels.get(EPOCH)?.parse().ok()).unwrap_or(0)
}

/// Waits until `machine` has let out some epochs of its own, and says up to which.
async fn has_let_out(control: &Control, machine: &str) -> u64 {
    wait_for("it lets something out", || epoch(control, machine) >= 8).await;
    epoch(control, machine) - 1
}

/// The point the machine was made from that has the address now.
fn made_from(control: &Control) -> String {
    control.heard().first().expect("no machine has the address").1.clone()
}

async fn no_port(nets: &[(&str, &str)]) -> (Arc<Control>, Running) {
    let (control, running) = cluster(nets).await;
    lock(&control.world).ports[0].to = None;
    (control, running)
}

const ONE_NET: &[(&str, &str)] = &[("eth0", "10.0.0.2")];

/// m2 was taken over with its own first point, and m3 has let more out. A request to start m1 again from its point, which
/// was on its way all the time, arrives while the address is free.
#[tokio::test]
async fn a_late_agent_finds_no_point_of_the_machine_before_the_last() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b, c) = (agent("A", "w0").await, agent("B", "w1").await, agent("C", "w2").await);
    let m1 = seen(&a, "m1").await;
    let late = control.gate("C create p1", 0, false, false);
    go(&c, m1.clone());
    late.reached().await;
    let slow = control.gate("B forget p1", 0, false, false);
    let dies = go(&b, m1);
    slow.reached().await; // m2 has a point of its own, and its agent dies before it has removed the one before
    dies.abort();
    let third = go(&a, seen(&a, "m2").await);
    wait_for("m3", || after(&control, "m2").is_some()).await;
    let m3 = after(&control, "m2").unwrap();
    let let_out = has_let_out(&control, &m3).await;
    third.abort();
    let next = control.gate("B create", 0, false, false);
    go(&b, seen(&b, &m3).await);
    next.reached().await;
    let asked = lock(&control.world).asked.len();
    late.open();
    wait_for("the late request", || lock(&control.world).asked.len() > asked).await;
    next.open();
    wait_for("a machine", || !control.heard().is_empty()).await;
    let from = epoch_of_point(&control, &made_from(&control));
    assert!(from >= let_out, "it goes on from epoch {from}, and {let_out} was let out");
}

/// The first own point of m2 gets ready only after m3 was made from the point before it. m4 has to know of it.
#[tokio::test]
async fn a_point_that_was_late_is_gone_before_anything_is_let_out() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    lock(&control.world).slow.push("m2".into());
    go(&b, seen(&a, "m1").await);
    wait_for("a point of m2 is asked for", || control.points().iter().any(|(_, of, _)| of == "m2")).await;
    let late = control.points().into_iter().find(|(_, of, _)| of == "m2").unwrap().0;
    let third = control.gate("A create p1", 0, false, false);
    go(&a, seen(&a, "m2").await);
    third.reached().await;
    lock(&control.world).slow.clear();
    wait_for("the late report", || control.points().contains(&(late.clone(), "m2".into(), true))).await;
    lock(&control.world).slow.push("m4".into()); // whatever m3 is called, it has no point of its own yet
    let held = control.gate("A capture", 0, false, false);
    third.open();
    wait_for("m3", || after(&control, "m2").is_some()).await;
    held.reached().await;
    let m3 = after(&control, "m2").unwrap();
    go(&b, seen(&b, &m3).await);
    wait_for("m4", || after(&control, &m3).is_some()).await;
    lock(&control.world).slow.clear();
    let m4 = after(&control, &m3).unwrap();
    has_let_out(&control, &m4).await;
    let left: Vec<_> = control.points().into_iter().filter(|(_, of, _)| *of != m4).collect();
    assert!(left.is_empty(), "points of machines before it: {left:?}");
}

/// Marking m1 fails once, and m2 is taken over with its own point before that is made good.
#[tokio::test]
async fn a_machine_that_was_not_marked_is_not_started_again() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    control.gate("B update m1 replaced", 0, false, true);
    look(&b, &["w0"]).await;
    wait_for("m2", || after(&control, "m1").is_some()).await;
    sleep(LOOK).await;
    let slow = control.gate("B get m2", 0, false, false);
    look(&b, &[]).await;
    slow.reached().await;
    look(&a, &["w1"]).await;
    wait_for("m3", || after(&control, "m2").is_some()).await;
    slow.open();
    control.worker_ends("m1");
    control.worker_ends("m2");
    let asked = lock(&control.world).asked.len();
    looks(&a, &b, 16).await;
    assert_ne!(mark(&control, "m1").as_deref(), Some("on"), "it is still to be protected");
    assert_eq!(lock(&control.world).asked.len(), asked, "somebody tried to start it again");
}

/// Leading the public port fails once, and m2 is taken over before that is made good.
#[tokio::test]
async fn a_port_follows_the_whole_chain() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    control.gate("B ports", 0, false, true);
    look(&b, &["w0"]).await;
    wait_for("m2", || after(&control, "m1").is_some()).await;
    let slow = control.gate("B get m2", 0, false, false);
    sleep(LOOK).await;
    look(&b, &[]).await;
    slow.reached().await;
    look(&a, &["w1"]).await;
    wait_for("m3", || after(&control, "m2").is_some()).await;
    slow.open();
    control.worker_ends("m1");
    control.worker_ends("m2");
    looks(&a, &b, 12).await;
    assert_eq!(control.port(), Some(control.heard()[0].0.clone()));
}

/// B is slow after it has made m2, which is taken over meanwhile. It must not lead the port of m3 to m2, and die.
#[tokio::test]
async fn a_late_agent_does_not_take_the_port_from_the_right_machine() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let slow = control.gate("B list understudy", 1, false, false);
    let late = go(&b, seen(&a, "m1").await);
    slow.reached().await;
    go(&a, seen(&a, "m2").await);
    wait_for("m1 and m2 are marked", || ["m1", "m2"].iter().all(|m| mark(&control, m).as_deref() == Some(REPLACED)))
        .await;
    let m3 = after(&control, "m2").unwrap();
    let dies = control.gate("B get m2", 0, false, false);
    slow.open();
    dies.reached().await;
    late.abort();
    control.worker_ends("m1");
    control.worker_ends("m2");
    looks(&a, &agent("B", "w1").await, 8).await;
    assert_eq!((control.heard()[0].0.clone(), control.port()), (m3.clone(), Some(m3)));
}

/// The same a moment later: B has seen where the port leads, leads it to m2, which was taken over meanwhile, and dies.
#[tokio::test]
async fn a_port_that_was_led_to_a_dead_machine_is_led_on() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let slow = control.gate("B ports", 0, true, false);
    let late = go(&b, seen(&a, "m1").await);
    slow.reached().await;
    go(&a, seen(&a, "m2").await);
    wait_for("m3 has the port", || after(&control, "m2").is_some_and(|m3| control.port() == Some(m3))).await;
    let m3 = after(&control, "m2").unwrap();
    slow.open();
    wait_for("the port leads to m2", || control.port().as_deref() == Some("m2")).await;
    late.abort();
    control.worker_ends("m1");
    control.worker_ends("m2");
    looks(&a, &agent("B", "w1").await, 8).await;
    assert_eq!((control.heard()[0].0.clone(), control.port()), (m3.clone(), Some(m3)));
}

/// B waits for m2 to run when A takes it over, and A dies then. B has to go on, and not to wait any longer.
#[tokio::test]
async fn an_agent_does_not_wait_for_a_machine_that_was_taken_over() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    lock(&control.world).slow_start = true;
    look(&b, &["w0"]).await;
    wait_for("m2 is held", || control.machine("m2").is_ok_and(|m2| m2.labels.contains_key(HELD))).await;
    let create = control.gate("A create", 0, false, false);
    let dies = go(&a, seen(&a, "m2").await);
    create.reached().await;
    dies.abort();
    lock(&control.world).slow_start = false;
    looks(&b, &b, 6).await;
    assert!(after(&control, "m2").is_some(), "nobody goes on");
}

/// A server that is well is judged wrongly, and its machine has two nets. The guard looks between the two unpluggings.
#[tokio::test]
async fn half_a_fence_costs_no_point() {
    let (control, _running) = no_port(&[("eth0", "10.0.0.2"), ("eth1", "10.0.0.3")]).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    let second = control.gate("B unplug m1", 1, false, false);
    go(&b, seen(&b, "m1").await);
    second.reached().await;
    sleep(Duration::from_millis(200)).await; // the guard of m1 looks about every 20 ms
    second.open();
    wait_for("m2", || after(&control, "m1").is_some()).await;
    let m2 = control.machine(&after(&control, "m1").unwrap()).unwrap();
    assert_eq!(addresses(&m2.shape), ["10.0.0.2", "10.0.0.3"]);
}

/// The agent dies between the two unpluggings. Nobody asked for a machine with one net, so it goes on with both.
#[tokio::test]
async fn a_fence_that_stops_half_way_costs_no_net() {
    let (control, _running) = no_port(&[("eth0", "10.0.0.2"), ("eth1", "10.0.0.3")]).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    let second = control.gate("B unplug m1", 1, false, false);
    let dies = go(&b, seen(&b, "m1").await);
    second.reached().await;
    let let_out = epoch(&control, "m1") - 1;
    dies.abort();
    for _ in 0..12 {
        sleep(LOOK).await;
        look(&a, &[]).await;
    }
    let m2 = control.machine(&after(&control, "m1").expect("nobody went on")).unwrap();
    assert_eq!(addresses(&m2.shape), ["10.0.0.2", "10.0.0.3"]);
    let from = control.heard()[0].1.clone();
    let made = m2.labels.get(FROM).map(String::as_str);
    assert_eq!(made, Some("m1"), "made from {from}, and epoch {let_out} was let out");
}

/// A point with one net that was taken in the middle of a fence is newer than the one with both, and no better.
#[tokio::test]
async fn a_point_with_all_nets_is_taken_first() {
    let (control, _running) = no_port(&[("eth0", "10.0.0.2"), ("eth1", "10.0.0.3")]).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let capture = control.gate("B capture", 0, false, false);
    go(&b, seen(&a, "m1").await);
    capture.reached().await;
    let handle = a.client.machine(MachineId::from("m2".to_owned()));
    handle.unplug("eth0").await.unwrap();
    capture.open();
    wait_for("a point with one net", || control.points().iter().any(|(_, of, ready)| of == "m2" && *ready)).await;
    sleep(LOOK).await;
    let point = a.newest_safe(&seen(&a, "m2").await).await.unwrap();
    assert_eq!(point.map(|point| point.id.to_string()), Some("p1".into()));
}

/// The agent dies when it has asked for the machine and has not closed its hold. That machine may say anything.
#[tokio::test]
async fn a_machine_that_may_have_spoken_is_not_taken_back() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let answer = control.gate("B create p1", 0, true, false);
    let dies = go(&b, seen(&a, "m1").await);
    answer.reached().await;
    dies.abort();
    let point = a.newest_safe(&seen(&a, "m2").await).await.unwrap();
    assert_eq!(point.map(|point| point.id.to_string()), None);
}

/// The agent dies when the machine runs, and the next start of it finds the public port still at the one before. If the machine is
/// heard before that is put right, its answers leave the wrong way and end its connections.
#[tokio::test]
async fn a_takeover_is_finished_before_the_machine_is_heard() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let answer = control.gate("B create p1", 0, true, false);
    let dies = go(&b, seen(&a, "m1").await);
    answer.reached().await;
    dies.abort();
    let ports = control.gate("N ports", 0, false, false);
    let next = agent("N", "w1").await;
    for _ in 0..4 {
        look(&next, &[]).await;
        sleep(LOOK).await;
    }
    ports.reached().await;
    assert_eq!(epoch(&control, "m2"), 0, "it has begun to let something out");
    let m2 = seen(&a, "m2").await;
    assert_eq!(
        m2.shape.nets().next().unwrap().egress,
        Egress::Nothing,
        "the one before it could still speak with its address"
    );
    ports.open();
    has_let_out(&control, "m2").await;
    assert_eq!(control.port().as_deref(), Some("m2"));
}

/// Until its hold is closed, virtax lets nothing of a new machine out to where its callers are.
#[tokio::test]
async fn a_new_machine_is_shut_until_its_hold_is_closed() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let egress = |machine: &Machine| machine.shape.nets().next().unwrap().egress.clone();
    let answer = control.gate("B create p1", 0, true, false);
    let dies = go(&b, seen(&a, "m1").await);
    answer.reached().await;
    dies.abort();
    assert_eq!(egress(&seen(&a, "m2").await), Egress::Nothing);
    look(&agent("N", "w1").await, &[]).await;
    has_let_out(&control, "m2").await;
    assert_eq!(egress(&seen(&a, "m2").await), Egress::Everything);
}

/// The same, but it is the server that dies and comes back. What the machine said is gone with its memory in any case, and what
/// the one before it said is not, as long as nobody lets it go on from its disks.
#[tokio::test]
async fn a_server_that_is_back_takes_the_machine_back_that_it_had_just_made() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let answer = control.gate("B create p1", 0, true, false);
    let dies = go(&b, seen(&a, "m1").await);
    answer.reached().await;
    dies.abort();
    let mut back = Arc::into_inner(agent("B", "w1").await).unwrap();
    back.boot = "the next start".into();
    let m2 = seen(&a, "m2").await;
    assert!(back.restarted(&m2).await.unwrap());
    let point = back.newest_safe(&m2).await.unwrap();
    assert_eq!(point.map(|point| point.id.to_string()), Some("p1".into()));
    let back = Arc::new(back);
    look(&back, &[]).await;
    wait_for("a machine in its place", || after(&control, "m2").is_some()).await;
    assert_eq!(made_from(&control), "p1");
}

/// C is late and starts m1 again after m2 was fenced. The guard of m2, which is slow, removes the point under it. That machine
/// can never run, and as long as it has the address nobody can go on from the point of m2.
#[tokio::test]
async fn a_machine_that_can_never_start_makes_way() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b, c) = (agent("A", "w0").await, agent("B", "w1").await, agent("C", "w2").await);
    let m1 = seen(&a, "m1").await;
    let late = control.gate("C create p1", 0, false, false);
    go(&c, m1.clone());
    late.reached().await;
    let slow = control.gate("B forget p1", 0, false, false);
    go(&b, m1);
    slow.reached().await; // m2 has a point of its own, and its guard has looked
    let third = control.gate("A create", 0, false, false);
    go(&a, seen(&a, "m2").await);
    third.reached().await;
    lock(&control.world).slow_start = true;
    late.open();
    wait_for("the late machine", || !control.heard().is_empty()).await;
    slow.open();
    wait_for("its point is gone", || !control.points().iter().any(|(id, ..)| id == "p1")).await;
    third.open(); // refused, because the address is taken
    lock(&control.world).slow_start = false;
    control.worker_ends("m2");
    let own = || control.heard().first().is_some_and(|(_, from)| from != "p1");
    for _ in 0..24 {
        looks(&a, &c, 1).await;
        if own() {
            return;
        }
    }
    panic!("nobody goes on: {:?} {:?}", control.heard(), control.points());
}

/// The agent loses its answer after it has taken the only net away and before the machine is stopped. Then everybody hears
/// everybody again, and the machine is wanted running, with no net.
#[tokio::test]
async fn a_fence_that_stops_before_its_last_step_is_finished() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    control.gate("B stop m1", 0, false, true);
    look(&b, &["w0"]).await;
    wait_for("the last net is gone", || control.heard().is_empty()).await;
    looks(&a, &b, 12).await;
    assert!(!control.heard().is_empty(), "nobody goes on, although both servers are well");
}

/// Somebody takes the only net of a machine away. That is no fence, and nobody gives it back.
#[tokio::test]
async fn a_net_that_somebody_took_away_stays_away() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    a.client.machine(MachineId::from("m1".to_owned())).unplug("eth0").await.unwrap();
    looks(&a, &b, 8).await;
    assert!(control.heard().is_empty() && after(&control, "m1").is_none(), "somebody made a machine in its place");
}

/// Somebody makes a machine from a point, as virtax's documentation shows it. A point has the labels of its machine unless others are
/// given, and so has a machine those of its point. It has a disk and an address of its own.
fn fork(control: &Control, id: &str, on: &str, address: &str, labels: &std::collections::BTreeMap<String, String>) {
    let mut fork = lock(&control.world).machines.last().unwrap().clone();
    (fork.id, fork.name, fork.on) = (id.into(), id.into(), Some(on.into()));
    fork.labels = labels.clone().into_iter().collect();
    fork.shape.as_mut().unwrap().devices = vec![boot(&format!("disk of {id}")), net("eth0", address)];
    lock(&control.world).machines.push(fork);
}

/// A machine that was taken over once and has points of its own, with two agents that hear each other.
async fn taken_over_once(control: &Control) -> (Arc<Agent>, Arc<Agent>, String) {
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&b, &["w0"]).await;
    wait_for("m2", || after(control, "m1").is_some()).await;
    let m2 = after(control, "m1").unwrap();
    has_let_out(control, &m2).await;
    control.worker_ends("m1");
    looks(&a, &b, 4).await;
    (a, b, m2)
}

/// Every fork is a machine of its own: it is protected, and the original keeps its place.
async fn stay_apart(control: &Control, a: &Arc<Agent>, b: &Arc<Agent>, original: &str, forks: &[&str]) {
    for _ in 0..12 {
        looks(a, b, 1).await;
        forks.iter().chain([&original]).for_each(|id| control.worker_ends(id));
    }
    assert_eq!((mark(control, original).as_deref(), control.port().as_deref()), (Some("on"), Some(original)));
    for id in forks.iter().chain([&original]) {
        let own = |(_, of, ready): &(String, String, bool)| of == id && *ready;
        assert!(
            mark(control, id).as_deref() == Some("on") && control.points().iter().any(own),
            "{id} is not protected"
        );
    }
}

/// Then the server of the original and of one of the forks dies. Each goes on from a point of its own.
#[tokio::test]
async fn forks_leave_the_original_alone() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b, m2) = taken_over_once(&control).await;
    let labels = seen(&a, &m2).await.labels;
    fork(&control, "fork-1", "w0", "10.0.0.98", &labels);
    fork(&control, "fork-2", "w1", "10.0.0.99", &labels);
    stay_apart(&control, &a, &b, &m2, &["fork-1", "fork-2"]).await;
    look(&a, &["w1"]).await;
    for (id, address) in [(m2.as_str(), "10.0.0.2"), ("fork-2", "10.0.0.99")] {
        wait_for("a machine in its place", || after(&control, id).is_some()).await;
        let next = after(&control, id).unwrap();
        has_let_out(&control, &next).await;
        assert_eq!(addresses(&control.machine(&next).unwrap().shape), [address]);
    }
    assert_eq!((control.port(), after(&control, "fork-1")), (after(&control, &m2), None));
}

/// The point is one that the agent took, right after the takeover. Another one, that somebody took of the fork, is not the agent's.
#[tokio::test]
async fn a_fork_from_a_point_of_the_agent_leaves_the_original_alone() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let slow = control.gate("B capture m2", 1, false, false);
    look(&b, &["w0"]).await;
    slow.reached().await;
    let first = a.client.points().list().of(MachineId::from("m2".to_owned())).await.unwrap().remove(0);
    slow.open();
    has_let_out(&control, "m2").await;
    control.worker_ends("m1");
    looks(&a, &b, 4).await;
    fork(&control, "fork-1", "w0", "10.0.0.98", &first.labels);
    let made = control.machine("fork-1").unwrap();
    lock(&control.world).points.push(point("by hand", &made, made.labels.clone()));
    stay_apart(&control, &a, &b, "m2", &["fork-1"]).await;
    look(&a, &["w1"]).await;
    wait_for("m2 is taken over", || after(&control, "m2").is_some()).await;
    has_let_out(&control, &after(&control, "m2").unwrap()).await;
    assert!(control.points().iter().any(|(id, ..)| id == "by hand"), "the agent removed a point that is not its own");
}

/// The same with a machine that nobody has taken over yet, and the fork is taken over.
#[tokio::test]
async fn a_fork_of_the_first_machine_goes_its_own_way() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    let of_the_agent = a.client.points().list().of(MachineId::from("m1".to_owned())).await.unwrap().remove(0);
    fork(&control, "fork-1", "w1", "10.0.0.98", &of_the_agent.labels);
    let made = control.machine("fork-1").unwrap();
    lock(&control.world).points.push(point("by hand", &made, made.labels.clone()));
    stay_apart(&control, &a, &b, "m1", &["fork-1"]).await;
    look(&a, &["w1"]).await;
    wait_for("the fork is taken over", || after(&control, "fork-1").is_some()).await;
    has_let_out(&control, &after(&control, "fork-1").unwrap()).await;
    assert!(control.points().iter().any(|(id, ..)| id == "by hand"), "the agent removed a point that is not its own");
}

/// Somebody stops the new machine, or its command ends, before the takeover is done, and starts it again later.
#[tokio::test]
async fn a_machine_stopped_in_the_middle_of_a_takeover_may_speak_later() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let slow = control.gate("B ports", 0, false, false);
    look(&b, &["w0"]).await;
    slow.reached().await;
    control.change("m2", |m| (m.phase, m.wanted, m.on) = (STOPPED, STOPPED, None)).unwrap();
    looks(&a, &a, 1).await;
    control.change("m2", |m| (m.phase, m.wanted, m.on) = (RUNNING, RUNNING, Some("w1".into()))).unwrap();
    slow.open();
    has_let_out(&control, "m2").await;
    let egress = seen(&a, "m2").await.shape.nets().next().unwrap().egress.clone();
    assert_eq!(egress, Egress::Everything, "its net stays shut for good");
}

/// The same before the new machine has run at all. virtax starts it from its point then, so that has to stay.
#[tokio::test]
async fn a_machine_stopped_before_it_ran_keeps_its_point() {
    let (control, _running) = cluster(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    lock(&control.world).slow_start = true;
    look(&b, &["w0"]).await;
    wait_for("m2", || after(&control, "m1").is_some()).await;
    control.change("m2", |m| (m.wanted, m.on) = (STOPPED, None)).unwrap();
    looks(&a, &b, 4).await;
    assert!(control.points().iter().any(|(id, ..)| id == "p1"), "the point it starts from is gone");
    let runs = |m: &mut cp::Placed| (m.phase, m.wanted, m.on, m.from) = (RUNNING, RUNNING, Some("w1".into()), None);
    control.change("m2", runs).unwrap();
    looks(&a, &agent("B", "w1").await, 8).await; // the first one waits for an event, and this node sends none
    has_let_out(&control, "m2").await;
    let egress = seen(&a, "m2").await.shape.nets().next().unwrap().egress.clone();
    assert_eq!((egress, control.port().as_deref()), (Egress::Everything, Some("m2")));
}

/// Somebody stops the new machine by force before it has run, when its hold is closed already, and starts it again. Its tap is another
/// one then, and the hold went with the first. The agent was busy with the takeover all the time, and must not open the net.
#[tokio::test]
async fn a_net_stays_shut_when_its_hold_went_with_its_tap() {
    let (control, _running) = no_port(ONE_NET).await;
    let a = agent("A", "w0").await;
    let mut b = Arc::into_inner(agent("B", "w1").await).unwrap();
    b.settings.no_hold = None;
    let b = Arc::new(b);
    lock(&control.world).slow_start = true;
    let slow = control.gate("B ports", 0, false, false);
    look(&b, &["w0"]).await;
    wait_for("m2", || after(&control, "m1").is_some()).await;
    let tap = hold::tap_name("m2", "eth0");
    hold::make(&tap);
    slow.reached().await;
    assert!(hold::is_closed(&tap) && control.machine("m2").unwrap().labels.contains_key(HELD));
    hold::make(&tap);
    let runs = |m: &mut cp::Placed| (m.phase, m.wanted, m.on, m.from) = (RUNNING, RUNNING, Some("w1".into()), None);
    control.change("m2", runs).unwrap();
    slow.open();
    for _ in 0..300 {
        if seen(&a, "m2").await.shape.nets().all(|net| net.egress == Egress::Everything) {
            break;
        }
        sleep(Duration::from_millis(5)).await;
        look(&b, &[]).await;
    }
    let m2 = seen(&a, "m2").await;
    let back_to = a.newest_safe(&m2).await.unwrap().map(|point| point.id.to_string());
    let is_held = hold::is_closed(&tap);
    hold::forget(&tap).unwrap();
    std::fs::remove_file(&tap).unwrap();
    assert_eq!(m2.shape.nets().next().unwrap().egress, Egress::Everything, "it is never heard");
    assert!(is_held || back_to.is_none(), "it speaks without a hold, and would be taken back to {back_to:?}");
}

/// Somebody stops a machine that took another one's place long ago. Its first point is gone, and it is off, and that is right.
#[tokio::test]
async fn a_machine_that_somebody_stopped_keeps_its_net() {
    let (control, _running) = no_port(ONE_NET).await;
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&b, &["w0"]).await;
    wait_for("m2", || after(&control, "m1").is_some()).await;
    let m2 = after(&control, "m1").unwrap();
    has_let_out(&control, &m2).await;
    let stopped = |machine: &mut cp::Placed| (machine.phase, machine.wanted) = (STOPPED, STOPPED);
    control.change(&m2, stopped).unwrap();
    let on = |machine: &mut cp::Placed| drop(machine.labels.insert(LABEL.into(), "on".into()));
    control.change("m1", on).unwrap(); // so that somebody looks after the chain again
    looks(&a, &b, 8).await;
    assert_eq!(control.heard().len(), 1, "its net was taken away");
}

/// What `a` thinks of w1 in a look that waits for `took`, and the rest after it.
async fn verdict(a: &Arc<Agent>, took: Duration) -> bool {
    let began = Instant::now();
    sleep(took).await;
    let silent = a.silent(&"w1".into(), began);
    a.note(true, began);
    sleep(LOOK).await;
    silent
}

fn hear(a: &Arc<Agent>, ago: Duration) {
    lock(&a.others).insert(NodeName::from("w1"), ("127.0.0.1:7415".parse().unwrap(), Instant::now() - ago));
}

/// A control node that needs 0.8 s for a look, and a server that has been dead for 9 s.
#[tokio::test]
async fn a_server_is_called_silent_although_the_control_node_is_slow() {
    let (_control, _running) = cluster(ONE_NET).await;
    let a = agent("A", "w0").await;
    hear(&a, Duration::from_secs(9));
    let mut silent = Vec::new();
    for _ in 0..4 {
        silent.push(verdict(&a, Duration::from_millis(800)).await);
    }
    assert_eq!(silent, [false, false, true, true]);
}

/// This agent has no connection for a while: the control node does not answer, and the others are not heard.
#[tokio::test]
async fn nobody_is_judged_by_a_time_without_a_connection() {
    let (_control, _running) = cluster(ONE_NET).await;
    let a = agent("A", "w0").await;
    for outage in [900, 1100, 1300, 2500] {
        for _ in 0..6 {
            hear(&a, Duration::ZERO);
            assert!(!verdict(&a, Duration::from_millis(5)).await);
        }
        assert!(!verdict(&a, Duration::from_millis(outage)).await, "in the look that waited {outage} ms");
        assert!(!verdict(&a, Duration::from_millis(5)).await, "in the look after {outage} ms");
    }
}
