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

/// More safe points beside the last one, each so many epochs after it.
fn more_points(control: &Control, more: &[(&str, i64)]) {
    let mut world = lock(&control.world);
    let last = world.points.iter().max_by_key(|point| point.labels[EPOCH].parse::<i64>().unwrap()).unwrap().clone();
    let epoch: i64 = last.labels[EPOCH].parse().unwrap();
    for (id, by) in more {
        let labels = last.labels.clone().into_iter().chain([(EPOCH.to_owned(), (epoch + by).to_string())]).collect();
        world.points.push(mp::Point { id: (*id).into(), labels, ..last.clone() });
    }
}

/// Workers have started what they were asked to start.
fn all_run(control: &Control) {
    let mut world = lock(&control.world);
    world.slow_start = false;
    for machine in world.machines.iter_mut().filter(|machine| machine.wanted == RUNNING) {
        (machine.phase, machine.from) = (RUNNING, None);
    }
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

/// Somebody moved it to another server and back. It has said more there, without a hold.
#[tokio::test]
async fn one_that_somebody_moved_stays_as_it_is() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    for (from, to) in [("w0", "w1"), ("w1", "w0")] {
        let moved = api::cluster::MachineMoved { machine: "m1".into(), from: from.into(), to: to.into() };
        lock(&control.world).events.push(("m1".into(), What::MachineMoved(moved)));
    }
    a_new_agent_looks().await;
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

/// Its process is gone, and nobody knows yet whether virtax starts it again or says that it stopped. Its last point stays, and what was asked for
/// after that goes, before virtax can take it of a new run.
#[tokio::test]
async fn only_the_last_point_waits_for_what_comes() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    runs("w0", "m1", None);
    let a = agent("A", "w0").await;
    assert_eq!(a.restarted(&seen(&a, "m1").await).await.unwrap(), None);
    a_new_agent_looks().await;
    is_left_alone(&control);
    assert_eq!(control.points(), [(last.clone(), "m1".into(), true)]);
    runs("w0", "m1", Some(200));
    a_new_agent_looks().await;
    wait_for("another machine", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), last);
}

/// The control node was started again since, and has forgotten what happened to its machines. The machine is left alone, and so is its last
/// point. The false one goes, or another server would go on from it if this one died now.
#[tokio::test]
async fn only_the_last_point_is_kept_when_nobody_knows_what_happened() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    lock(&control.world).events.clear();
    a_new_agent_looks().await;
    is_left_alone(&control);
    assert_eq!(control.points(), [(last.clone(), "m1".into(), true)]);
    look(&agent("B", "w1").await, &["w0"]).await;
    wait_for("a machine of the other agent", || after(&control, "m1").is_some()).await;
    assert_eq!(made_from(&control), last);
}

/// The same, and then somebody stops the machine that is not heard and starts it again. What virtax remembers is all from after its last point, or it
/// would remember that. So the agent need not know the point to see that somebody wanted this run.
#[tokio::test]
async fn one_that_somebody_stopped_is_heard_although_its_point_is_forgotten() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    lock(&control.world).events.clear();
    went(&control, "m1", RUNNING, STOPPED);
    went(&control, "m1", STOPPED, RUNNING);
    let a = agent("A", "w0").await;
    assert_eq!(a.restarted(&seen(&a, "m1").await).await.unwrap(), Some(false));
    assert!(!control.points().iter().any(|(id, ..)| *id == last), "its points of before are gone");
    a_new_agent_looks().await;
    has_let_out(&control, "m1").await;
    is_left_alone(&control);
}

/// A point that another server took of the machine is not one of the runs that this agent knows.
#[tokio::test]
async fn a_point_of_another_server_is_left_alone() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    more_points(&control, &[("p-elsewhere", 1)]);
    lock(&control.world).points.last_mut().unwrap().labels.insert(AT.into(), "w1".into());
    let a = agent("A", "w0").await;
    assert_eq!(a.restarted(&seen(&a, "m1").await).await.unwrap(), Some(true));
    assert!(control.points().iter().any(|(id, ..)| id == "p-elsewhere"));
}

/// Not a word of a new run may leave before it is clear what it is. There is no tap on this computer, so closing its hold fails, and that must
/// come before anybody is asked.
#[tokio::test]
async fn its_hold_is_closed_before_anybody_is_asked() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    let asked = control.gate("A events", 0, false, true);
    let mut a = agent("A", "w0").await;
    Arc::get_mut(&mut a).unwrap().settings.no_hold = None;
    let m1 = seen(&a, "m1").await;
    assert!(a.restarted(&m1).await.is_err());
    assert_eq!(asked.reached.available_permits(), 0, "the control node was asked first");
}

