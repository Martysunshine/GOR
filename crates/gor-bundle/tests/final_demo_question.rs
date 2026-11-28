//! The product's end-to-end proof: the final demonstration question, answered
//! from an exported-then-imported bundle alone.
//!
//! > Why did the rover miss an inspection? What did the drone record while it
//! > was disconnected? When did those observations reach the dashboard?
//!
//! Everything is built through public APIs on the real `ridge-road` pack. The
//! expected numbers are derived by hand below, never pasted from engine output.
//!
//! ## Hand derivation (tick semantics: `docs/TICK_SEMANTICS.md` sections 3, 4, 6 and 9)
//!
//! **Rover** (`valley-rover-v1`: 6 m/s, tick 1 s, so one step is 6 m):
//!
//! * The road is 80 one-kilometre segments, so `seg-041` covers chainage
//!   `[41.0 km, 42.0 km)`; its entry is at 41 000 m (to within a micrometre of
//!   vertex rounding, which cannot matter: see below). The stop `valley-yard`
//!   is at 41.5 km, inside it; `mast-hill` is at 36 km; `ridge-pumping` at 46.8 km.
//! * The rover starts at 36 km, where `mast-hill` is, and departs at tick 0.
//!   A stop at the start is reached in the first moving interval, so it arrives
//!   at tick 1 and dwells 3 ticks (`mast-hill` dwell 3): `inspection.completed`
//!   at tick 1 + 3 = 4, and the first displacement is the interval ending at
//!   tick 5. After that, step number `k` ends at tick `4 + k`.
//! * The closure entry is 5 000 m ahead. 5 000 / 6 = 833.33, so the entry lies
//!   inside step 834 (which covers 4 998 m to 5 004 m; 833 steps reach only
//!   4 998 m). The rover halts there and the first blocked tick is
//!   4 + 834 = **838**. A micrometre of rounding in the entry chainage cannot
//!   move it across a step boundary 2 m away.
//! * Baseline, for the record: `valley-yard` is 5 500 m from the start, step
//!   917 reaches it (917 x 6 = 5 502 m, and 916 x 6 = 5 496 m is short): tick
//!   4 + 917 = 921, dwell 6, completed at 927. The rover then needs another
//!   5 300 m = 884 steps to `ridge-pumping` (883 x 6 = 5 298 m is short), so it
//!   arrives at 927 + 884 = 1 811, dwells 8 and completes at 1 819, and
//!   reaches 47 km 200 m later (34 steps) at tick 1 853. The run lasts 1 900
//!   ticks, which covers it.
//!
//! **Drone** (`ridge-camera-v1` duplicated with `buffer_limit` 8; observation
//! period 5 ticks; behaviour `buffer_observations`) and the outage `[200, 250)`:
//!
//! * Due ticks are multiples of 5, so the observation captured at tick `t` is
//!   `drone-1.obs-<t/5>` (four digits). The outage covers ticks 200..=249, so
//!   the captures are at 200, 205, ..., 245: ten observations,
//!   `obs-0040` ... `obs-0049`.
//! * The buffer holds 8: ticks 200 ... 235 (`obs-0040` ... `obs-0047`) are
//!   **queued**; ticks 240 and 245 (`obs-0048`, `obs-0049`) **overflow** (the
//!   newest are lost).
//! * Service is restored at tick 250 (the interval is end-exclusive). The flush
//!   delivers the eight queued observations at tick 250, in capture order,
//!   before the tick-250 capture (`obs-0050`), which is delivered immediately
//!   and was not disconnected. Delayed = delivered with delivery > capture:
//!   exactly the eight flushed ones.
//! * The rover also captures during the outage (period 10, buffer 50): ticks
//!   200, 210, 220, 230, 240 are queued and delivered at 250.

mod common;

use common::*;
use gor_analysis::{Cause, Comparison, ObservationOutcome, demo_answers};
use gor_bundle::{
    BundleError, BundleKind, Reproduction, export_comparison, import_bundle, materialise_pack, rerun, rerun_each,
    write_bundle,
};
use gor_core::canon::sha256_hex;
use gor_core::event::EventKind;
use gor_core::ids::{EntityId, SegmentId, StopId, VehicleId};
use gor_core::terrain::ChunkIx;
use gor_exercise::ExercisePack;
use gor_profiles::ProfileRegistry;
use gor_sim::{ObservationFate, RunRecord};
use std::collections::BTreeSet;

