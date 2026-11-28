//! `replay` (what the run recorded, tampering refused) and `compare`
//! (Baseline against After storm, the control pair, causes only from events).

mod common;

use common::*;
use gor_cli::runs::{execute, read_run_dir, write_run_dir};
use gor_cli::{AssetRoot, demo};
use gor_sim::RunManifest;
use serde_json::Value;
use std::path::Path;

type Edit = Box<dyn Fn(&str) -> String>;

fn copy_run(from: &Path) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = temp_home();
    let to = dir.path().join("run");
    copy_dir(from, &to);
    (dir, to)
}

fn id(dir: &Path) -> String {
    dir.file_name().unwrap().to_string_lossy().into_owned()
}

// ---------------------------------------------------------------------------
// replay
// ---------------------------------------------------------------------------

#[test]
fn replay_without_options_validates_and_summarises() {
    let f = fixture();
    let out = gor(&f.home, &["replay", BASELINE_RUN_ID]).ok();
    assert!(out.out.contains(&format!("event digest {}", f.baseline.summary.event_digest)), "{}", out.out);
    assert!(out.out.contains("validated"), "{}", out.out);
    // A folder path works as well as an ID.
    let by_path = gor(&f.home, &["replay", f.baseline_dir.to_str().unwrap()]).ok();
    assert!(by_path.out.contains(&f.baseline.summary.event_digest), "{}", by_path.out);
}

#[test]
fn replay_tick_shows_the_recorded_state_in_millimetres_and_the_events_at_that_tick() {
    let f = fixture();
    // After storm, tick 838: the rover stops at the entry of seg-041.
    let out = gor(&f.home, &["replay", AFTER_RUN_ID, "--tick", "838"]).ok();
    let text = &out.out;
    assert!(text.contains("recorded state at tick 838 of 2400  service available"), "{text}");
    let rover = text.lines().find(|l| l.starts_with("vehicle rover-1")).unwrap();
    assert!(rover.contains("mode blocked") && rover.contains("blocked at segment seg-041"), "{rover}");
    let state = &f.after.states[838];
    let v = state.vehicle(&"rover-1".parse().unwrap()).unwrap();
    assert!(rover.contains(&format!("x_mm {} y_mm {} z_mm {}", v.pos.x_mm, v.pos.y_mm, v.pos.z_mm)), "{rover}");
    assert!(rover.contains(&format!("energy {} uJ", v.energy_uj)), "{rover}");
    assert!(rover.contains("buffered 0  overflowed 0"), "{rover}");
    assert!(text.contains("events at tick 838: 1"), "{text}");
    assert!(text.contains("vehicle.blocked rover-1 segment_closed segment=seg-041"), "{text}");

    // One tick earlier it was still moving, with nothing blocked.
    let before = gor(&f.home, &["replay", AFTER_RUN_ID, "--tick", "837"]).ok();
    let rover = before.out.lines().find(|l| l.starts_with("vehicle rover-1")).unwrap();
    assert!(rover.contains("mode moving") && !rover.contains("blocked at"), "{rover}");

    // The drone during the outage: buffer filling and, later, overflow counted.
    let during = gor(&f.home, &["replay", BASELINE_RUN_ID, "--tick", "300"]).ok();
    assert!(during.out.contains("service UNAVAILABLE"), "{}", during.out);
    let drone = during.out.lines().find(|l| l.starts_with("vehicle drone-1")).unwrap();
    assert!(drone.contains("buffered 20  overflowed 1"), "{drone}");

    // Tick 0 and the last tick both work; one past the end is an error that says the range.
    gor(&f.home, &["replay", BASELINE_RUN_ID, "--tick", "0"]).ok();
    gor(&f.home, &["replay", BASELINE_RUN_ID, "--tick", "2400"]).ok();
    let past = gor(&f.home, &["replay", BASELINE_RUN_ID, "--tick", "2401"]).code(1);
    assert!(past.err.contains("tick 2401") && past.err.contains("0 to 2400"), "{}", past.err);
}

