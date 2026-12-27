//! The rule by which `guard` lets an epoch out and `take_over` picks a point, as a small model: every order in which their
//! steps, late reports, a crash of the agent, and a cut that heals can fall, a takeover on a wrong verdict included.
//!
//! What must hold: once a takeover has picked its point, no epoch after that point was, or ever will be, let out.
//!
//! The second model is of a machine that is taken over again before it has let anything out, while an agent that is late
//! still wants to start the first machine from its old point.
//!
//! The third is of a machine whose process dies together with its worker on a server that lives. The worker comes back, starts the
//! machine again from its disks, and takes the points that were asked for before of that new run (virtax's issue 2414).

use std::collections::HashSet;
use std::fmt::Debug;
use std::hash::Hash;

const EPOCHS: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
struct State {
    /// The cluster's state: whether the old machine has its net, the points asked for, and which of them are ready.
    unplugged: bool,
    asked: u8,
    ready: u8,
    /// The guard: the epoch that waits, how far it is with it, and the last one it let out.
    waiting: u8,
    saw_ready: bool,
    saw_net: bool,
    let_out: u8,
    /// The guard's worker reaches no control node.
    cut: bool,
    /// The takeover: the newest ready point it read, once it has read one.
    picked: Option<u8>,
}

#[derive(Clone, Copy)]
struct Rules {
    guard_looks_at_the_net: bool,
    fence_before_picking: bool,
}

fn next(s: State, rules: Rules) -> Vec<State> {
    let mut all = vec![State { cut: !s.cut, ..s }, State { waiting: 0, saw_ready: false, saw_net: false, ..s }];
    if !s.cut {
        if s.waiting == 0 && s.asked < EPOCHS {
            all.push(State { asked: s.asked + 1, waiting: s.asked + 1, saw_ready: false, saw_net: false, ..s });
        }
        for point in 1..=s.asked {
            all.push(State { ready: s.ready | 1 << point, ..s });
        }
        if s.waiting > 0 && s.ready & 1 << s.waiting != 0 {
            all.push(State { saw_ready: true, ..s });
        }
        if s.saw_ready && (!s.unplugged || !rules.guard_looks_at_the_net) {
            all.push(State { saw_net: true, ..s });
        }
    }
    // Opening the hold asks nobody, so it can come at any time after the look, also behind a cut.
    if s.saw_net {
        all.push(State { let_out: s.waiting, waiting: 0, saw_ready: false, saw_net: false, ..s });
    }
    all.push(State { unplugged: true, ..s });
    if s.picked.is_none() && s.ready != 0 && (s.unplugged || !rules.fence_before_picking) {
        all.push(State { picked: Some(s.ready.ilog2() as u8), ..s });
    }
    all
}

/// Every state that can be reached; the first that is bad, if any.
fn explore<S: Copy + Default + Eq + Hash>(next: impl Fn(S) -> Vec<S>, bad: impl Fn(S) -> bool) -> (usize, Option<S>) {
    let mut seen = HashSet::from([S::default()]);
    let mut open = vec![S::default()];
    while let Some(state) = open.pop() {
        if bad(state) {
            return (seen.len(), Some(state));
        }
        open.extend(next(state).into_iter().filter(|state| seen.insert(*state)));
    }
    (seen.len(), None)
}

/// Something was let out that the takeover does not know.
fn unknown(s: State) -> bool {
    s.picked.is_some_and(|picked| s.let_out > picked)
}

#[test]
fn nothing_let_out_is_unknown_to_a_takeover() {
    let rules = Rules { guard_looks_at_the_net: true, fence_before_picking: true };
    let (states, lost) = explore(|s| next(s, rules), unknown);
    assert_eq!(lost, None);
    assert!(states > 500, "the model has only {states} states");
}

#[test]
fn each_half_of_the_rule_is_needed() {
    for (guard_looks_at_the_net, fence_before_picking) in [(false, true), (true, false)] {
        let rules = Rules { guard_looks_at_the_net, fence_before_picking };
        assert_ne!(explore(|s| next(s, rules), unknown).1, None);
    }
}

/// A chain of takeovers. Machine 0 has let something out, is fenced, and has a safe point. Every later machine is made from
/// a point of one before it, once all others are fenced, because they have the same address.
const MACHINES: usize = 4;

