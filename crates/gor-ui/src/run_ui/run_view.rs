//! What the run screens read: a borrowed, read-only view of a run.
//!
//! The host owns the engine and the store. Each frame it builds a [`RunView`]: either from a
//! finished [`RunData`] (the record plus its metrics, computed once when the run ended or was
//! opened from the store) or, while the run is still being computed, straight from the
//! [`gor_sim::Engine`] ([`RunView::live`]; metrics are not available yet).
//!
//! The replay cursor is the host's ([`crate::run_ui::ReplayCursor`]); the view only carries it.
//! `recording[tick]` is the canonical snapshot of that tick, so the canvas, inspector and 3D view
//! show exactly what the user saw while the run was computed.

use gor_analysis::RunMetrics;
use gor_core::event::{Event, EventKind};
use gor_core::snapshot::WorldSnapshot;
use gor_sim::{Engine, Observation, RunManifest, RunRecord};

/// The finished-run results the metrics panel needs: the record (for `gor_analysis::evidence`) and
/// the metrics computed from it.
#[derive(Clone, Copy, Debug)]
pub struct RunResults<'a> {
    pub record: &'a RunRecord,
    pub metrics: &'a RunMetrics,
}

/// A finished run held by the host: the record and its metrics, computed once.
#[derive(Clone, Debug)]
pub struct RunData {
    pub record: RunRecord,
    pub metrics: RunMetrics,
}

impl RunData {
    /// Compute the metrics of `record`.
    pub fn new(record: RunRecord) -> Self {
        let metrics = RunMetrics::from_record(&record);
        Self { record, metrics }
    }

    /// The view of this run with the replay cursor at `cursor_tick`.
    pub fn view(&self, cursor_tick: u64, replaying: bool) -> RunView<'_> {
        RunView {
            manifest: &self.record.manifest,
            recording: &self.record.states,
            events: &self.record.events,
            observations: &self.record.observations,
            results: Some(RunResults { record: &self.record, metrics: &self.metrics }),
            cursor_tick,
            replaying,
        }
    }
}

/// Everything the run screens read about one run. Cheap to build every frame.
#[derive(Clone, Copy, Debug)]
pub struct RunView<'a> {
    pub manifest: &'a RunManifest,
    /// `recording[t]` is the snapshot of tick `t`.
    pub recording: &'a [WorldSnapshot],
    /// The event log, in sequence order.
    pub events: &'a [Event],
    /// Observations with their current fate (`OnBoard` is provisional until the run ends).
    pub observations: &'a [Observation],
    /// Metrics and evidence; `None` while the run is still being computed.
    pub results: Option<RunResults<'a>>,
    /// The replay cursor (the tick the screens show).
    pub cursor_tick: u64,
    /// Whether the host is advancing the cursor on its own.
    pub replaying: bool,
}

impl<'a> RunView<'a> {
    /// A view of an engine's run so far. Metrics need a finished record, so `results` is `None`.
    pub fn live(engine: &'a Engine, cursor_tick: u64, replaying: bool) -> Self {
        RunView {
            manifest: engine.manifest(),
            recording: engine.recording(),
            events: engine.events().events(),
            observations: engine.observations(),
            results: None,
            cursor_tick,
            replaying,
        }
    }

    /// The last recorded tick.
    pub fn final_tick(&self) -> u64 {
        (self.recording.len() as u64).saturating_sub(1)
    }

    /// The cursor, clamped to the recorded ticks.
    pub fn cursor(&self) -> u64 {
        self.cursor_tick.min(self.final_tick())
    }

    /// The recorded snapshot at the cursor: what the canvas, inspector and 3D view show.
    pub fn snapshot(&self) -> Option<&'a WorldSnapshot> {
        self.recording.get(self.cursor() as usize)
    }

    /// Duration of one tick in milliseconds.
    pub fn tick_ms(&self) -> u32 {
        self.manifest.plan.tick_ms
    }

    /// The run is over (a `run.finished` event exists).
    pub fn is_finished(&self) -> bool {
        self.events.iter().rev().any(|e| e.kind == EventKind::RunFinished)
    }

    /// Ticks that have at least one event, ascending and unique.
    pub fn event_ticks(&self) -> Vec<u64> {
        let mut ticks: Vec<u64> = self.events.iter().map(|e| e.tick).collect();
        ticks.sort_unstable();
        ticks.dedup();
        ticks
    }
}

/// `mm:ss` of a tick (`mm` grows past 59 for long runs): tick 10 at 1000 ms is `00:10`.
pub fn mm_ss(tick: u64, tick_ms: u32) -> String {
    let total_s = tick.saturating_mul(u64::from(tick_ms)) / 1_000;
    format!("{:02}:{:02}", total_s / 60, total_s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mm_ss_formats_minutes_and_seconds() {
        assert_eq!(mm_ss(0, 1_000), "00:00");
        assert_eq!(mm_ss(10, 1_000), "00:10");
        assert_eq!(mm_ss(75, 1_000), "01:15");
        assert_eq!(mm_ss(900, 1_000), "15:00");
        assert_eq!(mm_ss(3, 500), "00:01");
        assert_eq!(mm_ss(7_200, 1_000), "120:00");
    }
}
