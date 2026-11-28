//! Headless kittest and unit tests of the compare screens. Every comparison is built through the
//! real `gor-sim` / `gor-analysis` crates (fixtures copied from `gor-analysis/tests/common`).

use super::fixtures::*;
use super::*;
use crate::actions::UiAction;
use crate::relief::ReliefCache;
use crate::view::ViewState;
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gor_analysis::{Comparison, DemoAnswers, MetricId, demo_answers};
use gor_core::ids::RunId;
use gor_profiles::ProfileRegistry;
use gor_sim::{RunRecord, Weather};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Screen,
    Metrics,
    Causes,
    Answers,
    Bundle,
}

struct H {
    which: Which,
    runs: Vec<RunChoice>,
    baseline: Option<RunId>,
    variant: Option<RunId>,
    comparison: Option<Comparison>,
    answers: Option<DemoAnswers>,
    export: Option<ExportOutcome>,
    import: Option<ImportOutcome>,
    rerun: Option<RerunOutcome>,
    state: CompareUiState,
    actions: Vec<CompareAction>,
}

fn rid(s: &str) -> RunId {
    RunId::new(s).unwrap()
}

fn choice(id: &str, title: &str, revision: Option<&str>, final_tick: u64, comparable: bool) -> RunChoice {
    RunChoice {
        id: rid(id),
        title: title.to_string(),
        exercise: "test".to_string(),
        revision: revision.map(str::to_string),
        final_tick,
        event_digest: format!("{id}{}", "ab".repeat(30)),
        comparable,
    }
}

impl H {
    fn new(which: Which, baseline: &RunRecord, variant: &RunRecord) -> H {
        let c = Comparison::new(baseline, variant);
        let answers = demo_answers(&c);
        H {
            which,
            runs: vec![choice("run-a", "Baseline run plan", None, 200, true), choice("run-b", "Storm run plan", Some("after-storm"), 200, true)],
            baseline: Some(rid("run-a")),
            variant: Some(rid("run-b")),
            comparison: Some(c),
            answers: Some(answers),
            export: None,
            import: None,
            rerun: None,
            state: CompareUiState::default(),
            actions: Vec::new(),
        }
    }

    fn bare(which: Which) -> H {
        H {
            which,
            runs: vec![choice("run-a", "Baseline run plan", None, 200, true), choice("run-b", "Storm run plan", Some("after-storm"), 200, true)],
            baseline: Some(rid("run-a")),
            variant: None,
            comparison: None,
            answers: None,
            export: None,
            import: None,
            rerun: None,
            state: CompareUiState::default(),
            actions: Vec::new(),
        }
    }

    fn c(&self) -> &Comparison {
        self.comparison.as_ref().unwrap()
    }
}

fn run_panel(ui: &mut egui::Ui, h: &mut H) {
    let view = CompareView {
        runs: &h.runs,
        baseline: h.baseline.as_ref(),
        variant: h.variant.as_ref(),
        comparison: h.comparison.as_ref(),
        answers: h.answers.as_ref(),
    };
    let bundle = BundleView { export: h.export.as_ref(), import: h.import.as_ref(), rerun: h.rerun.as_ref() };
    let actions = match h.which {
        Which::Screen => compare_screen(ui, &view, &mut h.state),
        Which::Metrics => metrics_table(ui, &view, &h.state),
        Which::Causes => cause_panel(ui, &view),
        Which::Answers => answers_panel(ui, &view),
        Which::Bundle => bundle_panel(ui, &bundle, &mut h.state),
    };
    for a in &actions {
        h.state.apply(a);
    }
    h.actions.extend(actions);
}

fn builder<S>(size: egui::Vec2) -> egui_kittest::HarnessBuilder<S> {
    Harness::builder().with_size(size).with_context_setup(|ctx| {
        crate::theme::apply(ctx);
        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Panic);
    })
}

fn harness(h: H) -> Harness<'static, H> {
    builder(vec2(1200.0, 900.0)).build_ui_state(run_panel, h)
}

