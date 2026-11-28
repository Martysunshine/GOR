//! Run records: writing, reading back, and refusing a record that has been
//! changed. Also the summary's explicit zero-denominator handling.

mod common;

use common::*;
use gor_core::canon::sha256_hex;
use gor_core::event::digest_events;
use gor_profiles::ProfileRegistry;
use gor_sim::{
    Engine, EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, RunRecord, RunSummary, STATES_FILE, SUMMARY_FILE, Task,
};
use std::collections::BTreeMap;

fn finished_record() -> (Engine, RunRecord, BTreeMap<String, Vec<u8>>) {
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w, m).unwrap();
    e.run_to_end();
    let record = RunRecord::from_engine(&e);
    let files = record.to_files();
    (e, record, files)
}

fn text(files: &BTreeMap<String, Vec<u8>>, name: &str) -> String {
    String::from_utf8(files[name].clone()).unwrap()
}

fn with_text(files: &BTreeMap<String, Vec<u8>>, name: &str, new: String) -> BTreeMap<String, Vec<u8>> {
    let mut f = files.clone();
    f.insert(name.to_string(), new.into_bytes());
    f
}

/// Replace the first line of `name` containing `needle` by `edit(line)`.
fn edit_line(files: &BTreeMap<String, Vec<u8>>, name: &str, needle: &str, edit: impl Fn(&str) -> String) -> BTreeMap<String, Vec<u8>> {
    let mut done = false;
    let lines: Vec<String> = text(files, name)
        .lines()
        .map(|l| {
            if !done && l.contains(needle) {
                done = true;
                edit(l)
            } else {
                l.to_string()
            }
        })
        .collect();
    assert!(done, "no line of {name} contains {needle}");
    with_text(files, name, lines.join("\n") + "\n")
}

#[track_caller]
fn rejected(files: &BTreeMap<String, Vec<u8>>, contains: &str) {
    let err = RunRecord::from_files(files).expect_err("the record should be refused");
    assert!(err.contains(contains), "expected '{contains}' in: {err}");
}

#[test]
fn a_record_writes_five_files_and_reads_back_identically() {
    let (e, record, files) = finished_record();
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, [EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, STATES_FILE, SUMMARY_FILE]);
    assert_eq!(
        [EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, STATES_FILE, SUMMARY_FILE],
        ["events.jsonl", "manifest.json", "observations.jsonl", "states.jsonl", "summary.json"]
    );

    let back = RunRecord::from_files(&files).unwrap();
    assert_eq!(back, record);

    // events.jsonl is the engine's own canonical log; its hash is the digest.
    assert_eq!(files[EVENTS_FILE], e.events().to_jsonl());
    assert_eq!(sha256_hex(&files[EVENTS_FILE]), e.events().digest());
    assert_eq!(record.summary.event_digest, e.events().digest());
    assert_eq!(digest_events(&back.events), e.events().digest());
    // One snapshot per tick 0..=final, one observation per line.
    assert_eq!(text(&files, STATES_FILE).lines().count(), 401);
    assert_eq!(text(&files, OBSERVATIONS_FILE).lines().count(), e.observations().len());
    // The manifest file is the pretty manifest and reads back with the same hash.
    assert_eq!(text(&files, MANIFEST_FILE), e.manifest().to_json_pretty());
    assert_eq!(back.summary.manifest_hash, e.manifest().manifest_hash());
    // The summary is canonical (sorted keys, no whitespace) and ends in a newline.
    let summary = text(&files, SUMMARY_FILE);
    assert!(summary.ends_with("}\n") && !summary[..summary.len() - 1].contains('\n'));
    assert!(summary.starts_with(r#"{"comparable":true,"duration_ticks":400,"#), "{summary}");
    // Writing a record that was read gives the same bytes.
    assert_eq!(back.to_files(), files);
}

#[test]
fn a_record_can_be_reproduced_by_a_rerun_and_a_changed_world_cannot() {
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w.clone(), m).unwrap();
    e.run_to_end();
    let record = RunRecord::from_engine(&e);
    record.reproduce(w).unwrap();
    // Another world: the manifest no longer fits it.
    let err = record.reproduce(world(&[])).unwrap_err();
    assert!(err.contains("not the world"), "{err}");
}