/// The agent dies again while it takes the machine back, at each of its steps. The next one goes on from the same point.
#[tokio::test]
async fn an_agent_that_dies_on_the_way_changes_nothing() {
    for step in ["A update m1", "A unplug m1", "A stop m1", "A forget", "A create"] {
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

/// The other agent hears this one all the time. But every agent goes on with a machine that is fenced. Whenever it looks, one machine is left
/// in the end, and it goes on from the same point.
#[tokio::test]
async fn two_agents_at_once_go_on_from_the_same_point() {
    for step in ["A forget", "A update m1", "A unplug m1", "A stop m1", "A create"] {
        let (control, _running) = no_port(ONE_NET).await;
        let last = dies(&control).await;
        let slow = control.gate(step, 0, false, false);
        let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
        look(&a, &[]).await;
        slow.reached().await;
        look(&b, &[]).await;
        sleep(Duration::from_millis(400)).await;
        slow.open();
        looks(&a, &b, 8).await;
        assert_eq!(control.heard().len(), 1, "A was late at: {step}");
        assert_eq!(made_from(&control), last, "A was late at: {step}");
    }
}

/// No process has died. A takeover ends just after its fence, and both agents finish it, from a point that was ready and never let out. The worker
/// of the other one needs its time to start the machine.
#[tokio::test]
async fn two_agents_finish_a_takeover_that_was_cut_short() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    runs("w0", "m1", Some(100));
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    let dies = control.gate("B create", 0, false, false);
    let first = go(&b, seen(&b, "m1").await);
    dies.reached().await;
    first.abort();
    control.worker_ends("m1");
    lock(&control.world).slow_start = true;
    let no_taps = control.gate("B update m", 0, false, false);
    look(&agent("B", "w1").await, &[]).await;
    look(&a, &[]).await;
    wait_for("a machine", || after(&control, "m1").is_some()).await;
    sleep(Duration::from_millis(300)).await;
    all_run(&control);
    no_taps.open();
    looks(&a, &agent("B", "w1").await, 20).await;
    assert_eq!(control.heard().len(), 1);
}

/// The other agent has called this one silent, and has made a machine from the false point. That is removed before the machine has started, so it
/// never will, and somebody has to go on from the point that is left.
#[tokio::test]
async fn a_machine_that_was_called_off_does_not_end_the_chain() {
    let (control, _running) = no_port(ONE_NET).await;
    let last = dies(&control).await;
    let slow = control.gate("A forget", 0, false, false);
    let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
    look(&a, &[]).await;
    slow.reached().await;
    lock(&control.world).slow_start = true;
    let no_taps = control.gate("B update m", 1, false, false); // the first one is the mark of the fence, the second that it is held
    look(&b, &["w0"]).await;
    no_taps.reached().await;
    slow.open();
    sleep(Duration::from_millis(300)).await;
    lock(&control.world).slow_start = false;
    control.worker_ends("m1");
    looks(&a, &agent("B", "w1").await, 30).await;
    assert_eq!(control.heard().len(), 1, "nobody can go on any more");
    assert_eq!(made_from(&control), last);
}

/// There is no room for the note, or no place. Then everything is as it was before there were notes, and nobody goes by an old one.
#[tokio::test]
async fn without_a_note_the_machine_is_heard_as_before() {
    let (control, _running) = no_port(ONE_NET).await;
    runs("w0", "m1", Some(100));
    let a = agent("A", "w0").await;
    look(&a, &[]).await;
    has_let_out(&control, "m1").await;
    let note = root_of("w0").join(NOTES).join("m1");
    assert!(note.exists());
    std::fs::create_dir(note.with_extension("new")).unwrap(); // so that it cannot be written
    wait_for("the old note is gone", || !note.exists()).await;
    let before = epoch(&control, "m1");
    wait_for("it is let out on", || epoch(&control, "m1") > before + 5).await;
    assert!(a.well.load(Ordering::Relaxed));
}

/// The old note cannot be removed either. Then nothing is let out, because somebody could go back too far, and another server shall take the machine.
#[tokio::test]
async fn an_old_note_that_stays_silences_the_agent() {
    let (_control, _running) = no_port(ONE_NET).await;
    runs("w0", "m1", Some(100));
    std::fs::create_dir_all(root_of("w0").join(NOTES).join("m1/in-the-way")).unwrap();
    let a = agent("A", "w0").await;
    let m1 = seen(&a, "m1").await;
    assert!(a.note_last(&m1.id, "p1", "7@100").is_err());
    assert!(!a.well.load(Ordering::Relaxed));
    assert!(a.last_let_out(&m1).await.is_err(), "a note that cannot be read is no reason to remove points");
}

/// Its worker is back and does not start it. The agent waits, and it goes on telling the others that it is there: a machine beside it is well.
#[tokio::test]
async fn a_machine_that_is_well_stays_beside_one_that_does_not_start() {
    let (control, _running) = no_port(ONE_NET).await;
    dies(&control).await;
    runs("w0", "m1", None);
    let mut well = control.machine("m1").unwrap();
    well.id = "m2".into();
    well.shape.as_mut().unwrap().devices = vec![boot("d2"), net("eth0", "10.0.0.9")];
    lock(&control.world).machines.push(well);
    let note = std::fs::File::open(root_of("w0").join(NOTES).join("m1")).unwrap();
    note.set_modified(std::time::SystemTime::now() - SAFE - Duration::from_secs(1)).unwrap();
    let mut a = agent("A", "w0").await;
    Arc::get_mut(&mut a).unwrap().settings.no_hold = Some(Duration::from_secs(5)); // the other machine says nothing for a while
    look(&a, &[]).await;
    sleep(Duration::from_millis(400)).await;
    assert!(a.well.load(Ordering::Relaxed), "the other server would take both machines");
    is_left_alone(&control);
}

/// The other agent has called this one silent, and takes the machine at each step of the removal, with a worker that is quick and one that is slow.
/// It can choose a wrong point then, but somebody can always go on.
#[tokio::test]
async fn somebody_goes_on_whenever_the_other_agent_takes_the_machine() {
    for (step, is_slow) in [(0, false), (1, false), (2, false), (0, true), (1, true), (2, true)] {
        let (control, _running) = no_port(ONE_NET).await;
        dies(&control).await;
        more_points(&control, &[("p-older", -2), ("p-second-false-one", 1)]);
        let slow = control.gate("A forget", step, false, false);
        let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
        look(&a, &[]).await;
        slow.reached().await;
        lock(&control.world).slow_start = is_slow;
        let no_taps = is_slow.then(|| control.gate("B update m", 1, false, false));
        look(&b, &["w0"]).await;
        wait_for("a machine of the other agent", || after(&control, "m1").is_some()).await;
        sleep(Duration::from_millis(100)).await;
        slow.open();
        sleep(Duration::from_millis(500)).await;
        all_run(&control);
        if let Some(gate) = no_taps {
            gate.open();
        }
        control.worker_ends("m1");
        looks(&a, &agent("B", "w1").await, 14).await;
        assert_eq!(control.heard().len(), 1, "after {step} removals, slow worker: {is_slow}");
    }
}

/// The agent dies when it has removed the points and not yet begun with the fence. The next one goes on, or the other one, or both at once.
#[tokio::test]
async fn whoever_goes_on_after_the_removal_goes_on_from_the_last_point() {
    for (here, there) in [(true, false), (false, true), (true, true)] {
        let (control, _running) = no_port(ONE_NET).await;
        let last = dies(&control).await;
        more_points(&control, &[("p-older", -2), ("p-second-false-one", 1)]);
        let dead = control.gate("A update m1", 0, false, false);
        let a = agent("A", "w0").await;
        let m1 = seen(&a, "m1").await;
        let on_the_way = tokio::spawn(async move {
            assert_eq!(a.restarted(&m1).await.unwrap(), Some(true));
            a.take_over(m1).await
        });
        dead.reached().await;
        on_the_way.abort();
        assert_eq!(control.points(), [(last.clone(), "m1".into(), true)]);
        let (a, b) = (agent("A", "w0").await, agent("B", "w1").await);
        for _ in 0..12 {
            if here {
                look(&a, &[]).await;
            }
            if there {
                look(&b, &["w0"]).await;
            }
            sleep(LOOK).await;
        }
        assert_eq!((control.heard().len(), made_from(&control)), (1, last), "here: {here}, there: {there}");
    }
}
