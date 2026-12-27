//! A machine whose process ends although its server lives. Its worker comes back and starts it again from its disks, and takes the points that
//! were asked for before of that new run (virtax's issue 2414).

use super::chains::*;
use super::*;

/// From now on a process of this number runs `machine` on `worker`, or none.
fn runs(worker: &str, machine: &str, number: Option<u32>) {
    let process = root_of(worker).join("proc/7");
    std::fs::create_dir_all(process.join("fdinfo")).unwrap();
    let tap = number.map_or(String::new(), |_| tap_name(machine, "eth0"));
    std::fs::write(process.join("comm"), "virtax-vmm\n").unwrap();
    std::fs::write(process.join("fdinfo/9"), format!("pos:\t0\niff:\t{tap}\n")).unwrap();
    let words = vec!["0"; 18].join(" ");
    std::fs::write(process.join("stat"), format!("7 (virtax-vmm) S {words} {} 0", number.unwrap_or(0))).unwrap();
}

/// What virtax remembers of `machine`: that it went from one phase to another.
fn went(control: &Control, machine: &str, from: i32, to: i32) {
    let phase = api::cluster::MachinePhase { machine: machine.into(), from, to };
    lock(&control.world).events.push((machine.into(), What::MachinePhase(phase)));
}

/// m1 has let something out, and one more point was asked for, when its agent and its process die. Its worker has started it again and has
/// taken that point of the new run. Answers the last point that it let something out for.
async fn dies(control: &Arc<Control>) -> String {
    runs("w0", "m1", Some(100));
    let a = agent("A", "w0").await;
    let m1 = seen(&a, "m1").await;
    let guard = tokio::spawn(async move { a.guard(m1, None).await });
    has_let_out(control, "m1").await;
    lock(&control.world).slow.push("m1".into());
    let asked = epoch(control, "m1");
    wait_for("one more is asked for", || epoch(control, "m1") > asked || !control.points().iter().all(|p| p.2)).await;
    sleep(Duration::from_millis(50)).await;
    guard.abort();
    let last = epoch(control, "m1") - 1;
    lock(&control.world).points.iter_mut().for_each(|point| point.ready = true);
    lock(&control.world).slow.clear();
    runs("w0", "m1", Some(200));
    control.points().into_iter().map(|(id, ..)| id).find(|id| epoch_of_point(control, id) == last).unwrap()
}

/// Nobody has tried to start another machine in the place of m1.
fn is_left_alone(control: &Control) {
    assert_eq!(control.heard()[0].0, "m1");
    assert!(lock(&control.world).asked.is_empty());
}

/// One look of a new agent of w0, and then what it began has some time.
async fn a_new_agent_looks() {
    look(&agent("A", "w0").await, &[]).await;
    sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn it_is_taken_back_to_the_last_point_that_was_let_out() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    let slow = control.gate("A create", 0, false, false);
    a_new_agent_looks().await;
    slow.reached().await;
    assert_eq!(control.points(), [(last.clone(), "m1".into(), true)], "only that one is left");
    slow.open();
    wait_for("another machine", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), last);
}

/// The agent lives, and it hears that the false point is ready before it hears that the process is dead.
#[tokio::test]
async fn nothing_is_let_out_for_a_point_of_the_new_run() {
    let (control, _running) = no_port(ONE_NET).await;
    runs("w0", "m1", Some(100));
    let a = agent("A", "w0").await;
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    let slow = control.gate("A ready", 0, true, false);
    slow.reached().await;
    let last = control.points().into_iter().map(|(id, ..)| id).min_by_key(|id| epoch_of_point(&control, id)).unwrap();
    assert_eq!(control.points().len(), 2);
    runs("w0", "m1", Some(200));
    slow.open();
    sleep(Duration::from_millis(1200)).await;
    assert!(control.points().iter().any(|(id, ..)| *id == last), "the point of the run before is gone");
    look(&a, &[]).await;
    wait_for("another machine", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), last);
}

/// It is started again in the moment between the look at it and the task that guards it.
#[tokio::test]
async fn a_run_that_nobody_has_looked_at_is_not_guarded() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    let points = control.points();
    let a = agent("A", "w0").await;
    let m1 = seen(&a, "m1").await;
    assert!(a.guard(m1, None).await.is_err());
    assert_eq!(control.points(), points);
}

