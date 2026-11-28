//! `replay <run-dir|run-id> [--tick N] [--events] [--observations]`.
//!
//! Prints what the run **recorded**: nothing is simulated. The record is
//! validated first (`RunRecord::from_files`), so a damaged or edited run is
//! refused with the file named, rather than shown.

use super::fail;
use crate::fmt::event_line;
use crate::runs::{load_run, print_run_report};
use gor_core::units::uj_as_wh;
use gor_sim::{Observation, ObservationFate, RunRecord};
use std::io::Write;
use std::path::Path;

/// Which parts of the record to print.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReplayOptions {
    /// The recorded state (and events) at this tick.
    pub tick: Option<u64>,
    /// The event list (all of it, or only the events of `tick`).
    pub events: bool,
    /// The observation list (all of it, or only those captured or delivered at `tick`).
    pub observations: bool,
}

fn observation_line(o: &Observation) -> String {
    let fate = match o.fate {
        ObservationFate::Delivered { delivery_tick } if delivery_tick > o.capture_tick => {
            format!("delivered at tick {delivery_tick} (delayed {} ticks)", delivery_tick - o.capture_tick)
        }
        ObservationFate::Delivered { delivery_tick } => format!("delivered at tick {delivery_tick} (immediately)"),
        ObservationFate::OnBoard => "undelivered: still on board at the end of the run".to_string(),
        ObservationFate::Lost => "lost: on-board buffer full".to_string(),
    };
    format!(
        "{}  {}  captured at tick {}  pos ({}, {}, {}) mm  stop {}  energy {} uJ  {fate}",
        o.id,
        o.vehicle,
        o.capture_tick,
        o.pos.x_mm,
        o.pos.y_mm,
        o.pos.z_mm,
        o.stop_id.as_ref().map_or_else(|| "-".to_string(), ToString::to_string),
        o.energy_uj
    )
}

fn print_state(record: &RunRecord, tick: u64, out: &mut dyn Write) {
    let snap = &record.states[usize::try_from(tick).expect("a recorded tick fits usize")];
    let last = record.states.len() - 1;
    let _ = writeln!(
        out,
        "recorded state at tick {tick} of {last}  service {}  snapshot digest {}",
        if snap.service_available { "available" } else { "UNAVAILABLE" },
        crate::fmt::short(&snap.digest())
    );
    for v in &snap.vehicles {
        let mut line = format!(
            "vehicle {}  mode {}  pos x_mm {} y_mm {} z_mm {}  progress_um {}  energy {} uJ ({} of {} Wh)  buffered {}  overflowed {}",
            v.id,
            v.mode.key(),
            v.pos.x_mm,
            v.pos.y_mm,
            v.pos.z_mm,
            v.progress_um,
            v.energy_uj,
            uj_as_wh(v.energy_uj),
            uj_as_wh(v.capacity_uj),
            v.buffered,
            v.overflowed
        );
        if let Some(seg) = &v.blocked_segment {
            line.push_str(&format!("  blocked at segment {seg}"));
        }
        if let Some(stop) = &v.at_stop {
            line.push_str(&format!("  inspecting stop {stop}"));
        }
        let _ = writeln!(out, "{line}");
    }
}

/// `replay <run>`
pub fn replay(home: &Path, run: &str, opts: &ReplayOptions, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let (record, location) = match load_run(home, run) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    let last = (record.states.len() - 1) as u64;
    if let Some(t) = opts.tick
        && t > last
    {
        return fail(
            err,
            format!(
                "tick {t} is beyond the last recorded tick of {} ({last}). Remedy: choose a tick from 0 to {last}",
                location.display()
            ),
        );
    }
    let nothing_asked = opts.tick.is_none() && !opts.events && !opts.observations;
    if nothing_asked {
        let id = location.file_name().map_or_else(|| run.to_string(), |n| n.to_string_lossy().into_owned());
        print_run_report(&record, &id, &format!("validated {}", location.display()), out);
        return 0;
    }
    if let Some(t) = opts.tick {
        print_state(&record, t, out);
    }
    let in_scope = |tick: u64| opts.tick.is_none_or(|t| t == tick);
    if opts.events || opts.tick.is_some() {
        let events: Vec<_> = record.events.iter().filter(|e| in_scope(e.tick)).collect();
        match opts.tick {
            Some(t) => {
                let _ = writeln!(out, "events at tick {t}: {}", events.len());
            }
            None => {
                let _ = writeln!(out, "events: {}", events.len());
            }
        }
        for e in events {
            let _ = writeln!(out, "  {}", event_line(e));
        }
    }
    if opts.observations {
        let obs: Vec<&Observation> = record
            .observations
            .iter()
            .filter(|o| opts.tick.is_none_or(|t| o.capture_tick == t || o.delivery_tick() == Some(t)))
            .collect();
        match opts.tick {
            Some(t) => {
                let _ = writeln!(out, "observations captured or delivered at tick {t}: {}", obs.len());
            }
            None => {
                let _ = writeln!(out, "observations: {}", obs.len());
            }
        }
        for o in obs {
            let _ = writeln!(out, "  {}", observation_line(o));
        }
    }
    0
}
