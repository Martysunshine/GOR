//! A run written as files, and read back with every consistency check.
//!
//! | File | Content |
//! | --- | --- |
//! | `manifest.json` | the run manifest, pretty-printed |
//! | `events.jsonl` | one canonical event per line |
//! | `observations.jsonl` | one canonical observation per line |
//! | `states.jsonl` | one canonical snapshot per tick, ticks `0..=final` |
//! | `summary.json` | the canonical [`RunSummary`] |
//!
//! [`RunRecord::from_files`] does not trust the files: sequence numbers must be
//! contiguous, ticks non-decreasing, there must be exactly one snapshot per tick,
//! the event digest must recompute, the observations and the per-tick buffer
//! counts must agree with the event log, and the summary must equal a fresh
//! recomputation. It needs no world. [`RunRecord::reproduce`] additionally
//! re-runs the manifest and compares everything, which is the only thing that
//! earns the word "reproduced".

use crate::engine::Engine;
use crate::manifest::RunManifest;
use crate::observation::{Observation, ObservationFate};
use crate::summary::RunSummary;
use gor_core::canon::to_canonical_bytes;
use gor_core::event::{Event, EventKind, Reason, parse_jsonl};
use gor_core::ids::{ObservationId, VehicleId};
use gor_core::snapshot::WorldSnapshot;
use gor_core::world::World;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const MANIFEST_FILE: &str = "manifest.json";
pub const EVENTS_FILE: &str = "events.jsonl";
pub const OBSERVATIONS_FILE: &str = "observations.jsonl";
pub const STATES_FILE: &str = "states.jsonl";
pub const SUMMARY_FILE: &str = "summary.json";

/// Everything a run produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub manifest: RunManifest,
    pub events: Vec<Event>,
    pub observations: Vec<Observation>,
    /// `states[t]` is the snapshot of tick `t`.
    pub states: Vec<WorldSnapshot>,
    pub summary: RunSummary,
}

impl RunRecord {
    /// Capture the engine's run so far (a finished run for a complete record).
    pub fn from_engine(engine: &Engine) -> RunRecord {
        RunRecord {
            manifest: engine.manifest().clone(),
            events: engine.events().events().to_vec(),
            observations: engine.observations().to_vec(),
            states: engine.recording().to_vec(),
            summary: engine.summary(),
        }
    }