#[test]
fn unfinished_and_truncated_runs_are_valid_records_with_the_right_flags() {
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w.clone(), m).unwrap();
    // Tick 0 only.
    let r0 = RunRecord::from_engine(&e);
    assert_eq!(RunRecord::from_files(&r0.to_files()).unwrap(), r0);
    assert!(!r0.summary.finished && !r0.summary.comparable);
    for _ in 0..37 {
        e.advance().unwrap();
    }
    let mid = RunRecord::from_engine(&e);
    assert_eq!(RunRecord::from_files(&mid.to_files()).unwrap(), mid);
    assert_eq!((mid.summary.final_tick, mid.summary.finished, mid.summary.truncated), (37, false, false));
    mid.reproduce(w.clone()).unwrap();
    // Stopped early: truncated, not comparable, still a consistent record.
    e.stop_early();
    let cut = RunRecord::from_engine(&e);
    let back = RunRecord::from_files(&cut.to_files()).unwrap();
    assert_eq!(back, cut);
    assert_eq!((back.summary.final_tick, back.summary.finished, back.summary.truncated, back.summary.comparable), (37, true, true, false));
    assert_eq!(back.events.last().unwrap().reason.key(), "truncated");
    cut.reproduce(w).unwrap();
}

#[test]
fn blank_lines_are_tolerated() {
    let (_, record, files) = finished_record();
    let padded = with_text(&files, EVENTS_FILE, format!("\n{}\n\n", text(&files, EVENTS_FILE)));
    assert_eq!(RunRecord::from_files(&padded).unwrap(), record);
}

// ---------------------------------------------------------------------------
// Tamper detection
// ---------------------------------------------------------------------------

#[test]
fn editing_one_event_line_is_detected_by_the_digest() {
    let (_, _, files) = finished_record();
    let edited = edit_line(&files, EVENTS_FILE, "\"kind\":\"vehicle.arrived\"", |l| l.replace("waypoint_reached", "none"));
    rejected(&edited, "event digest");
    // Any other single-field edit as well: a delivery tick.
    let edited = edit_line(&files, EVENTS_FILE, "\"reason\":\"immediate\"", |l| l.replace("\"delivery_tick\":0", "\"delivery_tick\":1"));
    rejected(&edited, "event digest");
}

#[test]
fn deleting_duplicating_or_reordering_events_is_detected() {
    let (_, _, files) = finished_record();
    let lines: Vec<String> = text(&files, EVENTS_FILE).lines().map(str::to_string).collect();

    let mut removed = lines.clone();
    removed.remove(10);
    rejected(&with_text(&files, EVENTS_FILE, removed.join("\n") + "\n"), "sequence number");

    let mut duplicated = lines.clone();
    duplicated.insert(11, lines[10].clone());
    rejected(&with_text(&files, EVENTS_FILE, duplicated.join("\n") + "\n"), "sequence number");

    let mut swapped = lines.clone();
    swapped.swap(5, 6);
    rejected(&with_text(&files, EVENTS_FILE, swapped.join("\n") + "\n"), "sequence number");

    // Truncating the log leaves the digest wrong.
    let mut cut = lines.clone();
    cut.truncate(lines.len() - 3);
    rejected(&with_text(&files, EVENTS_FILE, cut.join("\n") + "\n"), "event digest");
}

#[test]
fn ticks_going_backwards_are_named_with_their_line() {
    let (_, _, files) = finished_record();
    // Keep the sequence numbers right but push one event's tick above its successor's.
    let mut events = gor_core::event::parse_jsonl(&files[EVENTS_FILE]).unwrap();
    let j = (30..events.len() - 1).find(|&j| events[j - 1].tick < events[j].tick && events[j].tick < 399).unwrap();
    events[j - 1].tick = events[j].tick + 1;
    let mut forged = files.clone();
    forged.insert(
        EVENTS_FILE.into(),
        events
            .iter()
            .flat_map(|e| {
                let mut line = e.canonical_line().unwrap();
                line.push(b'\n');
                line
            })
            .collect(),
    );
    let err = RunRecord::from_files(&forged).unwrap_err();
    assert!(err.contains(&format!("events.jsonl line {}", j + 1)) && err.contains("must not decrease"), "{err}");
}

