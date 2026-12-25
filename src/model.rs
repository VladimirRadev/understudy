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
    /// The second machine: its own first point is ready, its guard has seen its net after that, and has let the epoch out.
    own_ready: bool,
    saw_net: bool,
    let_out: bool,
    /// The second machine is fenced in turn, which frees the address.
    fenced: bool,
    /// The machine that got the address then, and whether it was made from the old point.
    third: Option<bool>,
}

/// When the guard of the second machine removes the old point.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Removes {
    BeforeTheLook,
    BetweenLookAndOpening,
    AfterTheOpening,
}

fn next_in_chain(s: Chain, removes: Removes) -> Vec<Chain> {
    let mut all = vec![Chain { own_ready: true, ..s }, Chain { fenced: true, ..s }];
    let may_remove = match removes {
        Removes::BeforeTheLook => s.own_ready,
        Removes::BetweenLookAndOpening => s.saw_net,
        Removes::AfterTheOpening => s.let_out,
    };
    if may_remove {
        all.push(Chain { old_point_gone: true, ..s });
    }
    if s.own_ready && !s.fenced && (s.old_point_gone || removes != Removes::BeforeTheLook) {
        all.push(Chain { saw_net: true, ..s });
    }
    if s.saw_net && (s.old_point_gone || removes != Removes::BetweenLookAndOpening) {
        all.push(Chain { let_out: true, ..s });
    }
    if s.fenced && s.third.is_none() {
        // The takeover of the second machine reads its points after the fence.
        if s.own_ready || !s.old_point_gone {
            all.push(Chain { third: Some(!s.own_ready), ..s });
        }
        // An agent that has not seen that the first machine has a successor starts it once more.
        if !s.old_point_gone {
            all.push(Chain { third: Some(true), ..s });
        }
    }
    all
}

/// The old point has the address although the second machine has said more than it, or still can.
fn taken_back(s: Chain) -> bool {
    s.third == Some(true) && s.let_out
}

#[test]
fn a_late_agent_cannot_take_a_machine_back_to_an_old_point() {
    assert_eq!(explore(|s| next_in_chain(s, Removes::BeforeTheLook), taken_back).1, None);
    for removes in [Removes::BetweenLookAndOpening, Removes::AfterTheOpening] {
        assert_ne!(explore(|s| next_in_chain(s, removes), taken_back).1, None, "{removes:?}");
    }
}
