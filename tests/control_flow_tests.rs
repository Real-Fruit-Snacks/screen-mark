//! How the event loop waits between events, and that it doesn't once it
//! is exiting.

use std::time::{Duration, Instant};

use screen_mark::state::control_flow;
use winit::event_loop::ControlFlow;

#[test]
fn a_loop_that_is_exiting_does_not_wait() {
    // winit leaves the loop only after its next wait. Quit from the tray
    // and the restart after an update ask for it just before that wait,
    // and on a quiet desktop nothing may end the wait for minutes.
    let soon = Instant::now() + Duration::from_secs(1);
    assert_eq!(control_flow(true, None), ControlFlow::Poll);
    assert_eq!(control_flow(true, Some(soon)), ControlFlow::Poll);
}

#[test]
fn a_running_loop_waits_for_its_next_wake_or_for_an_event() {
    let soon = Instant::now() + Duration::from_secs(1);
    assert_eq!(
        control_flow(false, Some(soon)),
        ControlFlow::WaitUntil(soon)
    );
    assert_eq!(control_flow(false, None), ControlFlow::Wait);
}
