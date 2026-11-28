//! `RunController`: pause, resume, single step, per-frame stepping, reset.
//! Playback speed is only how many ticks a frame advances; it never changes
//! what a tick contains.

mod common;

use common::*;
use gor_sim::{Engine, RunController};

fn controller() -> RunController {
    let (w, m) = busy_manifest();
    RunController::new(Engine::new(w, m).unwrap())
}

fn straight_digest() -> String {
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w, m).unwrap();
    e.run_to_end();
    e.events().digest()
}

#[test]
fn a_new_controller_is_paused_at_tick_zero_and_frames_do_nothing_until_resumed() {
    let mut c = controller();
    assert!(c.is_paused());
    assert_eq!(c.engine().tick(), 0);
    assert_eq!(c.frame(10), 0);
    assert_eq!(c.engine().tick(), 0);
    c.resume();
    assert!(!c.is_paused());
    assert_eq!(c.frame(10), 10);
    assert_eq!(c.engine().tick(), 10);
    c.pause();
    assert!(c.is_paused());
    assert_eq!(c.frame(10), 0);
    assert_eq!(c.engine().tick(), 10);
}

#[test]
fn step_advances_exactly_one_tick_whether_paused_or_not_and_stops_at_the_end() {
    let mut c = controller();
    for t in 1..=3 {
        assert!(c.step());
        assert_eq!(c.engine().tick(), t);
        assert!(c.is_paused(), "stepping does not resume");
    }
    c.resume();
    assert!(c.step());
    assert_eq!(c.engine().tick(), 4);
    assert!(!c.is_paused());
    // Run to the end with frames, then step is refused and changes nothing.
    while c.frame(1_000) > 0 {}
    assert!(c.engine().is_finished());
    assert_eq!(c.engine().tick(), 400);
    let events = c.engine().events().len();
    assert!(!c.step());
    assert_eq!(c.engine().events().len(), events);
}

#[test]
fn a_frame_advances_up_to_the_requested_ticks_and_never_past_the_end() {
    let mut c = controller();
    c.resume();
    assert_eq!(c.frame(0), 0);
    assert_eq!(c.frame(1), 1);
    assert_eq!(c.frame(250), 250);
    assert_eq!(c.engine().tick(), 251);
    assert_eq!(c.frame(1_000), 149, "only the remaining ticks are advanced");
    assert!(c.engine().is_finished());
    assert_eq!(c.frame(5), 0);
    assert_eq!(c.engine().tick(), 400);
}

#[test]
fn playback_speed_does_not_change_the_events() {
    let reference = straight_digest();
    for per_frame in [1u32, 2, 7, 60, 399, 400, 10_000] {
        let mut c = controller();
        c.resume();
        while c.frame(per_frame) > 0 {}
        assert_eq!(c.engine().events().digest(), reference, "{per_frame} ticks per frame");
    }
}

#[test]
fn pausing_between_frames_changes_nothing() {
    let reference = straight_digest();
    let mut c = controller();
    c.resume();
    let mut frames = 0;
    while !c.engine().is_finished() {
        frames += 1;
        c.frame(13);
        c.pause();
        assert_eq!(c.frame(13), 0);
        c.resume();
    }
    assert!(frames > 20);
    assert_eq!(c.engine().events().digest(), reference);
}

#[test]
fn reset_rebuilds_from_the_same_manifest_at_tick_zero_paused() {
    let fresh = controller();
    let (fresh_events, fresh_recording) = (fresh.engine().events().digest(), fresh.engine().recording().to_vec());

    let mut c = controller();
    c.resume();
    c.frame(120);
    assert_eq!(c.engine().tick(), 120);
    c.reset().unwrap();
    assert!(c.is_paused());
    assert_eq!(c.engine().tick(), 0);
    assert!(!c.engine().is_finished());
    assert_eq!(c.engine().events().digest(), fresh_events);
    assert_eq!(c.engine().recording(), fresh_recording.as_slice());
    // And it runs to the same end as an engine that never reset.
    c.resume();
    while c.frame(77) > 0 {}
    assert_eq!(c.engine().events().digest(), straight_digest());

    // Reset after a finished run, and after a truncated one.
    c.reset().unwrap();
    assert_eq!(c.engine().tick(), 0);
    assert!(c.step());
    c.stop_early();
    assert!(c.engine().is_truncated());
    c.reset().unwrap();
    assert!(!c.engine().is_truncated() && !c.engine().is_finished());
    assert_eq!(c.engine().tick(), 0);
}

#[test]
fn the_controller_can_stop_a_run_early_and_hand_the_engine_back() {
    let mut c = controller();
    c.resume();
    c.frame(40);
    c.stop_early();
    assert!(c.engine().is_finished() && c.engine().is_truncated());
    assert!(!c.step());
    let engine = c.into_engine();
    assert_eq!(engine.tick(), 40);
    assert!(!engine.summary().comparable);
}