    /// The record as files, keyed by file name.
    pub fn to_files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        files.insert(MANIFEST_FILE.to_string(), self.manifest.to_json_pretty().into_bytes());
        files.insert(EVENTS_FILE.to_string(), jsonl(&self.events));
        files.insert(OBSERVATIONS_FILE.to_string(), jsonl(&self.observations));
        files.insert(STATES_FILE.to_string(), jsonl(&self.states));
        files.insert(SUMMARY_FILE.to_string(), self.summary.to_canonical_bytes());
        files
    }

    /// Read and validate a record. Any problem is returned as a message that
    /// names the file (and line) at fault.
    pub fn from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<RunRecord, String> {
        let get = |name: &str| files.get(name).ok_or_else(|| format!("{name} is missing from the run record"));
        let text = |name: &str| {
            std::str::from_utf8(get(name)?).map_err(|e| format!("{name} is not UTF-8 text: {e}")).map(str::to_string)
        };
        let manifest = RunManifest::from_json(&text(MANIFEST_FILE)?)?;
        let events = parse_jsonl(get(EVENTS_FILE)?).map_err(|e| format!("{EVENTS_FILE}: {e}"))?;
        let observations = parse_lines::<Observation>(get(OBSERVATIONS_FILE)?, OBSERVATIONS_FILE)?;
        let states = parse_lines::<WorldSnapshot>(get(STATES_FILE)?, STATES_FILE)?;
        let summary: RunSummary =
            serde_json::from_str(&text(SUMMARY_FILE)?).map_err(|e| format!("{SUMMARY_FILE} is not readable: {e}"))?;
        let record = RunRecord { manifest, events, observations, states, summary };
        record.validate()?;
        Ok(record)
    }

    /// Every internal consistency check (see the module docs).
    pub fn validate(&self) -> Result<(), String> {
        let m = &self.manifest;
        m.check_consistent()?;
        let plan = &m.plan;
        let vehicle_ids: Vec<&VehicleId> = m.vehicles.iter().map(|v| &v.vehicle_id).collect();

        // Snapshots: exactly one per tick, 0..=final.
        if self.states.is_empty() {
            return Err(format!("{STATES_FILE} has no snapshots"));
        }
        for (i, s) in self.states.iter().enumerate() {
            if s.tick != i as u64 {
                return Err(format!(
                    "{STATES_FILE} line {}: the snapshot is for tick {} but there must be one snapshot per tick \
                     in order (expected tick {i})",
                    i + 1,
                    s.tick
                ));
            }
            if s.exercise != plan.exercise || s.world_hash != m.world_hash || s.tick_ms != plan.tick_ms {
                return Err(format!(
                    "{STATES_FILE} line {}: the snapshot's exercise, world hash or tick length differs from the manifest",
                    i + 1
                ));
            }
            if s.vehicles.iter().map(|v| &v.id).ne(vehicle_ids.iter().copied()) {
                return Err(format!(
                    "{STATES_FILE} line {}: the snapshot's vehicles differ from the manifest's, or are not in ID order",
                    i + 1
                ));
            }
        }
        let final_tick = (self.states.len() - 1) as u64;
        if final_tick > plan.duration_ticks {
            return Err(format!(
                "{STATES_FILE} runs to tick {final_tick}, beyond the planned {} ticks",
                plan.duration_ticks
            ));
        }

        // Events: contiguous sequence numbers, non-decreasing ticks, framing.
        let Some(first) = self.events.first() else {
            return Err(format!("{EVENTS_FILE} has no events"));
        };
        if first.kind != EventKind::RunStarted || first.tick != 0 {
            return Err(format!("{EVENTS_FILE} line 1: the first event must be run.started at tick 0"));
        }
        let mut previous_tick = 0;
        for (i, e) in self.events.iter().enumerate() {
            if e.seq != i as u64 {
                return Err(format!(
                    "{EVENTS_FILE} line {}: sequence number is {} but sequence numbers must run 0, 1, 2, ... (expected {i})",
                    i + 1,
                    e.seq
                ));
            }
            if e.tick < previous_tick {
                return Err(format!(
                    "{EVENTS_FILE} line {}: tick {} comes after tick {previous_tick}; ticks must not decrease",
                    i + 1,
                    e.tick
                ));
            }
            if e.tick > final_tick {
                return Err(format!(
                    "{EVENTS_FILE} line {}: tick {} is after the last recorded snapshot (tick {final_tick})",
                    i + 1,
                    e.tick
                ));
            }
            previous_tick = e.tick;
        }
        let finishes: Vec<usize> =
            self.events.iter().enumerate().filter(|(_, e)| e.kind == EventKind::RunFinished).map(|(i, _)| i).collect();
        match finishes.as_slice() {
            [] => {}
            [i] => {
                let e = &self.events[*i];
                if *i + 1 != self.events.len() || e.tick != final_tick {
                    return Err(format!(
                        "{EVENTS_FILE} line {}: run.finished must be the last event, at the last recorded tick",
                        i + 1
                    ));
                }
                let ok = match e.reason {
                    Reason::DurationReached => final_tick == plan.duration_ticks,
                    Reason::Truncated => final_tick < plan.duration_ticks,
                    _ => false,
                };
                if !ok {
                    return Err(format!(
                        "{EVENTS_FILE} line {}: run.finished has reason '{}' at tick {final_tick}, which does not fit \
                         a run planned for {} ticks",
                        i + 1,
                        e.reason.key(),
                        plan.duration_ticks
                    ));
                }
            }
            [_, second, ..] => return Err(format!("{EVENTS_FILE} line {}: a second run.finished event", second + 1)),
        }
        if self.summary.event_digest != gor_core::event::digest_events(&self.events)
            || self.summary.event_count != self.events.len() as u64
        {
            return Err(format!(
                "{EVENTS_FILE} does not match the event digest recorded in {SUMMARY_FILE}: the event log was changed \
                 after the run"
            ));
        }

        self.check_events_against_states()?;
        self.check_observations()?;

        let recomputed = RunSummary::compute(m, &self.events, &self.observations, &self.states);
        if self.summary != recomputed {
            return Err(format!("{SUMMARY_FILE} does not match the figures recomputed from the run's own files"));
        }
        Ok(())
    }

    /// Replay the event log tick by tick and compare the service state and each
    /// vehicle's buffered / overflowed counts with the recorded snapshots.
    fn check_events_against_states(&self) -> Result<(), String> {
        let mut service_available = true;
        let mut counts: BTreeMap<&str, (u32, u32)> =
            self.manifest.vehicles.iter().map(|v| (v.vehicle_id.as_str(), (0, 0))).collect();
        let mut index = 0;
        let mut queued: BTreeSet<&ObservationId> = BTreeSet::new();
        for (tick, state) in self.states.iter().enumerate() {
            let tick = tick as u64;
            while index < self.events.len() && self.events[index].tick == tick {
                let e = &self.events[index];
                let line = index + 1;
                let bad = |what: &str| Err(format!("{EVENTS_FILE} line {line}: {what}"));
                match e.kind {
                    EventKind::ServiceUnavailable => {
                        if !service_available {
                            return bad("service.unavailable while the service was already unavailable");
                        }
                        service_available = false;
                    }
                    EventKind::ServiceRestored => {
                        if service_available {
                            return bad("service.restored while the service was already available");
                        }
                        service_available = true;
                    }
                    EventKind::ObservationQueued | EventKind::ObservationOverflow | EventKind::ObservationDelivered => {
                        let Some(slot) = counts.get_mut(e.entity.as_str()) else {
                            return bad("an observation event for a vehicle that is not in the manifest");
                        };
                        let Some(id) = e.observation_id.as_ref() else {
                            return bad("an observation event without an observation ID");
                        };
                        match (e.kind, e.reason) {
                            (EventKind::ObservationQueued, _) => {
                                slot.0 += 1;
                                queued.insert(id);
                            }
                            (EventKind::ObservationOverflow, _) => slot.1 += 1,
                            (_, Reason::Flushed) => {
                                if !queued.remove(id) || slot.0 == 0 {
                                    return bad("a flushed delivery of an observation that was not queued");
                                }
                                slot.0 -= 1;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                index += 1;
            }
            if state.service_available != service_available {
                return Err(format!(
                    "{STATES_FILE} line {}: the snapshot says the service is {} but the events say {}",
                    tick + 1,
                    availability(state.service_available),
                    availability(service_available)
                ));
            }
            for v in &state.vehicles {
                let (buffered, overflowed) = counts.get(v.id.as_str()).copied().unwrap_or((0, 0));
                if v.buffered != buffered || v.overflowed != overflowed {
                    return Err(format!(
                        "{STATES_FILE} line {}: vehicle '{}' shows {} buffered and {} overflowed, but the events give \
                         {buffered} and {overflowed}",
                        tick + 1,
                        v.id,
                        v.buffered,
                        v.overflowed
                    ));
                }
            }
        }
        Ok(())
    }

    /// Rebuild the observation list from the event log and compare it, and each
    /// observation's position, energy and stop, with the recorded snapshots.
    fn check_observations(&self) -> Result<(), String> {
        let mut derived: Vec<(ObservationId, &str, u64, ObservationFate)> = Vec::new();
        let mut by_id: BTreeMap<&ObservationId, usize> = BTreeMap::new();
        for (i, e) in self.events.iter().enumerate() {
            let line = i + 1;
            let bad = |what: &str| Err(format!("{EVENTS_FILE} line {line}: {what}"));
            if !matches!(
                e.kind,
                EventKind::ObservationCaptured
                    | EventKind::ObservationQueued
                    | EventKind::ObservationOverflow
                    | EventKind::ObservationDelivered
            ) {
                continue;
            }
            let (Some(id), Some(capture_tick)) = (e.observation_id.as_ref(), e.capture_tick) else {
                return bad("an observation event needs an observation ID and a capture tick");
            };
            if e.kind == EventKind::ObservationCaptured {
                if capture_tick != e.tick || by_id.insert(id, derived.len()).is_some() {
                    return bad("an observation is captured twice, or its capture tick is not the event's tick");
                }
                derived.push((id.clone(), e.entity.as_str(), capture_tick, ObservationFate::OnBoard));
                continue;
            }
            let Some(&at) = by_id.get(id) else {
                return bad("an observation event for an observation that was never captured");
            };
            if derived[at].2 != capture_tick || derived[at].1 != e.entity {
                return bad("the event's vehicle or capture tick differs from the observation's capture event");
            }
            match e.kind {
                EventKind::ObservationOverflow => derived[at].3 = ObservationFate::Lost,
                EventKind::ObservationDelivered => {
                    if e.delivery_tick != Some(e.tick) {
                        return bad("a delivery's delivery tick must be the event's tick");
                    }
                    derived[at].3 = ObservationFate::Delivered { delivery_tick: e.tick };
                }
                _ => {}
            }
        }
        if derived.len() != self.observations.len() {
            return Err(format!(
                "{OBSERVATIONS_FILE} has {} observations but the event log captured {}",
                self.observations.len(),
                derived.len()
            ));
        }
        for (i, (o, (id, vehicle, capture_tick, fate))) in self.observations.iter().zip(&derived).enumerate() {
            let line = i + 1;
            if &o.id != id || o.vehicle.as_str() != *vehicle || o.capture_tick != *capture_tick || o.fate != *fate {
                return Err(format!(
                    "{OBSERVATIONS_FILE} line {line}: observation '{}' does not match the event log",
                    o.id
                ));
            }
            let at = usize::try_from(o.capture_tick).ok().and_then(|t| self.states.get(t));
            let state = at.and_then(|s| s.vehicle(&o.vehicle));
            let agrees = state.is_some_and(|v| v.pos == o.pos && v.energy_uj == o.energy_uj && v.at_stop == o.stop_id);
            if !agrees {
                return Err(format!(
                    "{OBSERVATIONS_FILE} line {line}: observation '{}' disagrees with the vehicle's recorded state at \
                     tick {}",
                    o.id, o.capture_tick
                ));
            }
        }
        Ok(())
    }

    /// Re-run the manifest on `world` and require the same events, observations,
    /// snapshots and summary. Only a success here is a reproduction.
    pub fn reproduce(&self, world: Arc<World>) -> Result<(), String> {
        let mut engine = Engine::new(world, self.manifest.clone()).map_err(|e| e.to_string())?;
        let final_tick = (self.states.len().max(1) - 1) as u64;
        while engine.tick() < final_tick {
            engine.advance().map_err(|e| e.to_string())?;
        }
        if self.summary.truncated {
            engine.stop_early();
        }
        if engine.events().events() != self.events.as_slice() {
            return Err("the re-run's event log differs from the recorded one".into());
        }
        if engine.observations() != self.observations.as_slice() {
            return Err("the re-run's observations differ from the recorded ones".into());
        }
        if engine.recording() != self.states.as_slice() {
            return Err("the re-run's snapshots differ from the recorded ones".into());
        }
        if engine.summary() != self.summary {
            return Err("the re-run's summary differs from the recorded one".into());
        }
        Ok(())
    }
}

fn availability(available: bool) -> &'static str {
    if available { "available" } else { "unavailable" }
}

/// One canonical JSON line per item, each ending in a newline.
fn jsonl<T: Serialize>(items: &[T]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        out.extend_from_slice(&to_canonical_bytes(item).expect("run records are integer-only"));
        out.push(b'\n');
    }
    out
}

/// Parse JSON lines; blank lines are skipped, a bad line is reported by number.
fn parse_lines<T: DeserializeOwned>(bytes: &[u8], name: &str) -> Result<Vec<T>, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{name} is not UTF-8 text: {e}"))?;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        out.push(serde_json::from_str(line).map_err(|e| format!("{name} line {}: {e}", i + 1))?);
    }
    Ok(out)
}