/// Sets of machines are bits: bit `m` is machine `m`, and point `m` is the first own point of machine `m`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
struct Chain {
    made: usize,
    /// The point each machine was made from, and whether the takeover of the one before it did that, not a late agent.
    from: [usize; MACHINES],
    rightly: u8,
    fenced: u8,
    ready: u8,
    gone: u8,
    /// How many steps the guard of each machine has taken since its own point is ready.
    steps: [usize; MACHINES],
    let_out: u8,
}

/// What the guard of a machine does once its own first point is ready.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    /// It goes on only if the machine still has its net.
    Look,
    /// It removes the points of the machines before it: of all of them.
    Remove,
    /// The same, but only the points of the one it was made from and of the one before it.
    RemoveOfTwo,
    Open,
}

fn has(set: u8, machine: usize) -> bool {
    set & 1 << machine != 0
}

fn next_in_chain(s: Chain, guard: &[Step]) -> Vec<Chain> {
    if s.made == 0 {
        return vec![Chain { made: 1, ready: 1, let_out: 1, fenced: 1, ..s }];
    }
    let mut all = Vec::new();
    for m in 1..s.made {
        // A point can be reported late, also when its machine is fenced.
        all.push(Chain { ready: s.ready | 1 << m, ..s });
        all.push(Chain { fenced: s.fenced | 1 << m, ..s });
        if has(s.ready, m) && s.steps[m] < guard.len() {
            let mut done = s;
            done.steps[m] += 1;
            match guard[s.steps[m]] {
                Step::Look if has(s.fenced, m) => continue,
                Step::Look => {}
                Step::Remove => done.gone |= (1 << m) - 1,
                Step::RemoveOfTwo => done.gone |= 1 << s.from[m] | 1 << (m - 1),
                Step::Open => done.let_out |= 1 << m,
            }
            all.push(done);
        }
    }
    if s.made < MACHINES && s.fenced.count_ones() as usize == s.made {
        // The takeover of the last machine goes on from that one's own point, or else from the newest there is.
        let left = s.ready & !s.gone;
        let right = if has(s.ready, s.made - 1) { s.made - 1 } else { left.checked_ilog2().unwrap_or(0) as usize };
        for point in (0..s.made).filter(|point| has(left, *point)) {
            let mut one = Chain { made: s.made + 1, ..s };
            one.from[s.made] = point;
            // The takeover of the last machine, or an agent that is late and has read any point there was.
            all.push(Chain { rightly: s.rightly | u8::from(point == right) << s.made, ..one });
            all.push(one);
        }
    }
    all
}

/// A machine goes on although it does not know what one before it has let out, or still will.
fn taken_back(s: Chain) -> bool {
    (1..s.made).any(|m| {
        let mut knows = 1 << m;
        let mut at = m;
        while at != 0 {
            at = s.from[at];
            knows |= 1 << at;
        }
        s.let_out & ((1 << m) - 1) & !knows != 0
    })
}

/// The last machine loses the point it is made from before it has one of its own, although no agent was late.
fn stranded(s: Chain) -> bool {
    let last = s.made.saturating_sub(1);
    (1..s.made).all(|m| has(s.rightly, m)) && !has(s.ready, last) && has(s.gone, s.from[last])
}

/// Whoever was late: there is no point left to go on from.
fn dead_end(s: Chain) -> bool {
    s.made > 0 && s.ready & !s.gone == 0
}

#[test]
fn a_chain_of_takeovers_always_goes_on_and_never_back() {
    use Step::{Look, Open, Remove, RemoveOfTwo};
    let bad = |guard: &'static [Step]| {
        [taken_back, stranded, dead_end].map(|bad| explore(|s| next_in_chain(s, guard), bad).1.is_some())
    };
    let (states, _) = explore(|s| next_in_chain(s, &[Look, Remove, Look, Open]), |_| false);
    assert!(states > 5_000, "the model has only {states} states");
    assert_eq!(bad(&[Look, Remove, Look, Open]), [false, false, false]);
    assert_eq!(bad(&[Look, Open, Remove]), [true, false, false], "a late agent finds an old point");
    assert_eq!(bad(&[Look, Remove, Open]), [true, false, false], "a late agent was quicker than the removal");
    assert_eq!(bad(&[Remove, Look, Open]), [false, true, false], "the machine was fenced before its point was ready");
    assert_eq!(bad(&[Look, RemoveOfTwo, Look, Open]), [true, false, false], "a point from further back is left");
}