#[test]
fn editing_a_snapshot_or_dropping_one_is_detected() {
    let (_, _, files) = finished_record();
    // The service flag of a snapshot inside an outage.
    let edited = edit_line(&files, STATES_FILE, "\"tick\":30,", |l| l.replace("\"service_available\":false", "\"service_available\":true"));
    rejected(&edited, "says the service is available");
    // A vehicle's buffered count (nothing is buffered at tick 10).
    let edited = edit_line(&files, STATES_FILE, "\"tick\":10,", |l| l.replace("\"buffered\":0", "\"buffered\":7"));
    rejected(&edited, "7 buffered");
    // A snapshot removed: the ticks are no longer one per tick.
    let mut lines: Vec<String> = text(&files, STATES_FILE).lines().map(str::to_string).collect();
    lines.remove(100);
    rejected(&with_text(&files, STATES_FILE, lines.join("\n") + "\n"), "one snapshot per tick");
    // A snapshot of another run's world.
    let edited = edit_line(&files, STATES_FILE, "\"tick\":5,", |l| l.replace("\"world_hash\":\"", "\"world_hash\":\"0"));
    rejected(&edited, "world hash");
    // Only the first half of the run: the events run beyond the last snapshot.
    let half: Vec<String> = text(&files, STATES_FILE).lines().take(100).map(str::to_string).collect();
    rejected(&with_text(&files, STATES_FILE, half.join("\n") + "\n"), "after the last recorded snapshot");
}

#[test]
fn editing_an_observation_is_detected() {
    let (_, _, files) = finished_record();
    let edited = edit_line(&files, OBSERVATIONS_FILE, "\"state\":\"delivered\"", |l| {
        l.replace("\"state\":\"delivered\"", "\"state\":\"lost\"").replace("\"delivery_tick\":0,", "")
    });
    rejected(&edited, "does not match the event log");
    // Position and energy are cross-checked against the snapshot of the capture tick.
    let edited = edit_line(&files, OBSERVATIONS_FILE, "\"capture_tick\":5,", |l| l.replace("\"energy_uj\":", "\"energy_uj\":1"));
    rejected(&edited, "disagrees with the vehicle's recorded state");
    let mut lines: Vec<String> = text(&files, OBSERVATIONS_FILE).lines().map(str::to_string).collect();
    lines.pop();
    rejected(&with_text(&files, OBSERVATIONS_FILE, lines.join("\n") + "\n"), "observations");
}

#[test]
fn editing_the_summary_or_the_manifest_is_detected() {
    let (_, _, files) = finished_record();
    let edited = with_text(&files, SUMMARY_FILE, text(&files, SUMMARY_FILE).replace("\"outage_ticks\":", "\"outage_ticks\":1"));
    rejected(&edited, "summary.json");
    let edited = edit_line(&files, MANIFEST_FILE, "\"seed\"", |l| l.replace("42", "43"));
    rejected(&edited, "summary.json does not match");
    let edited = edit_line(&files, MANIFEST_FILE, "\"title\"", |l| l.replace("Test plan", "Another title"));
    rejected(&edited, "summary.json does not match");
    // A manifest that is not even readable, or whose own consistency fails.
    rejected(&with_text(&files, MANIFEST_FILE, "{".into()), "manifest.json is not readable");
}

#[test]
fn missing_or_garbled_files_are_named() {
    let (_, _, files) = finished_record();
    for name in [EVENTS_FILE, MANIFEST_FILE, OBSERVATIONS_FILE, STATES_FILE, SUMMARY_FILE] {
        let mut f = files.clone();
        f.remove(name);
        rejected(&f, &format!("{name} is missing"));
    }
    let mut garbled = text(&files, EVENTS_FILE);
    garbled.push_str("{not json}\n");
    let n = garbled.lines().count();
    rejected(&with_text(&files, EVENTS_FILE, garbled), &format!("line {n}"));
    let mut f = files.clone();
    f.insert(STATES_FILE.into(), vec![0xff, 0xfe, 0x00]);
    rejected(&f, "not UTF-8");
    let mut f = files.clone();
    f.insert(SUMMARY_FILE.into(), b"[]".to_vec());
    rejected(&f, "summary.json is not readable");
}