/// The agent dies between letting an epoch out and removing the point before it. So the older of two is the wrong one here.
#[tokio::test]
async fn it_is_not_taken_back_behind_what_was_let_out() {
    let (control, _running) = no_port(ONE_NET).await;
    runs("w0", "m1", Some(100));
    let a = agent("A", "w0").await;
    let m1 = seen(&a, "m1").await;
    let dies = control.gate("A forget p2", 0, false, false);
    let guard = tokio::spawn(async move { a.guard(m1, None).await });
    dies.reached().await;
    guard.abort();
    assert_eq!(control.points().len(), 2);
    runs("w0", "m1", Some(200));
    a_new_agent_looks().await;
    wait_for("another machine", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), "p3");
}

/// Somebody stopped it and started it again between two looks, or while no agent was there. It has only its disks, and that is right.
#[tokio::test]
async fn one_that_somebody_stopped_stays_as_it_is() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    went(&control, "m1", RUNNING, STOPPED);
    went(&control, "m1", STOPPED, RUNNING);
    a_new_agent_looks().await;
    has_let_out(&control, "m1").await;
    is_left_alone(&control);
    assert!(!control.points().iter().any(|(id, ..)| *id == last), "its points of before are gone");
}

/// The same process has another tap: somebody took its net away and gave it back. It has said more since its last point.
#[tokio::test]
async fn one_with_the_same_process_stays_as_it_is() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    runs("w0", "m1", Some(100));
    a_new_agent_looks().await;
    is_left_alone(&control);
}

/// Its process is gone, and nobody knows yet whether virtax starts it again or says that it stopped.
#[tokio::test]
async fn nothing_is_touched_before_it_runs_again() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    runs("w0", "m1", None);
    let points = control.points();
    let a = agent("A", "w0").await;
    assert_eq!(a.restarted(&seen(&a, "m1").await).await.unwrap(), None);
    a_new_agent_looks().await;
    a_new_agent_looks().await;
    is_left_alone(&control);
    assert_eq!(control.points(), points);
    runs("w0", "m1", Some(200));
    a_new_agent_looks().await;
    wait_for("another machine", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), last);
}

/// The control node was started again since, and has forgotten what happened to its machines.
#[tokio::test]
async fn nothing_is_touched_when_nobody_knows_what_happened() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    lock(&control.world).events.clear();
    went(&control, "m1", STOPPED, RUNNING);
    let points = control.points();
    a_new_agent_looks().await;
    is_left_alone(&control);
    assert_eq!(control.points(), points);
}

/// The agent dies again while it takes the machine back, at each of its steps. The next one goes on from the same point.
#[tokio::test]
async fn an_agent_that_dies_on_the_way_changes_nothing() {
    for step in ["A forget", "A update m1", "A unplug m1", "A stop m1", "A create"] {
        let (control, _running) = no_port(ONE_NET).await;
        let last = dies(&control).await;
        let dies = control.gate(step, 0, false, false);
        let a = agent("A", "w0").await;
        let m1 = seen(&a, "m1").await;
        let on_the_way = tokio::spawn(async move {
            assert_eq!(a.restarted(&m1).await.unwrap(), Some(true));
            a.take_over(m1).await
        });
        dies.reached().await;
        on_the_way.abort();
        a_new_agent_looks().await;
        wait_for(step, || after(&control, "m1").is_some()).await;
        assert_eq!(made_from(&control), last, "it died at: {step}");
    }
}

/// The other agent takes the machine at the same moment. One machine is left, and it goes on from the same point.
#[tokio::test]
async fn two_agents_at_once_go_on_from_the_same_point() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    let slow = control.gate("A update m1", 0, false, false);
    look(&agent("A", "w0").await, &[]).await;
    slow.reached().await;
    go(&agent("B", "w1").await, seen(&agent("B", "w1").await, "m1").await);
    wait_for("the machine of the other agent", || after(&control, "m1").is_some()).await;
    slow.open();
    sleep(Duration::from_millis(400)).await;
    assert_eq!(control.heard().len(), 1);
    assert_eq!(made_from(&control), last);
}