#[test]
fn replay_lists_events_and_observations() {
    let f = fixture();
    let events = gor(&f.home, &["replay", AFTER_RUN_ID, "--events"]).ok();
    assert!(events.out.starts_with("events: 1503\n"), "{}", events.out);
    let lines: Vec<&str> = events.out.lines().skip(1).collect();
    assert_eq!(lines.len(), 1503);
    // In sequence order, as recorded.
    let seqs: Vec<u64> =
        lines.iter().map(|l| l.trim().strip_prefix('#').unwrap().split_whitespace().next().unwrap().parse().unwrap()).collect();
    assert_eq!(seqs, (0..1503).collect::<Vec<u64>>());

    let obs = gor(&f.home, &["replay", BASELINE_RUN_ID, "--observations"]).ok();
    assert!(obs.out.starts_with("observations: 722\n"), "{}", obs.out);
    assert!(obs.out.contains("delivered at tick 420 (delayed 220 ticks)"), "{}", obs.out);
    assert!(obs.out.contains("lost: on-board buffer full"), "{}", obs.out);

    // At the restoration tick the flushed observations are listed with the events.
    let at = gor(&f.home, &["replay", BASELINE_RUN_ID, "--tick", "420", "--events", "--observations"]).ok();
    assert!(at.out.contains("service.restored service:telemetry scheduled source=outage-1"), "{}", at.out);
    assert!(at.out.contains("observation.delivered drone-1 flushed"), "{}", at.out);
    // 20 drone and 22 rover observations flushed at 420, plus the two captured at 420 itself
    // (drone: 420 is a multiple of 5; rover: a multiple of 10) and delivered immediately.
    assert!(at.out.contains("observations captured or delivered at tick 420: 44"), "{}", at.out);
}

#[test]
fn replay_names_an_unknown_run_and_lists_the_stored_ones() {
    let f = fixture();
    let out = gor(&f.home, &["replay", "no-such-run"]).code(1);
    assert!(out.err.contains("'no-such-run'") && out.err.contains("Remedy"), "{}", out.err);
    assert!(out.err.contains("stage3-after-storm, stage3-baseline"), "stored runs are listed, sorted: {}", out.err);
    let bad = gor(&f.home, &["replay", "Not A Run"]).code(1);
    assert!(bad.err.contains("'Not A Run'") && bad.err.contains("valid run id"), "{}", bad.err);
}

#[test]
fn replay_refuses_a_tampered_record_naming_the_file() {
    let f = fixture();
    let cases: [(&str, Edit); 4] = [
        ("events.jsonl", Box::new(|t: &str| t.replacen("\"seq\":10,", "\"seq\":11,", 1))),
        (
            "observations.jsonl",
            Box::new(|t: &str| t.replacen("\"capture_tick\":200", "\"capture_tick\":199", 1)),
        ),
        (
            "states.jsonl",
            Box::new(|t: &str| t.replacen("\"service_available\":false", "\"service_available\":true", 1)),
        ),
        ("summary.json", Box::new(|t: &str| t.replacen("\"captured\":241", "\"captured\":240", 1))),
    ];
    for (file, edit) in cases {
        let (_keep, run) = copy_run(&f.baseline_dir);
        let path = run.join(file);
        let original = std::fs::read_to_string(&path).unwrap();
        let edited = edit(&original);
        assert_ne!(edited, original, "the test edit must change {file}");
        std::fs::write(&path, &edited).unwrap();

        let out = gor(&f.home, &["replay", run.to_str().unwrap(), "--tick", "10"]).code(1);
        assert!(out.err.contains(file), "the error names {file}:\n{}", out.err);
        assert!(out.err.contains("changed or damaged") && out.err.contains("Remedy"), "{}", out.err);
        assert!(out.out.is_empty(), "a damaged record shows nothing: {}", out.out);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited, "the files were not touched");
        // The same refusal reaches every command that reads runs.
        let b = gor(&f.home, &["compare", run.to_str().unwrap(), f.after_dir.to_str().unwrap()]).code(1);
        assert!(b.err.contains(file) && b.err.contains("baseline run"), "{}", b.err);
    }
}