fn stops_completed(record: &RunRecord, vehicle: &str) -> BTreeSet<String> {
    record
        .events
        .iter()
        .filter(|e| e.kind == EventKind::InspectionCompleted && e.entity == vehicle)
        .filter_map(|e| e.stop_id.as_ref().map(ToString::to_string))
        .collect()
}

#[test]
fn the_final_demo_question_is_answered_from_the_imported_bundle_alone() {
    // ---------------------------------------------------------------- 1. After storm
    let pack_before = hash_tree(&pack_root());
    let d = demo();
    let baseline_hash_before = d.base.state_hash();

    assert_eq!(d.revision.label, "After storm");
    assert_eq!(d.revision.commands.len(), 5);
    // Two chunks at the gate.
    assert_eq!(d.storm_chunks, vec![ChunkIx::new(28, 17), ChunkIx::new(29, 17)]);
    assert_eq!(d.storm_chunks[0].file_stem(), "c+0028_+0017");
    assert_eq!(d.storm_chunks[1].file_stem(), "c+0029_+0017");

    // Replay on a *fresh* baseline reproduces the same state hash.
    let fresh = baseline_world();
    let replayed = d.revision.replay(&fresh).expect("replays");
    assert_eq!(replayed.state_hash(), d.storm_world.state_hash());
    assert_ne!(replayed.state_hash(), baseline_hash_before, "the edits changed the world");
    assert_eq!(fresh.state_hash(), baseline_hash_before, "replay left the baseline alone");
    // And it has the edits.
    let tower = replayed.entities.get(&EntityId::new("vy-tower").unwrap()).unwrap();
    assert_eq!(tower.status, gor_core::entity::EntityStatus::Fallen);
    assert!(!replayed.entities.contains_key(&EntityId::new("vy-vacant-house").unwrap()));
    assert!(replayed.entities.contains_key(&EntityId::new("debris-1").unwrap()), "one deterministic debris ID");
    assert!(replayed.is_segment_closed(&SegmentId::new("seg-041").unwrap()));
    // The installed pack is untouched.
    assert!(ExercisePack::open(&pack_root()).unwrap().verify().is_ok());
    assert_eq!(hash_tree(&pack_root()), pack_before, "baseline pack bytes are unchanged");

    // ---------------------------------------------------------------- 3. Comparisons
    // Control: baseline against an independent second baseline run.
    let mut registry = ProfileRegistry::with_builtins();
    let baseline_again = run(&d.base, &mut registry);
    let control = Comparison::new(&d.baseline, &baseline_again);
    assert!(control.all_deltas_zero());
    assert!(control.is_matched() && control.events_identical);
    assert!(control.missed_stops.is_empty() && control.causes.is_empty());

    // Changed pair: the unfinished rover inspection traces to the closure.
    let pair = Comparison::new(&d.baseline, &d.variant);
    assert!(pair.is_matched(), "everything but the scenario edit is locked");
    assert!(!pair.all_deltas_zero());
    let missed: Vec<(&str, &str)> = pair.missed_stops.iter().map(|m| (m.vehicle_id.as_str(), m.stop_id.as_str())).collect();
    assert_eq!(missed, [("rover-1", "ridge-pumping"), ("rover-1", "valley-yard")]);
    for m in &pair.missed_stops {
        assert!(matches!(&m.cause, Cause::Closure { segment_id, first_blocked_tick: 838, .. } if segment_id.as_str() == "seg-041"));
    }
    // No cause is claimed without a matching event: strip the blocked event.
    let mut stripped = d.variant.clone();
    stripped.events.retain(|e| e.kind != EventKind::VehicleBlocked);
    let no_event = Comparison::new(&d.baseline, &stripped);
    assert!(no_event.missed_stops.iter().all(|m| m.cause == Cause::NoRecordedCause), "{:?}", no_event.causes);

    // ---------------------------------------------------------------- 4. Export, write, read back, import
    let started = std::time::Instant::now();
    let bytes = export_comparison(&gor_bundle::ComparisonBundleInputs {
        pack_root: &pack_root(),
        world: &d.base,
        baseline: gor_bundle::RunInput { record: &d.baseline, revision: None },
        variant: gor_bundle::RunInput { record: &d.variant, revision: Some(&d.revision) },
        git_describe: None,
    })
    .expect("export");
    let export_time = started.elapsed();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ridge-storm.gorbundle");
    write_bundle(&file, &bytes).unwrap();
    let read_back = std::fs::read(&file).unwrap();
    assert_eq!(read_back, bytes);
    eprintln!("end-to-end bundle: {} bytes ({} KiB), export {:?}", bytes.len(), bytes.len() / 1024, export_time);

    // From here on only `imported` is used: no in-memory state from before.
    let imported = import_bundle(&read_back).expect("import");
    assert_eq!(imported.manifest.bundle_kind, BundleKind::Comparison);
    assert_eq!(imported.manifest.exercise.id, "ridge-road");
    let baseline = &imported.runs["baseline"];
    let variant = &imported.runs["variant"];
    let comparison = imported.comparison.as_ref().expect("a comparison bundle has its comparison");
    let answers = demo_answers(comparison);

    // (a) The rover missed valley-yard and ridge-pumping because of seg-041; first blocked tick 838.
    let blocked: Vec<_> = variant.events.iter().filter(|e| e.kind == EventKind::VehicleBlocked).collect();
    assert_eq!(blocked.len(), 1);
    assert_eq!((blocked[0].tick, blocked[0].entity.as_str()), (838, "rover-1"));
    assert_eq!(blocked[0].segment_id.as_ref().map(|s| s.as_str()), Some("seg-041"));
    assert!(baseline.events.iter().all(|e| e.kind != EventKind::VehicleBlocked), "the baseline never blocks");
    let base_done = stops_completed(baseline, "rover-1");
    let var_done = stops_completed(variant, "rover-1");
    assert_eq!(base_done, ["mast-hill", "ridge-pumping", "valley-yard"].map(String::from).into());
    assert_eq!(var_done, ["mast-hill"].map(String::from).into());
    let missed: Vec<String> = base_done.difference(&var_done).cloned().collect();
    assert_eq!(missed, ["ridge-pumping", "valley-yard"]);
    assert_eq!(answers.missed_inspections.len(), 2);
    for m in &answers.missed_inspections {
        assert_eq!(m.vehicle_id.as_str(), "rover-1");
        assert!(
            matches!(&m.cause, Cause::Closure { segment_id, first_blocked_tick: 838, event_seq }
                if segment_id.as_str() == "seg-041" && *event_seq == blocked[0].seq),
            "{:?}",
            m.cause
        );
        assert!(m.cause_absent_in_baseline);
    }
    // The rover was blocked at tick 838 and stayed blocked (state at the end).
    let last = variant.states.last().unwrap().vehicle(&VehicleId::new("rover-1").unwrap()).unwrap();
    assert_eq!(last.mode, gor_core::snapshot::VehicleMode::Blocked);
    assert_eq!(last.blocked_segment.as_ref().map(|s| s.as_str()), Some("seg-041"));

    // (b) What the drone recorded while disconnected: ten observations, 8 queued, 2 lost.
    let drone = VehicleId::new("drone-1").unwrap();
    let during: Vec<_> = variant
        .observations
        .iter()
        .filter(|o| o.vehicle == drone && (OUTAGE_START..OUTAGE_END).contains(&o.capture_tick))
        .collect();
    let capture_ticks: Vec<u64> = during.iter().map(|o| o.capture_tick).collect();
    assert_eq!(capture_ticks, (200..250).step_by(5).collect::<Vec<u64>>(), "every 5th tick of [200, 250)");
    assert_eq!(during.len(), 10);
    let ids: Vec<&str> = during.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids.first(), Some(&"drone-1.obs-0040"));
    assert_eq!(ids.last(), Some(&"drone-1.obs-0049"));
    let kind_of = |id: &str, kind: EventKind| variant.events.iter().any(|e| e.kind == kind && e.observation_id.as_ref().is_some_and(|o| o.as_str() == id));
    let queued: Vec<&str> = ids.iter().copied().filter(|id| kind_of(id, EventKind::ObservationQueued)).collect();
    let overflowed: Vec<&str> = ids.iter().copied().filter(|id| kind_of(id, EventKind::ObservationOverflow)).collect();
    assert_eq!(queued.len(), 8, "buffer limit 8");
    assert_eq!(queued, (40..48).map(|n| format!("drone-1.obs-{n:04}")).collect::<Vec<_>>());
    assert_eq!(overflowed, ["drone-1.obs-0048", "drone-1.obs-0049"], "the newest are lost");
    for o in &during[8..] {
        assert_eq!(o.fate, ObservationFate::Lost);
    }
    // The comparison (loaded from the bundle) says the same, with positions.
    let drone_rows: Vec<_> = answers.recorded_while_disconnected.iter().filter(|d| d.vehicle_id == drone).collect();
    assert_eq!(drone_rows.len(), 10);
    assert_eq!(drone_rows.iter().filter(|d| d.queued_seq.is_some()).count(), 8);
    assert_eq!(drone_rows.iter().filter(|d| matches!(d.outcome, ObservationOutcome::Overflow { .. })).count(), 2);
    for (row, o) in drone_rows.iter().zip(&during) {
        assert_eq!((row.capture_tick, &row.observation_id), (o.capture_tick, &o.id));
        assert_eq!(row.pos, o.pos);
        // The recorded position is the drone's recorded state at the capture tick.
        assert_eq!(row.pos, variant.states[o.capture_tick as usize].vehicle(&drone).unwrap().pos);
    }

    // (c) Delivery: restoration at tick 250; each queued observation delivered then, in capture order.
    let restored: Vec<_> = variant.events.iter().filter(|e| e.kind == EventKind::ServiceRestored).collect();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].tick, 250);
    let deliveries: Vec<_> = variant
        .events
        .iter()
        .filter(|e| e.kind == EventKind::ObservationDelivered && e.entity == "drone-1" && e.capture_tick.is_some_and(|c| c < 250))
        .filter(|e| e.capture_tick.unwrap() >= OUTAGE_START)
        .collect();
    assert_eq!(deliveries.len(), 8);
    let delivered_ids: Vec<&str> = deliveries.iter().map(|e| e.observation_id.as_ref().unwrap().as_str()).collect();
    assert_eq!(delivered_ids, queued, "delivered in capture order");
    for e in &deliveries {
        assert_eq!(e.tick, 250);
        assert_eq!(e.delivery_tick, Some(250), "delivery tick = restoration tick");
        assert!(e.seq > restored[0].seq);
    }
    // Delayed = delivered with delivery > capture; the tick-250 capture is immediate.
    let delayed: Vec<&str> =
        variant.observations.iter().filter(|o| o.vehicle == drone && o.is_delayed()).map(|o| o.id.as_str()).collect();
    assert_eq!(delayed, queued);
    let at_restoration = variant.observations.iter().find(|o| o.id.as_str() == "drone-1.obs-0050").unwrap();
    assert_eq!((at_restoration.capture_tick, at_restoration.delivery_tick()), (250, Some(250)));
    assert!(!at_restoration.is_delayed());
    // The comparison's third answer agrees.
    let arrivals: Vec<_> = answers.reached_dashboard.iter().filter(|a| a.vehicle_id == drone).collect();
    assert_eq!(arrivals.iter().filter(|a| a.delivery_tick == Some(250)).count(), 8);
    assert_eq!(arrivals.iter().filter(|a| a.delivery_tick.is_none()).count(), 2);
    assert!(arrivals.iter().all(|a| a.restoration_tick == Some(250)));
    // The rover's disconnected observations also arrive at 250: ticks 200..=240 step 10.
    let rover_rows: Vec<u64> = answers
        .recorded_while_disconnected
        .iter()
        .filter(|d| d.vehicle_id.as_str() == "rover-1")
        .map(|d| d.capture_tick)
        .collect();
    assert_eq!(rover_rows, [200, 210, 220, 230, 240]);
    // The text answers carry the numbers.
    let text = answers.text_lines().join("\n");
    assert!(text.contains("seg-041") && text.contains("tick 838"), "{text}");
    assert!(text.contains("drone-1.obs-0040") && text.contains("tick 250"));
    // And so does the report inside the bundle.
    for needle in ["seg-041", "838", "drone-1.obs-0040", "drone-1.obs-0049", "reached the dashboard at tick 250"] {
        assert!(imported.report_html.contains(needle), "report.html lacks {needle}");
    }

    // ---------------------------------------------------------------- 5. Rerun, then damage a copy
    let original_digest = sha256_hex(&bytes);
    let scratch = dir.path().join("scratch");
    let each = rerun_each(&imported, &scratch).expect("rerun");
    assert_eq!(each.len(), 2);
    for (role, outcome) in &each {
        assert!(
            matches!(outcome, Reproduction::Reproduced { event_digest } if *event_digest == imported.runs[role].summary.event_digest),
            "{role}: {outcome:?}"
        );
    }
    assert!(matches!(rerun(&imported, &scratch).unwrap(), Reproduction::Reproduced { .. }));
    // The rebuilt pack equals the installed one, byte for byte.
    let rebuilt = materialise_pack(&imported, &scratch).unwrap();
    assert_eq!(hash_tree(&rebuilt), pack_before);

    // Corrupt a copy of a terrain object (chunk c+0028_+0017, one of the two patched chunks).
    let sha = imported
        .pack_files
        .iter()
        .find(|f| f.path == "terrain/c+0028_+0017.i16le")
        .map(|f| f.sha256.clone())
        .expect("the chunk is in the bundle");
    let object = format!("objects/{sha}");
    let damaged = tamper(&bytes, |files| {
        let data = files.get_mut(&object).unwrap();
        data[100] ^= 0x01;
    });
    let err = import_bundle(&damaged).expect_err("a damaged terrain object must be refused");
    assert!(matches!(&err, BundleError::ChecksumMismatch { path, .. } if *path == object), "{err}");
    assert_eq!(err.asset(), Some(object.as_str()));
    // Damage inside the compressed bytes is refused too, naming the same file.
    let damaged_raw = flip_stored_byte(&bytes, &object);
    let err = import_bundle(&damaged_raw).expect_err("a damaged archive entry must be refused");
    assert_eq!(err.asset(), Some(object.as_str()), "{err}");
    // The original is untouched, still imports and still replays.
    assert_eq!(sha256_hex(&bytes), original_digest);
    assert_eq!(bytes, read_back);
    let again = import_bundle(&bytes).expect("the original still imports");
    assert!(matches!(rerun(&again, &dir.path().join("scratch-2")).unwrap(), Reproduction::Reproduced { .. }));

    // ---------------------------------------------------------------- 6. Determinism
    let second = export_comparison(&gor_bundle::ComparisonBundleInputs {
        pack_root: &pack_root(),
        world: &d.base,
        baseline: gor_bundle::RunInput { record: &d.baseline, revision: None },
        variant: gor_bundle::RunInput { record: &d.variant, revision: Some(&d.revision) },
        git_describe: None,
    })
    .unwrap();
    assert_eq!(sha256_hex(&second), original_digest, "the same inputs give a byte-identical bundle");
    // And a bundle rebuilt from independently re-run records matches too.
    let mut registry = ProfileRegistry::with_builtins();
    let base_rerun = run(&d.base, &mut registry);
    let var_rerun = run(&d.storm_world, &mut registry);
    let third = gor_bundle::BundleBuilder::new(&pack_root(), &d.base)
        .baseline(&base_rerun, None)
        .variant(&var_rerun, Some(&d.revision))
        .build_comparison()
        .unwrap();
    assert_eq!(sha256_hex(&third), original_digest);
    // The installed pack is still untouched after everything.
    assert_eq!(hash_tree(&pack_root()), pack_before);
    let _ = StopId::new("valley-yard").unwrap();
}

