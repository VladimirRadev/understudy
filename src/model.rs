//! The rule by which `guard` lets an epoch out and `take_over` picks a point, as a small model: every order in which their
//! steps, late reports, a crash of the agent, and a cut that heals can fall, a takeover on a wrong verdict included.
//!
//! What must hold: once a takeover has picked its point, no epoch after that point was, or ever will be, let out.

use std::collections::HashSet;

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

/// Every state that can be reached; the first in which something was let out that the takeover does not know, if any.
fn explore(rules: Rules) -> (usize, Option<State>) {
    let mut seen = HashSet::from([State::default()]);
    let mut open = vec![State::default()];
    while let Some(state) = open.pop() {
        if state.picked.is_some_and(|picked| state.let_out > picked) {
            return (seen.len(), Some(state));
        }
        open.extend(next(state, rules).into_iter().filter(|state| seen.insert(*state)));
    }
    (seen.len(), None)
}

#[test]
fn nothing_let_out_is_unknown_to_a_takeover() {
    let (states, lost) = explore(Rules { guard_looks_at_the_net: true, fence_before_picking: true });
    assert_eq!(lost, None);
    assert!(states > 500, "the model has only {states} states");
}

#[test]
fn each_half_of_the_rule_is_needed() {
    for (guard_looks_at_the_net, fence_before_picking) in [(false, true), (true, false)] {
        assert_ne!(explore(Rules { guard_looks_at_the_net, fence_before_picking }).1, None);
    }
}