#[test]
fn replay_names_a_missing_or_unreadable_file() {
    let f = fixture();
    let (_keep, run) = copy_run(&f.baseline_dir);
    std::fs::remove_file(run.join("states.jsonl")).unwrap();
    let out = gor(&f.home, &["replay", run.to_str().unwrap()]).code(1);
    assert!(out.err.contains("states.jsonl is missing") && out.err.contains("Remedy"), "{}", out.err);

    let (_keep2, run2) = copy_run(&f.baseline_dir);
    std::fs::write(run2.join("manifest.json"), "{ \"not\": \"a manifest\" }").unwrap();
    let out = gor(&f.home, &["replay", run2.to_str().unwrap()]).code(1);
    assert!(out.err.contains("manifest.json") && out.err.contains("not a valid run manifest"), "{}", out.err);

    let (_keep3, run3) = copy_run(&f.baseline_dir);
    std::fs::write(run3.join("events.jsonl"), "not json at all\n").unwrap();
    let out = gor(&f.home, &["replay", run3.to_str().unwrap()]).code(1);
    assert!(out.err.contains("events.jsonl") && out.err.contains("line 1"), "{}", out.err);
}

// ---------------------------------------------------------------------------
// compare
// ---------------------------------------------------------------------------

#[test]
fn compare_baseline_with_after_storm_traces_the_missed_stops_to_the_closure() {
    let f = fixture();
    let out = gor(&f.home, &["compare", BASELINE_RUN_ID, AFTER_RUN_ID, "--demo-answers"]).ok();
    let text = &out.out;
    // Input differences, Locked and Changed.
    assert!(text.contains("  Changed  scenario.revision_id: (baseline, no revision) -> after-storm"), "{text}");
    assert!(text.contains("  Changed  scenario.closed_segments.rover-1: (none) -> seg-041"), "{text}");
    assert!(text.contains("  Locked   run.seed = 1"), "{text}");
    assert!(text.contains("  Locked   run.duration_ticks = 2400"), "{text}");
    assert!(text.contains("Inputs: matched; every common input is locked and identical."), "{text}");
    // Metric deltas.
    assert!(text.contains("  rover-1 inspections_completed: 3 -> 1 (-2)"), "{text}");
    assert!(text.contains("  rover-1 observations_captured: 241 -> 241 (+0)"), "{text}");
    // Causes: the segment and the first blocked tick, because the event exists.
    assert!(
        text.contains("rover-1 missed valley-yard (baseline completed it at tick 927): road segment seg-041 was closed; first blocked at tick 838"),
        "{text}"
    );
    assert!(text.contains("rover-1 missed ridge-pumping (baseline completed it at tick 1819)"), "{text}");
    // The three demonstration answers.
    assert!(text.contains("demonstration answers:"), "{text}");
    for tag in ["(a) rover-1 missed inspection valley-yard", "(b) drone-1 captured drone-1.obs-0040 at tick 200", "(c) drone-1.obs-0040 reached the dashboard at tick 420"] {
        assert!(text.contains(tag), "missing '{tag}'");
    }
    assert!(text.contains(gor_core::INDICATIVE_LABEL), "{text}");
    // Without the flag there are no answers.
    let plain = gor(&f.home, &["compare", BASELINE_RUN_ID, AFTER_RUN_ID]).ok();
    assert!(!plain.out.contains("demonstration answers:"));
}