/// Where the machine is: its first run goes on, its process and its worker are dead, or the worker is back and has started it again.
/// The new run can be behind the same tap and the same hold.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Hash, Debug, Default)]
enum Runs {
    #[default]
    First,
    Dead,
    Again,
}

/// How far the guard is with the epoch that waits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
enum Guard {
    #[default]
    Waits,
    SawReady,
    SawProcess,
    Noted,
    Opened,
}

/// Sets of points are bits, as above.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
struct Rerun {
    runs: Runs,
    asked: u8,
    taken: u8,
    /// Those of them that were taken of the second run.
    wrong: u8,
    ready: u8,
    gone: u8,
    /// The agent here: the epoch that waits, if it knows of one, and the point that its note names. The note outlives the agent.
    waiting: u8,
    guard: Guard,
    note: u8,
    let_out: u8,
    /// The way back: how many of its steps the agent here has taken, and whether the machine is fenced. From then on every agent goes on
    /// from the newest point there is: the one that the agent here has chosen, and one on another server.
    way: usize,
    fenced: bool,
    chosen: [u8; 2],
    /// The point of the machine that was made, and whether that has started. If its point goes before, it never will.
    made: u8,
    started: bool,
    stuck: bool,
}

/// A step on the way back.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// It removes the points that nobody may go on from: all but the noted one, or, to see that it matters, all but the oldest.
    AllButTheNoted,
    AllButTheOldest,
    Fence,
}

#[derive(Clone, Copy)]
struct Rule {
    guard: &'static [Guard],
    way: &'static [Way],
    /// Somebody goes on in the place of a machine that never started.
    called_off_is_no_end: bool,
    /// The agent on the other server may call this one silent, and fence the machine itself.
    verdict: bool,
}

fn next_in_rerun(s: Rerun, rule: Rule) -> Vec<Rerun> {
    if s.started || s.stuck {
        return Vec::new();
    }
    // The agent here dies, and another one begins. If the machine is fenced, it goes on from there like any agent.
    let way = if s.fenced { rule.way.len() } else { 0 };
    let idle = Rerun { waiting: 0, guard: Guard::Waits, ..s };
    let mut all = vec![Rerun { way, chosen: [0, s.chosen[1]], ..idle }];
    match s.runs {
        Runs::First => all.push(Rerun { runs: Runs::Dead, ..s }),
        Runs::Dead => all.push(Rerun { runs: Runs::Again, ..s }),
        Runs::Again => {}
    }
    if s.waiting == 0 && s.asked < EPOCHS && s.runs != Runs::Again && s.way == 0 {
        all.push(Rerun { asked: s.asked + 1, waiting: s.asked + 1, ..idle });
    }
    for point in (1..=s.asked).filter(|point| !has(s.gone, (*point).into())) {
        if has(s.taken, point.into()) {
            all.push(Rerun { ready: s.ready | 1 << point, ..s });
        } else if s.runs != Runs::Dead {
            let wrong = if s.runs == Runs::Again { s.wrong | 1 << point } else { s.wrong };
            all.push(Rerun { taken: s.taken | 1 << point, wrong, ..s });
        }
    }
    // What the guard does next with the epoch that waits, if it may. Between any two of its steps everything else can happen.
    let done = rule.guard.iter().position(|step| *step == s.guard).map_or(0, |at| at + 1);
    if s.waiting > 0 && done < rule.guard.len() {
        let after = Rerun { guard: rule.guard[done], ..s };
        match rule.guard[done] {
            Guard::SawReady if has(s.ready, s.waiting.into()) => all.push(after),
            Guard::SawProcess if s.runs == Runs::First => all.push(after),
            Guard::Noted => all.push(Rerun { note: s.waiting, ..after }),
            Guard::Opened => all.push(Rerun { let_out: s.waiting, ..after }),
            Guard::Waits | Guard::SawReady | Guard::SawProcess => {}
        }
    } else if s.waiting > 0 {
        all.push(Rerun { gone: s.gone | ((1 << s.waiting) - 1), ..idle }); // the points before it are removed
    }
    let left = s.ready & !s.gone;
    if s.runs != Runs::First && s.waiting == 0 && s.note > 0 && s.way < rule.way.len() {
        let after = Rerun { way: s.way + 1, ..s };
        let but = |point: u8| s.gone | (((1 << EPOCHS) - 1) << 1) & !point;
        match rule.way[s.way] {
            Way::AllButTheNoted => all.push(Rerun { gone: but(1 << s.note), ..after }),
            Way::AllButTheOldest => all.push(Rerun { gone: but(left.isolate_lowest_one()), ..after }),
            Way::Fence if s.runs == Runs::Again => all.push(Rerun { fenced: true, ..after }),
            Way::Fence => {}
        }
    }
    if rule.verdict && s.runs == Runs::Again && left != 0 {
        all.push(Rerun { fenced: true, ..s });
    }
    for agent in 0..2 {
        let here = agent == 0;
        if !s.fenced || s.made > 0 || here && s.way < rule.way.len() {
            continue;
        }
        let mut chosen = s.chosen;
        if chosen[agent] == 0 {
            chosen[agent] = left.checked_ilog2().unwrap_or(0) as u8;
            all.push(Rerun { chosen, ..s });
        } else {
            let made = if has(s.gone, chosen[agent].into()) { 0 } else { chosen[agent] };
            chosen[agent] = 0;
            all.push(Rerun { chosen, made, ..s });
        }
    }
    if s.made > 0 && has(s.gone, s.made.into()) {
        all.push(Rerun { made: 0, stuck: !rule.called_off_is_no_end, ..s });
    } else if s.made > 0 {
        all.push(Rerun { started: true, ..s });
    }
    all
}