// ---------------------------------------------------------------------------
// Pairs
// ---------------------------------------------------------------------------

fn storm_pair() -> (RunRecord, RunRecord) {
    (combined_record(&[], None), combined_record(&["seg-b"], Some("after-storm")))
}

fn rover_plan_run(closed: &[&str], truncate_at: Option<u64>) -> RunRecord {
    let w = world(closed, None);
    let mut registry = ProfileRegistry::new();
    let r = assign(&mut registry, &rover(), "rover-1", Some(0), road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]));
    let p = plan(&w, 200, vec![r], vec![]);
    match truncate_at {
        Some(t) => truncated_record_of(&w, &registry, &p, t),
        None => record_of(&w, &registry, &p),
    }
}

/// Another seed, rain and a copy of the rover profile.
fn mismatched_variant() -> RunRecord {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let alt = rover().duplicate(gor_core::ids::ProfileId::new("rover-alt").unwrap(), "Rover alternative");
    let r = assign(&mut registry, &alt, "rover-1", Some(0), road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]));
    let mut p = plan(&w, 200, vec![r], vec![]);
    p.seed = 7;
    p.weather = Weather::Rain;
    record_of(&w, &registry, &p)
}

fn no_stop_record(outage_end: u64) -> RunRecord {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(&mut registry, &equipment(5, 2), "eq-1", None, gor_sim::Task::Stationary);
    record_of(&w, &registry, &plan(&w, 25, vec![eq], vec![outage("outage-1", 10, outage_end)]))
}