#[test]
fn compare_of_a_run_with_itself_has_every_delta_zero() {
    let f = fixture();
    let out = gor(&f.home, &["compare", BASELINE_RUN_ID, BASELINE_RUN_ID]).ok();
    let text = &out.out;
    assert!(text.contains("Metrics: every delta is zero."), "{text}");
    assert!(!text.contains("  Changed "), "no input differs: {text}");
    assert!(text.contains("none: every inspection the baseline completed was also completed in the variant"), "{text}");
    let delta_lines: Vec<&str> = text
        .lines()
        .skip_while(|l| !l.starts_with("metric deltas"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .collect();
    assert!(delta_lines.len() >= 20, "every metric is listed, zero or not: {}", delta_lines.len());
    assert!(delta_lines.iter().all(|l| l.ends_with("(+0)")), "{delta_lines:?}");

    // Through the library the same pair says so as well.
    assert!(gor_analysis::Comparison::new(&f.baseline, &f.baseline).all_deltas_zero());

    // JSON: the same figures, machine readable; and the answers when asked.
    let json = gor(&f.home, &["compare", BASELINE_RUN_ID, BASELINE_RUN_ID, "--format", "json", "--demo-answers"]).ok();
    let value: Value = serde_json::from_str(&json.out).expect("valid JSON");
    assert!(value["comparison"]["deltas"].as_array().unwrap().iter().all(|d| d["delta"] == 0));
    assert!(value["demo_answers"].is_object());
}

#[test]
fn compare_csv_writes_the_metrics_of_both_runs() {
    let f = fixture();
    let out = gor(&f.home, &["compare", BASELINE_RUN_ID, AFTER_RUN_ID, "--format", "csv"]).ok();
    let lines: Vec<&str> = out.out.lines().collect();
    // header + (run row + 2 vehicle rows) per run
    assert_eq!(lines.len(), 1 + 3 + 3, "{}", out.out);
    assert!(lines[0].starts_with("role,scope,vehicle_id,"), "{}", lines[0]);
    assert!(lines[1].starts_with("baseline,run,"), "{}", lines[1]);
    assert!(lines[4].starts_with("variant,run,"), "{}", lines[4]);
    let rover = lines.iter().find(|l| l.starts_with("variant,vehicle,rover-1,")).unwrap();
    assert!(rover.contains(",seg-041,"), "first blocked segment is in the metrics: {rover}");
    assert!(rover.contains(",838,"), "{rover}");
    // The CSV body is exactly gor_analysis::metrics_csv.
    let csv = gor_analysis::metrics_csv(&gor_analysis::RunMetrics::from_record(&f.after));
    let body: Vec<String> = csv.lines().skip(1).map(|l| format!("variant,{l}")).collect();
    assert_eq!(&lines[4..], body.iter().map(String::as_str).collect::<Vec<_>>().as_slice());
}

#[test]
fn a_missed_stop_without_a_matching_event_gets_no_claimed_cause() {
    // The same baseline plan, cut short at tick 1000: the rover has not reached
    // ridge-pumping by then, but nothing in the log says why, so none is claimed.
    let f = fixture();
    let world = gor_cli::worlds::load_baseline(&AssetRoot::at(assets_dir()), "ridge-road").unwrap();
    let mut plan = demo::stage3_plan(&world, &demo::builtin_registry(), demo::Stage3Variant::Baseline).unwrap();
    plan.duration_ticks = 1000;
    let manifest = RunManifest::compile(&world, &plan, &demo::builtin_registry()).unwrap();
    let record = execute(world, manifest).unwrap();
    let dir = temp_home();
    let short = dir.path().join("short");
    write_run_dir(&short, &record).unwrap();

    let out = gor(&f.home, &["compare", f.baseline_dir.to_str().unwrap(), short.to_str().unwrap()]).ok();
    let text = &out.out;
    assert!(text.contains("rover-1 missed ridge-pumping (baseline completed it at tick 1819): no event in the variant's log records a cause"), "{text}");
    assert!(!text.contains("segment seg-"), "no segment is named without a closure event: {text}");
    assert!(!text.contains("first blocked"), "{text}");
    assert!(text.contains("Changed  run.duration_ticks: 2400 -> 1000"), "{text}");
    assert!(text.contains("NOT matched"), "{text}");
}

#[test]
fn compare_errors_name_the_run_and_the_remedy() {
    let f = fixture();
    let out = gor(&f.home, &["compare", BASELINE_RUN_ID, "missing-run"]).code(1);
    assert!(out.err.starts_with("error: variant run: "), "{}", out.err);
    assert!(out.err.contains("'missing-run'") && out.err.contains("Remedy"), "{}", out.err);
    let out = gor(&f.home, &["compare", "missing-run", BASELINE_RUN_ID]).code(1);
    assert!(out.err.contains("baseline run"), "{}", out.err);
    gor(&f.home, &["compare", BASELINE_RUN_ID]).code(2);
}

#[test]
fn a_run_directory_can_be_compared_by_path_and_round_trips() {
    let f = fixture();
    // write_run_dir and read_run_dir are inverses.
    let dir = temp_home();
    let copy = dir.path().join("copy");
    write_run_dir(&copy, &f.baseline).unwrap();
    assert_eq!(read_run_dir(&copy).unwrap(), f.baseline);
    assert_eq!(hash_tree(&copy), hash_tree(&f.baseline_dir));
    let out = gor(&f.home, &["compare", copy.to_str().unwrap(), &id(&f.baseline_dir)]).ok();
    assert!(out.out.contains("Metrics: every delta is zero."), "{}", out.out);
}