#[test]
fn a_forged_but_self_consistent_record_passes_validation_and_fails_the_rerun() {
    // Change one event's reason and recompute the summary: every structural check
    // passes, because nothing in the files contradicts it. Only re-running the
    // manifest tells (this is why "reproduced" is reserved for a rerun).
    let (w, m) = busy_manifest();
    let mut e = Engine::new(w.clone(), m).unwrap();
    e.run_to_end();
    let mut record = RunRecord::from_engine(&e);
    let i = record.events.iter().position(|ev| ev.kind.key() == "vehicle.arrived").unwrap();
    record.events[i].reason = gor_core::event::Reason::None;
    record.summary = RunSummary::compute(&record.manifest, &record.events, &record.observations, &record.states);
    record.validate().unwrap();
    assert_eq!(RunRecord::from_files(&record.to_files()).unwrap(), record);
    let err = record.reproduce(w).unwrap_err();
    assert!(err.contains("event log differs"), "{err}");
}

// ---------------------------------------------------------------------------
// Summary
// ---------------------------------------------------------------------------

#[test]
fn a_vehicle_with_no_assigned_inspections_says_so_instead_of_dividing() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(0), air_task("line", 1), 10, vec![]);
    let v = &e.summary().vehicles[0];
    assert!(v.no_assigned_inspections);
    assert!(v.assigned_stops.is_empty() && v.completed_stops.is_empty());
    // The stationary equipment of F1/F2 has none either.
    let mut registry = ProfileRegistry::new();
    let eq = assign(&mut registry, &equipment(5, 2), "eq-1", None, Task::Stationary);
    let mut e = engine(&w, &registry, &plan(&w, 5, vec![eq], vec![]));
    e.run_to_end();
    assert!(e.summary().vehicles[0].no_assigned_inspections);
    // A road vehicle with stops does not.
    let r = run_one(&w, &rover(), Some(0), road_task(0, 300, &["stop-1"]), 70, vec![]);
    let v = &r.summary().vehicles[0];
    assert!(!v.no_assigned_inspections);
    assert_eq!((v.assigned_stops.len(), v.completed_stops.len()), (1, 1));
}

#[test]
fn a_run_shorter_than_the_period_has_only_the_tick_zero_observation() {
    // Period 5, three ticks: the only capture is the first one, at tick 0.
    let w = world(&[]);
    let e = run_one(&w, &equipment(5, 2), None, Task::Stationary, 3, vec![]);
    let v = &e.summary().vehicles[0];
    assert_eq!((v.captured, v.delivered, v.delayed, v.overflow, v.undelivered), (1, 1, 0, 0, 0));
    assert_eq!(e.summary().outage_ticks, 0);
}

#[test]
fn summary_round_trips_through_json_and_is_integer_only() {
    let (e, _, files) = finished_record();
    let s = e.summary();
    let back: RunSummary = serde_json::from_slice(&files[SUMMARY_FILE]).unwrap();
    assert_eq!(back, s);
    assert_eq!(s.to_canonical_bytes(), files[SUMMARY_FILE]);
    // Nothing in a summary is a float (canonical JSON would refuse it).
    gor_core::canon::to_canonical_bytes(&s).unwrap();
    assert_eq!(s.event_count as usize, e.events().len());
    let ids: Vec<&str> = s.vehicles.iter().map(|v| v.vehicle_id.as_str()).collect();
    assert_eq!(ids, ["cam-loop", "cam-pause", "eq-1", "rover-1"]);
    // Energy used is start minus end, exactly.
    for v in &s.vehicles {
        assert_eq!(v.energy_used_uj, v.energy_start_uj - v.energy_end_uj);
    }
    // Outage union of [20,45) [40,60) [200,230) = 40 + 30.
    assert_eq!(s.outage_ticks, 70);
    // The rover's stop-3 lies inside the closed seg-c: assigned, not completed.
    let rover = s.vehicle(&vid("rover-1")).unwrap();
    assert!(rover.assigned_stops.contains(&sid("stop-3")));
    assert!(!rover.completed_stops.contains(&sid("stop-3")));
    assert_eq!(rover.first_blocked.as_ref().map(|b| b.segment_id.as_str()), Some("seg-c"));
}