fn texts(h: &Harness<'_, H>, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

// ---------------------------------------------------------------------------
// Control pair
// ---------------------------------------------------------------------------

#[test]
fn control_pair_shows_every_delta_as_zero_and_no_causes() {
    let a = combined_record(&[], None);
    let b = combined_record(&[], None);
    let h = H::new(Which::Metrics, &a, &b);
    let c = h.c();
    assert!(c.is_matched() && c.all_deltas_zero() && c.missed_stops.is_empty());
    let mut rows = metric_rows(c);
    for (_, v) in vehicle_metric_rows(c) {
        rows.extend(v);
    }
    assert!(rows.len() > 20);
    for r in &rows {
        assert!(r.delta == "0" || r.delta == "n/a", "{r:?}");
    }
    assert!(rows.iter().filter(|r| r.delta == "0").count() >= 20);
    let mut ui = harness(h);
    ui.run_steps(2);
    // Every row has a delta cell showing exactly "0" (the 10 run-wide rows alone give 10 of them).
    assert!(texts(&ui, "0") >= 10);
    ui.get_by_label("Every delta is 0.");
    assert!(ui.state().actions.is_empty());

    let mut screen = harness(H::new(Which::Screen, &a, &b));
    screen.run_steps(2);
    screen.get_by_label(INPUTS_MATCHED);
    assert!(screen.query_by_label(NOT_MATCHED_BANNER).is_none());
    let mut causes = harness(H::new(Which::Causes, &a, &b));
    causes.run_steps(2);
    causes.get_by_label("No inspection that the baseline completed was missed in the variant.");
}

// ---------------------------------------------------------------------------
// After storm: causes, matched / locked, metric clicks
// ---------------------------------------------------------------------------

#[test]
fn after_storm_cause_names_the_segment_the_tick_and_seeks_on_click() {
    let (a, b) = storm_pair();
    let h = H::new(Which::Causes, &a, &b);
    let c = h.c();
    let missed = &c.missed_stops;
    assert_eq!(missed.len(), 2, "stop-2 and stop-3");
    let first = &missed[0];
    let gor_analysis::Cause::Closure { segment_id, first_blocked_tick, event_seq } = &first.cause else { panic!("{:?}", first.cause) };
    assert_eq!((segment_id.as_str(), *first_blocked_tick), ("seg-b", 54));
    let expected = format!("Blocked at closed segment seg-b, first blocked at tick 54 (event #{event_seq})");
    assert_eq!(cause_text(&first.cause), expected);
    assert!(first.cause_absent_in_baseline);

    let mut ui = harness(h);
    ui.run_steps(2);
    assert_eq!(texts(&ui, &expected), 2, "stop-2 and stop-3 share the closure");
    ui.get_by_label("rover-1 missed stop-2");
    let seq = ui.state().c().missed_stops[0].baseline_completed_seq;
    ui.get_by_label(&format!("completed at tick 81 in baseline (event #{seq})"));
    assert_eq!(texts(&ui, "Cause absent in baseline: the baseline recorded no matching event."), 2);
    assert!(ui.state().actions.is_empty(), "rendering emits nothing");
    ui.get_all_by_label(&expected).next().unwrap().click();
    ui.run();
    assert_eq!(ui.state().actions, vec![CompareAction::SeekTick(54)]);
}

#[test]
fn after_storm_screen_states_matched_and_locked_and_metric_click_selects() {
    let (a, b) = storm_pair();
    let mut screen = harness(H::new(Which::Screen, &a, &b));
    screen.run_steps(2);
    screen.get_by_label(INPUTS_MATCHED);
    assert!(screen.state().state.locked && screen.state().c().is_matched());
    // The scenario edit itself is listed as Changed (revision, world hash, closed segment).
    let fields: Vec<&str> = input_rows(screen.state().c()).0.iter().map(|d| d.field.as_str()).collect();
    assert!(fields.contains(&"scenario.revision_id"), "{fields:?}");
    assert!(texts(&screen, "Changed") >= 2);
    screen.get_by_label("Revision");
    screen.get_by_label("revision after-storm");
    screen.get_by_label("baseline (no revision)");

    let mut m = harness(H::new(Which::Metrics, &a, &b));
    m.run_steps(2);
    m.get_by_label(&metric_button_name(None, MetricId::CompletedInspections)).click();
    m.run();
    assert_eq!(m.state().actions, vec![CompareAction::SelectMetric { vehicle: None, metric: MetricId::CompletedInspections }]);
    assert_eq!(m.state().state.selected_metric, Some((None, MetricId::CompletedInspections)));
    let v = gor_core::ids::VehicleId::new("rover-1").unwrap();
    m.get_by_label(&metric_button_name(Some(&v), MetricId::FirstBlocked)).click();
    m.run();
    assert_eq!(m.state().actions.last(), Some(&CompareAction::SelectMetric { vehicle: Some(v), metric: MetricId::FirstBlocked }));
    // The storm costs the rover its stops: completed inspections shows a negative delta.
    let rows = metric_rows(m.state().c());
    let completed = rows.iter().find(|r| r.metric == MetricId::CompletedInspections).unwrap();
    assert_eq!(completed.delta, "-2");
}

// ---------------------------------------------------------------------------
// Mismatched pair, lock box
// ---------------------------------------------------------------------------

#[test]
fn mismatched_pair_lists_changes_shows_banner_when_locked_and_unlocking_hides_it() {
    let a = rover_plan_run(&[], None);
    let b = mismatched_variant();
    let mut h = harness(H::new(Which::Screen, &a, &b));
    h.run_steps(2);
    let (changed, _locked) = input_rows(h.state().c());
    let fields: Vec<&str> = changed.iter().map(|d| d.field.as_str()).collect();
    for f in ["run.seed", "run.weather", "vehicle.rover-1.profile_id", "vehicle.rover-1.profile_hash"] {
        assert!(fields.contains(&f), "{f} in {fields:?}");
    }
    assert!(changed.iter().all(|d| d.kind == gor_analysis::InputKind::Changed));
    let seed = changed.iter().find(|d| d.field == "run.seed").unwrap();
    assert_eq!((seed.baseline.as_str(), seed.variant.as_str()), ("42", "7"));
    h.get_by_label("run.seed");
    h.get_by_label("rain");
    assert!(texts(&h, "Changed") >= 4);
    h.get_by_label(NOT_MATCHED_BANNER);
    assert!(h.query_by_label(INPUTS_MATCHED).is_none());
    // Deltas are still computed for an unmatched pair.
    assert!(!metric_rows(h.state().c()).is_empty());

    h.get_by_label(LOCK_LABEL).click();
    h.run();
    assert!(!h.state().state.locked);
    assert_eq!(h.state().actions, vec![CompareAction::LockInputs(false)]);
    assert!(h.query_by_label(NOT_MATCHED_BANNER).is_none(), "unlocking hides the banner");
    h.get_by_label("run.seed"); // the differences are still listed
}

#[test]
fn unmatched_runs_still_render_side_by_side_in_the_metrics_table() {
    let a = rover_plan_run(&[], None);
    let b = mismatched_variant();
    let mut h = harness(H::new(Which::Metrics, &a, &b));
    h.run_steps(2);
    h.get_by_label(&metric_button_name(None, MetricId::BatteryUse));
}

// ---------------------------------------------------------------------------
// Zero denominators, observation rows
// ---------------------------------------------------------------------------

#[test]
fn zero_denominator_reads_no_assigned_inspections_without_nan_or_zero_over_zero() {
    let a = no_stop_record(25);
    let b = no_stop_record(25);
    let h = H::new(Which::Metrics, &a, &b);
    let c = h.c();
    let mut rows = metric_rows(c);
    for (_, v) in vehicle_metric_rows(c) {
        rows.extend(v);
    }
    for r in &rows {
        for t in [&r.baseline, &r.variant, &r.delta] {
            assert!(!t.contains("NaN") && !t.contains("0/0") && !t.contains("inf"), "{r:?}");
        }
    }
    let completed = rows.iter().find(|r| r.metric == MetricId::CompletedInspections && r.vehicle.is_none()).unwrap();
    assert_eq!((completed.baseline.as_str(), completed.variant.as_str(), completed.delta.as_str()), ("no assigned inspections", "no assigned inspections", "0"));
    let mut ui = harness(h);
    ui.run_steps(2);
    assert!(texts(&ui, "no assigned inspections") >= 2);
}

#[test]
fn undelivered_overflow_and_delayed_are_separate_rows() {
    // Outage [10, 30) over 25 ticks: queued observations stay on board (undelivered), the third overflows.
    let a = no_stop_record(25); // delivered at 25: delayed 2, overflow 1
    let b = no_stop_record(30); // never restored: undelivered 2, overflow 1
    let h = H::new(Which::Metrics, &a, &b);
    let rows = metric_rows(h.c());
    let by = |m: MetricId| rows.iter().find(|r| r.metric == m).unwrap().clone();
    let (delayed, undelivered, overflow) = (by(MetricId::DelayedObservations), by(MetricId::UndeliveredObservations), by(MetricId::OverflowObservations));
    assert_eq!((delayed.baseline.as_str(), delayed.variant.as_str(), delayed.delta.as_str()), ("2", "0", "-2"));
    assert_eq!((undelivered.baseline.as_str(), undelivered.variant.as_str(), undelivered.delta.as_str()), ("0", "2", "+2"));
    assert_eq!((overflow.baseline.as_str(), overflow.variant.as_str(), overflow.delta.as_str()), ("1", "2", "+1"));
    let mut ui = harness(h);
    ui.run_steps(2);
    for m in [MetricId::DelayedObservations, MetricId::UndeliveredObservations, MetricId::OverflowObservations] {
        ui.get_by_label(&metric_button_name(None, m));
    }
    ui.get_by_label("How these are counted");
}

#[test]
fn definitions_cover_every_metric() {
    for m in MetricId::ALL {
        assert!(DEFINITIONS.iter().any(|(d, text)| *d == m && !text.is_empty()), "{m:?}");
    }
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

#[test]
fn answers_show_capture_and_delivery_ticks_separately() {
    let (a, b) = storm_pair();
    let h = H::new(Which::Answers, &a, &b);
    let rows = answer_rows(h.answers.as_ref().unwrap());
    assert!(rows.len() >= 6, "{rows:?}");
    let drone: Vec<&AnswerRow> = rows.iter().filter(|r| r.vehicle == "drone-1").collect();
    assert_eq!(drone.iter().map(|r| r.capture_tick).collect::<Vec<_>>(), [60, 65, 70, 75]);
    for r in &drone {
        assert_eq!(r.delivery_tick, "80", "{r:?}");
        assert_eq!(r.restoration_tick, "80");
        assert_eq!(r.fate, "queued -> delivered at tick 80");
    }
    let mut ui = harness(h);
    ui.run_steps(2);
    for head in ["Observation", "Captured at tick", "Delivered at tick", "Service restored at tick", "Fate"] {
        ui.get_by_label(head);
    }
    ui.get_by_label("(a) Why was an inspection missed?");
    ui.get_by_label("(b) What did the vehicles record while the service was unavailable?");
    ui.get_by_label("(c) When did those observations reach the dashboard?");
    assert!(texts(&ui, "queued -> delivered at tick 80") >= 6);
    assert!(texts(&ui, "60") >= 1 && texts(&ui, "80") >= 6);
    // Clicking an observation moves the cursor to its capture tick.
    let id = drone[1].observation_id.clone();
    ui.get_by_label(&id).click();
    ui.run();
    assert_eq!(ui.state().actions, vec![CompareAction::SeekTick(65)]);
}

#[test]
fn answers_show_overflow_loss_and_undelivered_distinctly() {
    // F1: outage [10, 25), buffer 2: captures at 10 and 15 are queued and delivered at 25; 20 is lost.
    let f1 = f1_record();
    let h = H::new(Which::Answers, &f1, &f1);
    let rows = answer_rows(h.answers.as_ref().unwrap());
    let fates: Vec<(&str, &str)> = rows.iter().map(|r| (r.fate.as_str(), r.delivery_tick.as_str())).collect();
    assert_eq!(fates, [("queued -> delivered at tick 25", "25"), ("queued -> delivered at tick 25", "25"), ("lost: buffer full", "not delivered")]);
    assert_eq!(rows.iter().map(|r| r.capture_tick).collect::<Vec<_>>(), [10, 15, 20]);
    assert!(rows.iter().all(|r| r.restoration_tick == "25"));
    let mut ui = harness(h);
    ui.run_steps(2);
    ui.get_by_label("lost: buffer full");
    // An outage that is never restored leaves the queued ones undelivered.
    let never = no_stop_record(30);
    let rows = answer_rows(&demo_answers(&Comparison::new(&never, &never)));
    assert!(rows.iter().any(|r| r.fate == "queued -> undelivered (still on board at the end)" && r.restoration_tick == "not restored"), "{rows:?}");
}

// ---------------------------------------------------------------------------
// Truncated run
// ---------------------------------------------------------------------------

#[test]
fn truncated_run_says_not_comparable_and_still_shows_values() {
    let a = rover_plan_run(&[], None);
    let b = rover_plan_run(&[], Some(60));
    let h = H::new(Which::Screen, &a, &b);
    let text = not_comparable_text(h.c()).expect("not comparable");
    assert!(text.starts_with("Not comparable: "), "{text}");
    assert!(text.len() > "Not comparable: ".len());
    let mut ui = harness(h);
    ui.run_steps(2);
    ui.get_by_label(&text);
    let mut m = harness(H::new(Which::Metrics, &a, &b));
    m.run_steps(2);
    m.get_by_label(&metric_button_name(None, MetricId::CompletedInspections));
    let rows = metric_rows(m.state().c());
    let completed = rows.iter().find(|r| r.metric == MetricId::CompletedInspections).unwrap();
    assert_eq!(completed.baseline, "3 of 3");
    assert_eq!(completed.variant, "1 of 3");
    // A miss with no matching reason event says so and never invents one.
    let mut causes = harness(H::new(Which::Causes, &a, &b));
    causes.run_steps(2);
    assert!(texts(&causes, "No recorded cause") >= 1);
    let rows = cause_rows(causes.state().c());
    assert!(rows.iter().all(|r| !r.recorded && r.cause == "No recorded cause"));
    // Clicking it seeks to the tick the baseline completed the stop.
    causes.get_all_by_label("No recorded cause").next().unwrap().click();
    causes.run();
    assert!(matches!(causes.state().actions.as_slice(), [CompareAction::SeekTick(t)] if *t == causes.state().c().missed_stops[0].baseline_completed_tick));
}

// ---------------------------------------------------------------------------
// Pickers
// ---------------------------------------------------------------------------

#[test]
fn pickers_emit_pick_and_swap_actions() {
    let mut h = harness(H::bare(Which::Screen));
    h.run_steps(2);
    h.get_by_label("Variant run").click();
    h.run();
    let b = run_label(&h.state().runs[1]);
    assert!(b.contains("revision after-storm") && b.contains("final tick 200") && b.contains("comparable"), "{b}");
    h.get_by_label(&b).click();
    h.run();
    assert_eq!(h.state().actions, vec![CompareAction::PickVariant(rid("run-b"))]);
    // Swap needs two picked runs.
    assert!(h.query_by_label("Swap").is_some());

    let (a, bb) = storm_pair();
    let mut h = harness(H::new(Which::Screen, &a, &bb));
    h.run_steps(2);
    h.get_by_label("Swap").click();
    h.run();
    assert_eq!(h.state().actions, vec![CompareAction::Swap]);
}

#[test]
fn run_label_marks_runs_that_cannot_be_compared() {
    let r = choice("run-c", "Cut short", None, 60, false);
    let s = run_label(&r);
    assert!(s.contains("Cut short") && s.contains("baseline (no revision)") && s.contains("final tick 60") && s.ends_with("not comparable"), "{s}");
    assert!(s.contains("run-cabababa"), "twelve digest characters: {s}");
}

// ---------------------------------------------------------------------------
// Bundle panel
// ---------------------------------------------------------------------------

fn summary() -> ImportSummary {
    ImportSummary {
        format_version: 1,
        model_version: "gor-model-1".into(),
        engine_build_id: "build-9".into(),
        runs: vec!["baseline: Test plan".into(), "variant: Test plan".into()],
        revisions: vec!["after-storm".into()],
        profiles: vec!["rover-v1".into()],
        asset_count: 14,
    }
}

fn bundle_harness(import: Option<ImportOutcome>, rerun: Option<RerunOutcome>) -> Harness<'static, H> {
    let mut h = H::bare(Which::Bundle);
    h.import = import;
    h.rerun = rerun;
    let mut ui = harness(h);
    ui.run_steps(2);
    ui
}

#[test]
fn failed_import_names_the_asset_and_says_no_run_was_loaded() {
    let failure = ImportFailure {
        message: "'states.jsonl' is damaged: its SHA-256 is 1 but SHA256SUMS lists 2. Remedy: copy the bundle again".into(),
        asset: Some("runs/variant/states.jsonl".into()),
    };
    let mut ui = bundle_harness(Some(ImportOutcome::Failed(failure.clone())), None);
    ui.get_by_label("runs/variant/states.jsonl");
    ui.get_by_label(NO_RUN_LOADED);
    ui.get_by_label(&failure.message);
    assert!(ui.query_by_label(CHECKSUMS_ONLY_LABEL).is_none());
    assert!(ui.query_by_label(REPRODUCED_LABEL).is_none());
    // Rerun and Open report need an imported bundle.
    ui.get_by_label("Rerun").click();
    ui.get_by_label("Open report").click();
    ui.run();
    assert!(ui.state().actions.is_empty(), "disabled buttons emit nothing");
}

#[test]
fn successful_import_is_checksums_verified_not_reproduced() {
    let mut ui = bundle_harness(Some(ImportOutcome::Imported(summary())), None);
    ui.get_by_label(CHECKSUMS_ONLY_LABEL);
    assert!(ui.query_by_label(REPRODUCED_LABEL).is_none());
    assert!(ui.query_by_label(NO_RUN_LOADED).is_none());
    ui.get_by_label("Format version 1");
    ui.get_by_label("Model version gor-model-1");
    ui.get_by_label("Engine build build-9");
    ui.get_by_label("Runs: baseline: Test plan; variant: Test plan");
    ui.get_by_label("Revisions: after-storm");
    ui.get_by_label("Profiles: rover-v1");
    ui.get_by_label("Assets: 14");
    ui.get_by_label(NOTE_CHECKSUMS);
    ui.get_by_label("Rerun").click();
    ui.run();
    ui.get_by_label("Open report").click();
    ui.run();
    assert_eq!(ui.state().actions, vec![CompareAction::RerunBundle, CompareAction::OpenReport]);
}

#[test]
fn only_a_reproduced_rerun_says_reproduced() {
    let imported = Some(ImportOutcome::Imported(summary()));
    let ui = bundle_harness(imported.clone(), Some(RerunOutcome::Reproduced { event_digest: "dd".repeat(32) }));
    ui.get_by_label(REPRODUCED_LABEL);
    assert!(ui.query_by_label(CHECKSUMS_ONLY_LABEL).is_none(), "the stronger statement replaces the weaker");

    let ui = bundle_harness(imported.clone(), Some(RerunOutcome::NotReproduced { what_differs: vec!["variant event digest differs".into()] }));
    assert!(ui.query_by_label(REPRODUCED_LABEL).is_none());
    ui.get_by_label("Not reproduced: the rerun differs from the recording");
    ui.get_by_label("- variant event digest differs");
    ui.get_by_label(CHECKSUMS_ONLY_LABEL);

    let ui = bundle_harness(imported, Some(RerunOutcome::NotAttempted { reason: "bundle model gor-model-0 is not this build's model".into() }));
    assert!(ui.query_by_label(REPRODUCED_LABEL).is_none());
    ui.get_by_label("Not attempted: incompatible conditions");
    ui.get_by_label("bundle model gor-model-0 is not this build's model");
}

#[test]
fn export_and_import_emit_their_actions_with_the_typed_paths() {
    let mut ui = bundle_harness(None, None);
    // The export path has a default name.
    assert_eq!(ui.state().state.export_path, DEFAULT_EXPORT_NAME);
    ui.get_by_label("Export bundle").click();
    ui.run();
    assert_eq!(ui.state().actions, vec![CompareAction::ExportBundle { path: DEFAULT_EXPORT_NAME.to_string() }]);

    ui.get_by_label("Export path").focus();
    ui.run();
    ui.get_by_label("Export path").type_text("x");
    ui.run();
    ui.get_by_label("Import path").focus();
    ui.run();
    ui.get_by_label("Import path").type_text("in.gorbundle");
    ui.run();
    assert_eq!(ui.state().state.import_path, "in.gorbundle");
    ui.get_by_label("Import bundle").click();
    ui.run();
    assert_eq!(ui.state().actions.last(), Some(&CompareAction::ImportBundle { path: "in.gorbundle".to_string() }));
}

#[test]
fn export_result_shows_size_and_checksum_and_failures_show_their_text() {
    let mut h = H::bare(Which::Bundle);
    h.export = Some(ExportOutcome::Done(ExportResult { path: "out/comparison.gorbundle".into(), bytes: 1_394_000, sha256: "ab".repeat(32) }));
    let mut ui = harness(h);
    ui.run_steps(2);
    ui.get_by_label(&format!("Exported 1.33 MiB, sha256 {}", "ab".repeat(32)));

    let mut h = H::bare(Which::Bundle);
    h.export = Some(ExportOutcome::Failed("out: permission denied. Remedy: check the location".into()));
    let mut ui = harness(h);
    ui.run_steps(2);
    ui.get_by_label("Export failed: out: permission denied. Remedy: check the location");
}

#[test]
fn sizes_are_rounded_to_two_decimals() {
    assert_eq!(format_size(0), "0 B");
    assert_eq!(format_size(1023), "1023 B");
    assert_eq!(format_size(1536), "1.50 KiB");
    assert_eq!(format_size(1_394_000), "1.33 MiB");
    assert_eq!(format_size(u64::MAX), "17592186044416.00 MiB");
}

// ---------------------------------------------------------------------------
// The composed screen
// ---------------------------------------------------------------------------

struct Composed {
    h: H,
    view: ViewState,
    relief: ReliefCache,
    world: gor_core::world::World,
    snapshot: gor_core::snapshot::WorldSnapshot,
    ui_actions: Vec<UiAction>,
}

fn composed() -> Harness<'static, Composed> {
    let (a, b) = storm_pair();
    let world = crate::test_support::fixture_world();
    let snapshot = crate::test_support::fixture_snapshot(&world);
    let composed = Composed {
        h: H::new(Which::Causes, &a, &b),
        view: ViewState::default(),
        relief: ReliefCache::default(),
        world,
        snapshot,
        ui_actions: Vec::new(),
    };
    builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, s: &mut Composed| {
            let h = &mut s.h;
            let view = CompareView {
                runs: &h.runs,
                baseline: h.baseline.as_ref(),
                variant: h.variant.as_ref(),
                comparison: h.comparison.as_ref(),
                answers: h.answers.as_ref(),
            };
            let bundle = BundleView { export: h.export.as_ref(), import: h.import.as_ref(), rerun: h.rerun.as_ref() };
            let (ui_actions, actions) =
                compare_exercise_screen(ui, &s.world, &s.snapshot, &view, &bundle, &mut s.view, &mut s.relief, &mut h.state);
            for a in &actions {
                h.state.apply(a);
            }
            h.actions.extend(actions);
            s.ui_actions.extend(ui_actions);
        },
        composed,
    )
}

