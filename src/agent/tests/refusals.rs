//! What becomes of a takeover whose new machine is refused. Trial only, for virtax's releases after 0.1.21.

use super::chains::{ONE_NET, no_port};
use super::*;

/// w0 is dead, and the agents of the other two look for about five seconds. Answers how many machines were made, how many creates were asked for,
/// and whether the point is still there.
async fn tried(refuse: impl FnOnce(&mut World)) -> (usize, usize, bool) {
    let (control, _running) = no_port(ONE_NET).await;
    let (b, c) = (agent("B", "w1").await, agent("C", "w2").await);
    refuse(&mut lock(&control.world));
    for _ in 0..20 {
        sleep(LOOK).await;
        chains::look(&b, &["w0"]).await;
        chains::look(&c, &["w0"]).await;
    }
    let world = lock(&control.world);
    let tried = (world.made.len(), world.asked.len(), world.points.iter().any(|point| point.id == "p1"));
    println!("made {}, asked for {}, its point is there: {}", tried.0, tried.1, tried.2);
    tried
}

#[tokio::test]
async fn without_room_in_the_cluster_no_machine_is_made() {
    let (made, asked, point) = tried(|world| world.no_room = true).await;
    assert!(made == 0 && asked > 0 && point);
}

#[tokio::test]
async fn a_machine_that_its_worker_cannot_start_yet_is_the_only_one() {
    let (made, _, point) = tried(|world| world.slow_start = true).await;
    assert!(made == 1 && point);
}

/// A known fault, not a promise. The agent takes a start that was called off for one whose point is gone.
#[tokio::test]
async fn a_start_that_its_worker_calls_off_makes_machine_after_machine() {
    let (made, _, point) = tried(|world| world.calls_off = true).await;
    assert!(made > 3 && point, "{made}");
}
