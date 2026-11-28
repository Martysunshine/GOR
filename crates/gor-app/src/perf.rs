//! The performance record (`perf.json`): honest timings of the first runnable milestone.
//!
//! Nothing here passes or fails anything: the 30 s startup and 1 s view-switch targets
//! (decision D-19) are written next to the measured values so a reader can compare them.
//! A value that could not be measured is the string `"n/a: <why>"`, never a made-up number.

use std::time::Instant;

use serde_json::{Value, json};

use crate::win;

/// Cached startup target (A1-1c, MAP-002), seconds.
pub const STARTUP_TARGET_S: u64 = 30;
/// 2D/3D view switch target (A4-7), seconds.
pub const VIEW_SWITCH_TARGET_S: u64 = 1;

/// A measurement that started with a user action and ends with the first frame that shows its
/// result.
#[derive(Clone, Debug, PartialEq)]
pub enum Measure {
    StartToAtlas,
    OpenExercise,
    SwitchTo3d,
    SwitchTo2d,
    JumpKm(String),
}

/// What is measured and when.
#[derive(Debug, Default)]
pub struct PerfRecorder {
    first_frame_ms: Option<f64>,
    start_to_atlas_ms: Option<f64>,
    open_exercise_ms: Option<f64>,
    atlas_visited: bool,
    atlas_to_exercise_ms: Option<f64>,
    switch_2d_to_3d_ms: Vec<f64>,
    switch_2d_to_3d_na: Option<String>,
    switch_3d_to_2d_ms: Vec<f64>,
    jumps: Vec<(String, f64)>,
    pending: Vec<(Measure, Instant)>,
    notes: Vec<String>,
}

fn ms(since: Instant, now: Instant) -> f64 {
    now.saturating_duration_since(since).as_secs_f64() * 1000.0
}

