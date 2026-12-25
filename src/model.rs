//! The rule by which `guard` lets an epoch out and `take_over` picks a point, as a small model: every order in which their
//! steps, late reports, a crash of the agent, and a cut that heals can fall, a takeover on a wrong verdict included.
//!
//! What must hold: once a takeover has picked its point, no epoch after that point was, or ever will be, let out.
//!
//! The second model is of a machine that is taken over again before it has let anything out, while an agent that is late
//! still wants to start the first machine from its old point.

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

/// The first machine is fenced and has one safe point, the old one. A second machine was made from it and has the address.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
struct Chain {
    /// The first machine's point is gone.
    old_point_gone: bool,
    /// The second machine: whether its own first point is ready, and how many steps its guard has taken after that.
    own_ready: bool,
    steps: usize,
    let_out: bool,
    /// The second machine is fenced in turn, which frees the address.
    fenced: bool,
    /// The machine that got the address then, and who made it.
    third: Option<Third>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Third {
    /// The takeover of the second machine, from that one's own point or, if none was ready, from the old one.
    FromOwn,
    FromOld,
    /// An agent that has not seen that the first machine has a successor, and starts it once more from the old point.
    Late,
}

/// What the guard of the second machine does once its first own point is ready.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    /// It goes on only if the machine still has its net.
    Look,
    Remove,
    Open,
}

fn next_in_chain(s: Chain, guard: &[Step]) -> Vec<Chain> {
    let mut all = vec![Chain { own_ready: true, ..s }, Chain { fenced: true, ..s }];
    if s.own_ready && s.steps < guard.len() {
        let done = Chain { steps: s.steps + 1, ..s };
        match guard[s.steps] {
            Step::Look if s.fenced => {}
            Step::Look => all.push(done),
            Step::Remove => all.push(Chain { old_point_gone: true, ..done }),
            Step::Open => all.push(Chain { let_out: true, ..done }),
        }
    }
    if s.fenced && s.third.is_none() {
        if s.own_ready {
            all.push(Chain { third: Some(Third::FromOwn), ..s });
        } else if !s.old_point_gone {
            all.push(Chain { third: Some(Third::FromOld), ..s });
        }
        if !s.old_point_gone {
            all.push(Chain { third: Some(Third::Late), ..s });
        }
    }
    all
}

/// A machine goes on from the old point although the second one has said more, or still will.
fn taken_back(s: Chain) -> bool {
    matches!(s.third, Some(Third::FromOld | Third::Late)) && s.let_out
}

/// The point that the takeover of the second machine goes on from is taken away from it.
fn stranded(s: Chain) -> bool {
    s.third == Some(Third::FromOld) && s.old_point_gone
}

#[test]
fn a_chain_of_takeovers_is_neither_taken_back_nor_stranded() {
    use Step::{Look, Open, Remove};
    let bad = |guard: &'static [Step]| {
        [taken_back, stranded].map(|bad| explore(|s| next_in_chain(s, guard), bad).1.is_some())
    };
    assert_eq!(bad(&[Look, Remove, Look, Open]), [false, false]);
    assert_eq!(bad(&[Look, Open, Remove]), [true, false], "a late agent finds the old point");
    assert_eq!(bad(&[Look, Remove, Open]), [true, false], "a late agent was quicker than the removal");
    assert_eq!(bad(&[Remove, Look, Open]), [false, true], "the second machine was fenced before its point was ready");
}