#[test]
fn compare_exercise_screen_renders_three_frames_without_emitting_actions() {
    let mut ui = composed();
    ui.run_steps(3);
    assert!(ui.state().h.actions.is_empty(), "{:?}", ui.state().h.actions);
    assert!(ui.state().ui_actions.is_empty(), "{:?}", ui.state().ui_actions);
    ui.get_by_label(gor_core::INDICATIVE_LABEL);
    ui.get_by_label("Recorded state at tick 1");
    ui.get_by_label(INPUTS_MATCHED);
    for tab in CompareTab::ALL {
        ui.state_mut().h.state.tab = tab;
        ui.run_steps(3);
        ui.get_by_label(gor_core::INDICATIVE_LABEL);
    }
    assert!(ui.state().h.actions.is_empty());
    assert!(ui.state().ui_actions.is_empty());
    ui.get_by_label("Close").click();
    ui.run();
    assert_eq!(ui.state().h.actions, vec![CompareAction::Close]);
}

#[test]
fn compare_exercise_screen_shows_cause_and_metrics_and_small_windows_do_not_panic() {
    let mut ui = composed();
    ui.run_steps(3);
    ui.get_by_label(&metric_button_name(None, MetricId::CompletedInspections));
    ui.get_by_label("rover-1 missed stop-2");
    let mut small = builder(vec2(640.0, 420.0)).build_ui_state(
        |ui, s: &mut Composed| {
            let h = &mut s.h;
            let view = CompareView::empty(&h.runs);
            let _ = compare_exercise_screen(ui, &s.world, &s.snapshot, &view, &BundleView::default(), &mut s.view, &mut s.relief, &mut h.state);
        },
        Composed {
            h: H::bare(Which::Causes),
            view: ViewState::default(),
            relief: ReliefCache::default(),
            world: crate::test_support::fixture_world(),
            snapshot: crate::test_support::fixture_snapshot(&crate::test_support::fixture_world()),
            ui_actions: Vec::new(),
        },
    );
    small.run_steps(3);
}

#[test]
fn nothing_picked_screens_render_hints_and_emit_nothing() {
    for which in [Which::Screen, Which::Metrics, Which::Causes, Which::Answers, Which::Bundle] {
        let mut ui = harness(H::bare(which));
        ui.run_steps(3);
        assert!(ui.state().actions.is_empty());
    }
}