impl PerfRecorder {
    /// The first frame was drawn. `since_main` is the fallback when the OS cannot say when the
    /// process was created.
    pub fn first_frame(&mut self, since_main: Instant, now: Instant) {
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(win::own_process_age_ms().unwrap_or_else(|| ms(since_main, now)));
        }
    }

    /// The user (or a script) did something whose result is measured.
    pub fn begin(&mut self, what: Measure, now: Instant) {
        if what == Measure::StartToAtlas {
            self.atlas_visited = true;
        }
        self.pending.retain(|(m, _)| m != &what);
        self.pending.push((what, now));
    }

    /// Whether `what` is waiting for its result.
    pub fn is_pending(&self, what: &Measure) -> bool {
        self.pending.iter().any(|(m, _)| m == what)
    }

    /// The jump-to-km measurements that are waiting for a frame.
    pub fn pending_jumps(&self) -> Vec<Measure> {
        self.pending.iter().filter(|(m, _)| matches!(m, Measure::JumpKm(_))).map(|(m, _)| m.clone()).collect()
    }

    /// The first frame that shows the result of `what` was drawn.
    pub fn finish(&mut self, what: &Measure, now: Instant) {
        let Some(at) = self.pending.iter().position(|(m, _)| m == what) else { return };
        let (_, since) = self.pending.remove(at);
        let value = ms(since, now);
        match what {
            Measure::StartToAtlas => self.start_to_atlas_ms = Some(value),
            Measure::OpenExercise => {
                self.open_exercise_ms = Some(value);
                if self.atlas_visited {
                    self.atlas_to_exercise_ms = Some(value);
                }
            }
            Measure::SwitchTo3d => self.switch_2d_to_3d_ms.push(value),
            Measure::SwitchTo2d => self.switch_3d_to_2d_ms.push(value),
            Measure::JumpKm(km) => self.jumps.push((km.clone(), value)),
        }
    }

    /// A pending measurement can never finish (e.g. the 3D view is unavailable).
    pub fn give_up(&mut self, what: &Measure, why: &str) {
        if self.pending.iter().any(|(m, _)| m == what) {
            self.pending.retain(|(m, _)| m != what);
            if *what == Measure::SwitchTo3d {
                self.switch_2d_to_3d_na = Some(why.to_owned());
            }
        }
    }

    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    /// The record. `worker_peak` is the 3D worker's peak working set, if there was one.
    pub fn to_json(&self, worker_peak: Option<u64>, build: &str) -> Value {
        let number_or_na = |v: Option<f64>, why: &str| v.map_or_else(|| json!(format!("n/a: {why}")), |v| json!(round1(v)));
        let first = |list: &[f64]| list.first().copied();
        let warm = |list: &[f64]| list.get(1..).and_then(|rest| rest.iter().copied().reduce(f64::min));
        let na3d = self.switch_2d_to_3d_na.clone().unwrap_or_else(|| "the 3D view was not shown".to_owned());
        json!({
            "schema": 1,
            "build": build,
            "os": std::env::consts::OS,
            "targets": {
                "cached_startup_s": STARTUP_TARGET_S,
                "view_switch_s": VIEW_SWITCH_TARGET_S,
                "note": "recorded next to the values; not evaluated here (decision D-19)",
            },
            "process_start_to_first_frame_ms": number_or_na(self.first_frame_ms, "no frame was drawn"),
            "start_to_atlas_ms": number_or_na(self.start_to_atlas_ms, "the atlas was not opened"),
            "atlas_to_exercise_ms": number_or_na(self.atlas_to_exercise_ms, "the exercise was not opened after the atlas"),
            "open_exercise_ms": number_or_na(self.open_exercise_ms, "the exercise was not opened"),
            "view_switch_ms": {
                "two_d_to_three_d_first": number_or_na(first(&self.switch_2d_to_3d_ms), &na3d),
                "two_d_to_three_d_warm": number_or_na(warm(&self.switch_2d_to_3d_ms), &format!("{na3d}; needs a second switch")),
                "three_d_to_two_d": number_or_na(first(&self.switch_3d_to_2d_ms), "the 2D view was not selected after 3D"),
            },
            "peak_working_set_bytes": {
                "app": win::own_peak_working_set().map_or_else(|| json!("n/a: not measurable on this platform"), |v| json!(v)),
                "worker": worker_peak.map_or_else(|| json!("n/a: no 3D worker was running"), |v| json!(v)),
            },
            "jump_to_km": self.jumps.iter().map(|(km, t)| json!({"km": km, "ms": round1(*t)})).collect::<Vec<_>>(),
            "notes": self.notes,
        })
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_measure_runs_from_the_action_to_the_frame() {
        let mut p = PerfRecorder::default();
        let t0 = Instant::now();
        p.begin(Measure::StartToAtlas, t0);
        assert!(p.is_pending(&Measure::StartToAtlas));
        p.finish(&Measure::StartToAtlas, t0 + Duration::from_millis(250));
        p.begin(Measure::OpenExercise, t0);
        p.finish(&Measure::OpenExercise, t0 + Duration::from_millis(40));
        let j = p.to_json(None, "test");
        assert_eq!(j["start_to_atlas_ms"], json!(250.0));
        assert_eq!(j["atlas_to_exercise_ms"], json!(40.0), "the atlas was visited first");
        assert_eq!(j["targets"]["cached_startup_s"], json!(30));
        assert_eq!(j["targets"]["view_switch_s"], json!(1));
        assert_eq!(j["view_switch_ms"]["two_d_to_three_d_first"], json!("n/a: the 3D view was not shown"));
        assert_eq!(j["peak_working_set_bytes"]["worker"], json!("n/a: no 3D worker was running"));
    }

    #[test]
    fn the_first_switch_is_cold_and_the_best_later_one_is_warm() {
        let mut p = PerfRecorder::default();
        let t0 = Instant::now();
        for (i, wait) in [3000u64, 120, 80].iter().enumerate() {
            p.begin(Measure::SwitchTo3d, t0);
            p.finish(&Measure::SwitchTo3d, t0 + Duration::from_millis(*wait));
            assert_eq!(p.switch_2d_to_3d_ms.len(), i + 1);
        }
        let j = p.to_json(Some(1), "test");
        assert_eq!(j["view_switch_ms"]["two_d_to_three_d_first"], json!(3000.0));
        assert_eq!(j["view_switch_ms"]["two_d_to_three_d_warm"], json!(80.0));
    }

    #[test]
    fn an_unavailable_worker_is_recorded_as_not_available_not_as_zero() {
        let mut p = PerfRecorder::default();
        p.begin(Measure::SwitchTo3d, Instant::now());
        p.give_up(&Measure::SwitchTo3d, "3D unavailable: The 3D worker could not start");
        let j = p.to_json(None, "test");
        assert_eq!(j["view_switch_ms"]["two_d_to_three_d_first"], json!("n/a: 3D unavailable: The 3D worker could not start"));
    }
}