/// The machine goes on from a point of its second run or from one that does not know what was let out, or nobody can go on any more.
fn lost(s: Rerun) -> bool {
    let badly = s.started && (has(s.wrong, s.made.into()) || s.let_out > s.made);
    badly || s.stuck || s.fenced && s.ready & !s.gone == 0
}

#[test]
fn a_run_that_died_goes_on_from_what_it_had_let_out() {
    use Guard::{Noted, Opened, SawProcess, SawReady};
    use Way::{AllButTheNoted, AllButTheOldest, Fence};
    let right = Rule {
        guard: &[SawReady, SawProcess, Noted, Opened],
        way: &[AllButTheNoted, Fence],
        called_off_is_no_end: true,
        verdict: false,
    };
    let (states, found) = explore(|s| next_in_rerun(s, right), lost);
    assert_eq!(found, None);
    assert!(states > 5_000, "the model has only {states} states");
    assert!(explore(|s| next_in_rerun(s, right), |s| s.started).1.is_some(), "it never goes on");
    let wrong = |rule: Rule| explore(|s| next_in_rerun(s, rule), lost).1.is_some();
    let guard = |guard| wrong(Rule { guard, ..right });
    assert!(guard(&[SawReady, SawProcess, Opened, Noted]), "the agent can die between the two");
    assert!(guard(&[SawReady, Noted, Opened]), "the noted point can be of the second run");
    assert!(guard(&[SawProcess, SawReady, Noted, Opened]), "the process can die between the two");
    let way = |way| wrong(Rule { way, ..right });
    assert!(way(&[Fence]), "the newest point can be of the second run");
    assert!(way(&[AllButTheOldest, Fence]), "the oldest can be there still although the next epoch was let out");
    assert!(way(&[Fence, AllButTheNoted]), "the other agent goes on as soon as there is a fence");
    // What stays: another server that calls this one silent knows no note. If it does so before the removal, it can choose the wrong point.
    let silent = Rule { verdict: true, ..right };
    assert!(wrong(silent));
    // But somebody can always go on, also when the point goes under a machine that has not started.
    let nobody_goes_on =
        |rule| explore(|s| next_in_rerun(s, rule), |s| s.stuck || s.fenced && s.ready & !s.gone == 0).1;
    assert_eq!(nobody_goes_on(silent), None);
    assert_ne!(nobody_goes_on(Rule { called_off_is_no_end: false, ..silent }), None);
}
