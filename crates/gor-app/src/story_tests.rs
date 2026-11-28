//! The product story through `AppCore`, with no window: edit, save, reopen, profiles, run, replay,
//! compare, export, import, rerun. Every test uses its own temporary profile folder and a fake 3D
//! worker. The same actions are driven through the real window by `scripts/full_story.script`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gor_cli::commands::run::{RunOptions, run_manifest};
use gor_cli::demo::{Stage3Variant, stage3_plan};
use gor_cli::storm::{AFTER_STORM_LABEL, AFTER_STORM_REVISION_ID, after_storm_world, build_after_storm};
use gor_cli::{AssetRoot, runs};
use gor_core::ids::{ExerciseId, ProfileId, RevisionId};
use gor_core::world::World;
use gor_profiles::ProfileDraft;
use gor_scenario::EditCommand;
use gor_store::{Fault, FaultInjector};
use gor_ui::UiAction;
use gor_ui::compare_ui::{CompareAction, ExportOutcome, ImportOutcome, RerunOutcome};
use gor_ui::editor::EditorAction;
use gor_ui::run_ui::{ProfileFeedback, RunAction};

use crate::app_core::{AppConfig, AppCore, Mode, Screen};
use crate::host::HostAction;
use crate::view3d::testing::{FakeClient, FakeLog};
use crate::view3d::{ClientFactory, View3dClient};

struct Env {
    core: AppCore,
    dir: PathBuf,
    _tmp: Option<tempfile::TempDir>,
}

impl std::ops::Deref for Env {
    type Target = AppCore;
    fn deref(&self) -> &AppCore {
        &self.core
    }
}

impl std::ops::DerefMut for Env {
    fn deref_mut(&mut self) -> &mut AppCore {
        &mut self.core
    }
}

fn factory() -> ClientFactory {
    let log = Arc::new(Mutex::new(FakeLog::default()));
    Box::new(move || Box::new(FakeClient::new(log.clone())) as Box<dyn View3dClient>)
}

/// An app over a fresh temporary profile folder.
fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let core = AppCore::new(AppConfig { profile_dir: Some(dir.clone()), ..Default::default() }, factory());
    Env { core, dir, _tmp: Some(tmp) }
}

/// An app over an existing profile folder (a restart), optionally with a store fault.
fn env_in(dir: &Path, faults: Option<FaultInjector>) -> Env {
    let core = AppCore::new(AppConfig { profile_dir: Some(dir.to_path_buf()), faults, ..Default::default() }, factory());
    Env { core, dir: dir.to_path_buf(), _tmp: None }
}

fn open_ridge_road(core: &mut AppCore) {
    core.apply(UiAction::OpenExercise(ExerciseId::new("ridge-road").unwrap()), Instant::now());
    assert_eq!(core.screen, Screen::Exercise, "{:?}", core.error);
}

fn baseline(core: &AppCore) -> Arc<World> {
    core.session.as_ref().unwrap().baseline.clone()
}

/// The commands the editor emits for "After storm" (the same list `gor-headless` builds).
fn storm_commands(base: &Arc<World>) -> Vec<EditCommand> {
    let id = RevisionId::new(AFTER_STORM_REVISION_ID).unwrap();
    build_after_storm(base, &id, AFTER_STORM_LABEL).unwrap().revision.commands
}

fn edit_all(core: &mut AppCore, commands: &[EditCommand]) {
    for c in commands {
        core.apply_editor(EditorAction::Command(c.clone()));
        assert!(core.session.as_ref().unwrap().edit.st.errors.is_empty(), "{:?}", core.session.as_ref().unwrap().edit.st.errors);
    }
}

fn save_as(core: &mut AppCore, label: &str) {
    core.apply_editor(EditorAction::SaveRevision { label: label.to_string() });
}

fn s(core: &AppCore) -> &crate::app_core::ExerciseSession {
    core.session.as_ref().unwrap()
}

/// Make "After storm" through the editor's actions and save it.
fn make_after_storm(core: &mut AppCore) -> String {
    let base = baseline(core);
    edit_all(core, &storm_commands(&base));
    assert!(s(core).edit.dirty);
    save_as(core, AFTER_STORM_LABEL);
    assert!(!s(core).edit.dirty, "{:?} {:?}", s(core).notice, s(core).edit.st.errors);
    s(core).edit.state_hash()
}

#[test]
fn edit_save_reopen_gives_the_same_state_hash_and_the_baseline_is_untouched() {
    let mut app = env();
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let baseline_hash = base.state_hash();
    let expected = after_storm_world(&base).unwrap().state_hash();

    // The edits go through the editor's actions; the journal keeps them while they are unsaved.
    let commands = storm_commands(&base);
    edit_all(&mut app, &commands);
    assert!(s(&app).edit.dirty);
    assert_eq!(s(&app).edit.journal.as_ref().map(gor_store::DraftJournal::len), Some(commands.len()));
    assert_eq!(s(&app).edit.state_hash(), expected, "the draft is the reference After storm");
    assert!(s(&app).edit.changes.summary_lines().iter().any(|l| l.contains("terrain") || l.contains("closed")), "{:?}", s(&app).edit.changes.summary_lines());

    save_as(&mut app, AFTER_STORM_LABEL);
    assert!(!s(&app).edit.dirty);
    assert!(s(&app).edit.journal.is_none(), "a saved draft's journal is removed");
    assert_eq!(s(&app).edit.rows.len(), 1);
    assert_eq!(s(&app).edit.rows[0].id.as_str(), AFTER_STORM_REVISION_ID);
    assert!(s(&app).edit.rows[0].is_head);
    assert_eq!(s(&app).edit.state_hash(), expected);

    app.apply_editor(EditorAction::OpenBaseline);
    assert!(s(&app).edit.draft.current().closed_segments.is_empty());
    assert_eq!(s(&app).edit.draft.current().state_hash(), baseline_hash);
    assert_eq!(baseline(&app).state_hash(), baseline_hash, "the installed baseline never changes");

    app.apply_editor(EditorAction::OpenRevision(RevisionId::new(AFTER_STORM_REVISION_ID).unwrap()));
    assert_eq!(s(&app).edit.state_hash(), expected, "reopening a revision gives the identical state");
    assert_eq!(s(&app).edit.open_world.exercise.revision_id.as_ref().map(ToString::to_string).as_deref(), Some("after-storm"));
    assert!(!s(&app).edit.dirty);
}

#[test]
fn undo_and_redo_keep_the_journal_equal_to_the_draft() {
    let mut app = env();
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let commands = storm_commands(&base);
    edit_all(&mut app, &commands[..3]);
    app.apply_editor(EditorAction::Undo);
    assert_eq!(s(&app).edit.draft.command_count(), 2);
    assert_eq!(s(&app).edit.journal.as_ref().map(gor_store::DraftJournal::len), Some(2));
    app.apply_editor(EditorAction::Redo);
    assert_eq!(s(&app).edit.journal.as_ref().map(gor_store::DraftJournal::len), Some(3));
    app.apply_editor(EditorAction::Undo);
    app.apply_editor(EditorAction::Undo);
    app.apply_editor(EditorAction::Undo);
    assert!(!s(&app).edit.dirty);
    assert!(s(&app).edit.journal.is_none(), "a clean draft keeps no journal");
}

#[test]
fn a_refused_command_is_reported_beside_its_field_and_changes_nothing() {
    let mut app = env();
    open_ridge_road(&mut app);
    let before = s(&app).edit.state_hash();
    let bad = EditCommand::SetEntityStatus {
        command_id: s(&app).edit.next_command_id(0),
        entity_id: gor_core::ids::EntityId::new("no-such-object").unwrap(),
        status: gor_core::entity::EntityStatus::Fallen,
    };
    app.apply_editor(EditorAction::Command(bad));
    assert!(!s(&app).edit.st.errors.is_empty());
    assert_eq!(s(&app).edit.state_hash(), before);
    assert!(!s(&app).edit.dirty);
}

#[test]
fn an_interrupted_save_leaves_the_last_committed_revision_openable() {
    let tmp = tempfile::tempdir().unwrap();
    // Session 1: a good revision is committed.
    let good_hash = {
        let mut app = env_in(tmp.path(), None);
        open_ridge_road(&mut app);
        let base = baseline(&app);
        let cmds = storm_commands(&base);
        edit_all(&mut app, &cmds[..2]);
        save_as(&mut app, "Good");
        s(&app).edit.state_hash()
    };
    // Session 2: the next save is stopped after its temp file is written.
    {
        let mut app = env_in(tmp.path(), Some(FaultInjector::at(Fault::SaveAfterTemp)));
        open_ridge_road(&mut app);
        let id = RevisionId::new("good").unwrap();
        app.apply_editor(EditorAction::OpenRevision(id));
        let base = baseline(&app);
        let cmds = storm_commands(&base);
        edit_all(&mut app, &cmds[3..4]);
        save_as(&mut app, "Bad");
        assert!(s(&app).edit.st.save_open, "the dialog stays open");
        assert!(!s(&app).edit.st.errors.is_empty(), "the reason is shown beside the label");
        assert!(s(&app).notice.as_ref().is_some_and(|n| n.error), "{:?}", s(&app).notice);
        assert!(s(&app).edit.dirty, "the draft is not lost");
        assert_eq!(s(&app).edit.rows.len(), 1, "nothing new was committed");
    }
    // Session 3 (a restart): the last committed revision opens, exactly.
    let mut app = env_in(tmp.path(), None);
    open_ridge_road(&mut app);
    assert_eq!(s(&app).edit.rows.len(), 1);
    assert_eq!(s(&app).edit.rows[0].label, "Good");
    app.apply_editor(EditorAction::OpenRevision(RevisionId::new("good").unwrap()));
    assert_eq!(s(&app).edit.state_hash(), good_hash);
    assert!(s(&app).notice.as_ref().is_some_and(|n| !n.error), "{:?}", s(&app).notice);
}

#[test]
fn a_save_conflict_is_shown_and_save_as_branch_stores_a_copy() {
    let mut app = env();
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let cmds = storm_commands(&base);
    edit_all(&mut app, &cmds[..1]);
    save_as(&mut app, "One");
    assert!(s(&app).edit.branch.is_none(), "the first save moved HEAD, no conflict");

    // Another line of work from the baseline: its parent is not the head any more.
    app.apply_editor(EditorAction::OpenBaseline);
    edit_all(&mut app, &cmds[1..2]);
    save_as(&mut app, "Two");
    let offer = s(&app).edit.branch.clone().expect("a conflict is offered");
    assert!(offer.message.contains("latest revision"), "{}", offer.message);
    let rows = &s(&app).edit.rows;
    assert_eq!(rows.len(), 2, "the revision itself was stored");
    assert!(rows.iter().find(|r| r.label == "One").unwrap().is_head);
    assert!(!rows.iter().find(|r| r.label == "Two").unwrap().is_head);

    app.apply_host(HostAction::SaveAsBranch);
    assert!(s(&app).edit.branch.is_none());
    let labels: Vec<&str> = s(&app).edit.rows.iter().map(|r| r.label.as_str()).collect();
    assert!(labels.contains(&"Two (branch)"), "{labels:?}");
    assert!(s(&app).edit.rows.iter().find(|r| r.label == "One").unwrap().is_head, "a branch never moves HEAD");
}

#[test]
fn an_unsaved_draft_is_offered_after_a_crash_and_recovered_exactly() {
    let tmp = tempfile::tempdir().unwrap();
    let expected = {
        let mut app = env_in(tmp.path(), None);
        open_ridge_road(&mut app);
        let base = baseline(&app);
        let cmds = storm_commands(&base);
        edit_all(&mut app, &cmds[..3]);
        s(&app).edit.state_hash()
        // The app is dropped without saving: a crash.
    };
    let mut app = env_in(tmp.path(), None);
    open_ridge_road(&mut app);
    let offer = s(&app).edit.recover.clone().expect("the unsaved draft is offered");
    assert_eq!(offer.commands, 3);
    assert!(!s(&app).edit.dirty, "nothing is applied until the user accepts");
    app.apply_host(HostAction::RecoverDraft);
    assert!(s(&app).edit.recover.is_none());
    assert!(s(&app).edit.dirty);
    assert_eq!(s(&app).edit.state_hash(), expected);
    assert_eq!(s(&app).edit.journal.as_ref().map(gor_store::DraftJournal::len), Some(3));

    // A second crash and this time the user refuses.
    drop(app);
    let mut app = env_in(tmp.path(), None);
    open_ridge_road(&mut app);
    assert!(s(&app).edit.recover.is_some());
    app.apply_host(HostAction::DiscardRecoverable);
    drop(app);
    let mut app = env_in(tmp.path(), None);
    open_ridge_road(&mut app);
    assert!(s(&app).edit.recover.is_none(), "a discarded draft is not offered again");
}

#[test]
fn a_duplicated_profile_is_a_new_version_and_the_original_is_untouched() {
    let mut app = env();
    open_ridge_road(&mut app);
    app.apply_host(HostAction::SetMode(Mode::Profiles));
    let original = ProfileId::new("ridge-camera-v1").unwrap();
    let before = s(&app).profiles.registry.latest(&original).unwrap().clone();
    assert_eq!(before.version, 1);

    // Duplicate, then change the copy: speed 6, battery 90, pause until restored.
    let copy = before.profile.duplicate(ProfileId::new("ridge-camera-pause").unwrap(), "Ridge camera (pause)".to_string());
    let mut draft = ProfileDraft::from_profile(&copy);
    draft.cruise_m_per_s = "6".into();
    draft.battery_wh = "90".into();
    draft.on_service_outage = "pause_until_restored".into();
    app.apply_run_action(RunAction::DuplicateProfile { from: original.clone(), new_id: "ridge-camera-pause".into(), new_name: "Ridge camera (pause)".into() });
    assert!(s(&app).profiles.registry.latest(&ProfileId::new("ridge-camera-pause").unwrap()).is_none(), "nothing is stored by Duplicate");
    app.apply_run_action(RunAction::SaveProfileVersion(draft));
    assert!(matches!(s(&app).profiles.feedback, Some(ProfileFeedback::Saved(_))), "{:?}", s(&app).profiles.feedback);
    let saved = s(&app).profiles.registry.latest(&ProfileId::new("ridge-camera-pause").unwrap()).expect("the new profile").clone();
    assert_eq!(saved.version, 1);
    assert_eq!(saved.profile.on_service_outage.key(), "pause_until_restored");

    // The original is exactly what it was.
    let after = s(&app).profiles.registry.latest(&original).unwrap();
    assert_eq!((after.version, &after.hash), (1, &before.hash));

    // An invalid draft is refused with its problems; nothing is stored.
    let mut bad = ProfileDraft::from_profile(&before.profile);
    bad.cruise_m_per_s = "fast".into();
    app.apply_run_action(RunAction::SaveProfileVersion(bad));
    assert!(matches!(s(&app).profiles.feedback, Some(ProfileFeedback::Error(_))), "{:?}", s(&app).profiles.feedback);
    assert_eq!(s(&app).profiles.registry.versions(&original).len(), 1);

    // A change to the original is its next version; the first still resolves by its hash.
    let mut v2 = ProfileDraft::from_profile(&before.profile);
    v2.battery_wh = "100".into();
    app.apply_run_action(RunAction::SaveProfileVersion(v2));
    let reg = &s(&app).profiles.registry;
    assert_eq!(reg.versions(&original).len(), 2);
    assert!(reg.get_by_hash(&before.hash).is_some(), "old runs still resolve their profile");
}

/// The Stage 3 plan of `variant`, compiled for the open revision.
fn compile_stage3(app: &mut AppCore, variant: Stage3Variant) {
    let session = app.session.as_ref().unwrap();
    let plan = stage3_plan(&session.edit.open_world, &session.profiles.registry, variant).unwrap();
    app.apply_host(HostAction::SetMode(Mode::RunSetup));
    app.apply_run_action(RunAction::CompilePlan(plan));
}

fn run_to_the_end(app: &mut AppCore) {
    app.apply(UiAction::SetTicksPerFrame(30), Instant::now());
    app.apply(UiAction::Resume, Instant::now());
    for _ in 0..400 {
        app.advance_frame();
        if s(app).run.as_ref().unwrap().finished() {
            return;
        }
    }
    panic!("the run did not finish: tick {:?}", app.tick());
}

fn digest_line(text: &str) -> String {
    text.lines().find_map(|l| l.strip_prefix("event digest ")).map(|d| d.trim().to_string()).expect("an event digest line")
}

#[test]
fn compile_errors_come_back_beside_their_fields_and_no_run_starts() {
    let mut app = env();
    open_ridge_road(&mut app);
    let session = s(&app);
    let mut plan = stage3_plan(&session.edit.open_world, &session.profiles.registry, Stage3Variant::Baseline).unwrap();
    if let gor_sim::Task::Road { stops, .. } = &mut plan.vehicles[1].task {
        stops.push(gor_core::ids::StopId::new("no-such-stop").unwrap());
    }
    plan.vehicles[0].profile_hash = "0".repeat(64);
    app.apply_host(HostAction::SetMode(Mode::RunSetup));
    app.apply_run_action(RunAction::CompilePlan(plan));
    let fields: Vec<String> = s(&app).setup.plan_errors.iter().map(|e| e.field.clone()).collect();
    assert!(fields.iter().any(|f| f.starts_with("vehicles[0].profile_hash")), "{fields:?}");
    assert!(fields.iter().any(|f| f.starts_with("vehicles[1].task")), "{fields:?}");
    assert!(s(&app).run.is_none(), "nothing runs");
    assert_eq!(s(&app).mode, Mode::RunSetup, "the form stays open");
    app.apply_run_action(RunAction::PlanEdited);
    assert!(s(&app).setup.plan_errors.is_empty(), "errors for the old text are dropped");
}

#[test]
fn a_run_starts_paused_and_ends_with_the_headless_digest_for_baseline_and_after_storm() {
    let mut app = env();
    open_ridge_road(&mut app);
    make_after_storm(&mut app);
    let assets = AssetRoot::discover(None).unwrap();
    for variant in Stage3Variant::ALL {
        match variant {
            Stage3Variant::Baseline => app.apply_editor(EditorAction::OpenBaseline),
            Stage3Variant::AfterStorm => app.apply_editor(EditorAction::OpenRevision(RevisionId::new("after-storm").unwrap())),
        }
        compile_stage3(&mut app, variant);
        assert_eq!(s(&app).mode, Mode::Run);
        // The UI never advances time itself: a new run waits at tick 0.
        for _ in 0..10 {
            assert!(!app.advance_frame());
        }
        assert_eq!(app.tick(), Some(0));
        assert!(s(&app).run.as_ref().unwrap().is_live());

        run_to_the_end(&mut app);
        let run = s(&app).run.as_ref().unwrap();
        let ui_digest = run.data.as_ref().unwrap().record.summary.event_digest.clone();
        assert_eq!(run.cursor.tick, run.final_tick(), "the replay cursor ends on the last tick");

        // `gor-headless run-manifest` on the manifest the UI wrote: the same digest.
        let manifest_path = run.manifest_path.clone().expect("the manifest is written next to the run");
        assert!(manifest_path.is_file());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let opts = RunOptions { no_store: true, ..Default::default() };
        let code = run_manifest(&assets, &app.dir, &manifest_path, &opts, &mut out, &mut err);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        let headless = digest_line(&String::from_utf8(out).unwrap());
        assert_eq!(headless, ui_digest, "{variant:?}: the UI and the headless runner agree");

        // And the engine run straight to the end gives it too.
        let world = run.world.clone();
        let record = runs::execute(world, run.data.as_ref().unwrap().record.manifest.clone()).unwrap();
        assert_eq!(record.summary.event_digest, ui_digest);
    }
}

#[test]
fn a_finished_run_replays_the_recording_and_resets_to_a_live_run() {
    let mut app = env();
    open_ridge_road(&mut app);
    compile_stage3(&mut app, Stage3Variant::Baseline);
    run_to_the_end(&mut app);
    let digest_at_end = s(&app).displayed_snapshot().digest();
    // Seek: the recorded snapshot at the cursor is what every view shows.
    app.apply_run_action(RunAction::SeekTick(100));
    let at_100 = s(&app).displayed_snapshot();
    assert_eq!(at_100.tick, 100);
    let recorded = &s(&app).run.as_ref().unwrap().data.as_ref().unwrap().record.states[100];
    assert_eq!(at_100.digest(), recorded.digest());
    assert_ne!(at_100.digest(), digest_at_end);
    // Replay moves only the cursor.
    app.apply_run_action(RunAction::SetReplay(true));
    app.apply(UiAction::SetTicksPerFrame(10), Instant::now());
    assert!(app.advance_frame());
    assert_eq!(s(&app).run.as_ref().unwrap().cursor.tick, 110);
    assert_eq!(s(&app).run.as_ref().unwrap().tick(), 2_400, "the engine did not move");
    // Reset: a live run again, paused at tick 0.
    app.apply(UiAction::Reset, Instant::now());
    let run = s(&app).run.as_ref().unwrap();
    assert!(run.is_live() && run.tick() == 0);
}

#[test]
fn a_saved_run_opens_for_replay_and_after_storm_blocks_on_seg_041_at_tick_838() {
    let mut app = env();
    open_ridge_road(&mut app);
    make_after_storm(&mut app);
    let mut ids = Vec::new();
    for variant in Stage3Variant::ALL {
        match variant {
            Stage3Variant::Baseline => app.apply_editor(EditorAction::OpenBaseline),
            Stage3Variant::AfterStorm => app.apply_editor(EditorAction::OpenRevision(RevisionId::new("after-storm").unwrap())),
        }
        compile_stage3(&mut app, variant);
        run_to_the_end(&mut app);
        app.apply_run_action(RunAction::SaveRun);
        let id = s(&app).run.as_ref().unwrap().saved_as.clone().expect("saved");
        assert!(app.dir.join("runs").join(id.as_str()).join("manifest.json").is_file());
        ids.push(id);
    }
    assert_eq!(s(&app).saved_runs.len(), 2);

    // Open a stored run for replay.
    app.apply_run_action(RunAction::OpenRun(ids[1].clone()));
    let run = s(&app).run.as_ref().unwrap();
    assert!(!run.is_live() && run.finished());
    assert_eq!(run.revision_label, "After storm");

    // Compare: the baseline against After storm.
    app.apply_host(HostAction::SetMode(Mode::Compare));
    assert_eq!(s(&app).compare.choices.len(), 2);
    app.apply_compare(CompareAction::PickBaseline(ids[0].clone()));
    app.apply_compare(CompareAction::PickVariant(ids[1].clone()));
    let loaded = s(&app).compare.loaded.as_ref().expect("both runs are loaded");
    let causes = gor_ui::compare_ui::cause_rows(&loaded.comparison);
    assert!(!causes.is_empty());
    assert!(causes.iter().any(|c| c.cause.contains("seg-041") && c.cause.contains("838")), "{causes:?}");
    let answers = loaded.answers.text_lines();
    for prefix in ["(a)", "(b)", "(c)"] {
        assert!(answers.iter().any(|l| l.starts_with(prefix)), "{prefix}: {answers:?}");
    }
    // A clicked metric: the evidence's filter and cursor tick.
    app.apply_compare(CompareAction::SelectMetric { vehicle: None, metric: gor_analysis::MetricId::FirstBlocked });
    let ev = s(&app).compare.evidence.as_ref().unwrap();
    assert_eq!(ev.cursor_tick, 838);
    assert_eq!(s(&app).compare.cursor_tick, 838);
    assert_eq!(s(&app).displayed_snapshot().tick, 838, "the canvas shows the recorded snapshot at the cursor");
}

/// Flip one byte of the stored data of the archive entry `name` (a ZIP, found by its headers).
fn flip_stored_byte(bytes: &[u8], name: &str) -> Vec<u8> {
    let u16_at = |p: usize| usize::from(u16::from_le_bytes([bytes[p], bytes[p + 1]]));
    let u32_at = |p: usize| u32::from_le_bytes([bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]]) as usize;
    let mut at = 0;
    while at + 30 <= bytes.len() && bytes[at..at + 4] == [0x50, 0x4b, 0x03, 0x04] {
        let (compressed, name_len, extra_len) = (u32_at(at + 18), u16_at(at + 26), u16_at(at + 28));
        let entry = std::str::from_utf8(&bytes[at + 30..at + 30 + name_len]).unwrap();
        let data = at + 30 + name_len + extra_len;
        if entry == name {
            assert!(compressed > 0);
            let mut out = bytes.to_vec();
            out[data + compressed / 2] ^= 0x01;
            return out;
        }
        at = data + compressed;
    }
    panic!("{name} is not in the archive");
}

#[test]
fn a_bundle_is_exported_imported_and_reproduced_and_a_damaged_copy_names_the_asset() {
    let mut app = env();
    open_ridge_road(&mut app);
    make_after_storm(&mut app);
    let mut ids = Vec::new();
    for variant in Stage3Variant::ALL {
        match variant {
            Stage3Variant::Baseline => app.apply_editor(EditorAction::OpenBaseline),
            Stage3Variant::AfterStorm => app.apply_editor(EditorAction::OpenRevision(RevisionId::new("after-storm").unwrap())),
        }
        compile_stage3(&mut app, variant);
        run_to_the_end(&mut app);
        app.apply_run_action(RunAction::SaveRun);
        ids.push(s(&app).run.as_ref().unwrap().saved_as.clone().unwrap());
    }
    app.apply_host(HostAction::SetMode(Mode::Compare));
    app.apply_compare(CompareAction::PickBaseline(ids[0].clone()));
    app.apply_compare(CompareAction::PickVariant(ids[1].clone()));

    app.apply_compare(CompareAction::ExportBundle { path: "comparison.gorbundle".into() });
    let Some(ExportOutcome::Done(done)) = s(&app).compare.export.clone() else { panic!("{:?}", s(&app).compare.export) };
    assert!(done.bytes > 0 && done.sha256.len() == 64);
    let file = app.dir.join("exports").join("comparison.gorbundle");
    assert_eq!(Path::new(&done.path), file);
    assert_eq!(std::fs::metadata(&file).unwrap().len(), done.bytes);

    app.apply_compare(CompareAction::ImportBundle { path: "comparison.gorbundle".into() });
    assert!(matches!(s(&app).compare.import, Some(ImportOutcome::Imported(_))), "{:?}", s(&app).compare.import);
    app.apply_compare(CompareAction::RerunBundle);
    assert!(matches!(s(&app).compare.rerun, Some(RerunOutcome::Reproduced { .. })), "{:?}", s(&app).compare.rerun);
    app.apply_compare(CompareAction::OpenReport);
    let report = s(&app).compare.report_path.clone().expect("the report path");
    assert!(std::fs::read_to_string(report).unwrap().contains("<html"));

    // A damaged copy: all or nothing, and the failing asset is named.
    let bytes = std::fs::read(&file).unwrap();
    let damaged = app.dir.join("exports").join("damaged.gorbundle");
    std::fs::write(&damaged, flip_stored_byte(&bytes, "report.html")).unwrap();
    app.apply_compare(CompareAction::ImportBundle { path: damaged.display().to_string() });
    let Some(ImportOutcome::Failed(failure)) = s(&app).compare.import.clone() else { panic!("{:?}", s(&app).compare.import) };
    assert_eq!(failure.asset.as_deref(), Some("report.html"), "{}", failure.message);
    assert!(s(&app).compare.imported.is_none(), "no partial run is kept");
    assert!(s(&app).compare.rerun.is_none());
}

#[test]
fn a_missing_profile_folder_is_an_error_panel_and_the_app_stays_up() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("not-a-folder");
    std::fs::write(&file, b"x").unwrap();
    let mut app = AppCore::new(AppConfig { profile_dir: Some(file), ..Default::default() }, factory());
    assert_eq!(app.screen, Screen::Error);
    let panel = app.error.clone().unwrap();
    assert!(panel.title.contains("profile"), "{panel:?}");
    app.apply(UiAction::BackToStart, Instant::now());
    assert_eq!(app.screen, Screen::Start);
    // Browsing still works; saving says why it cannot.
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let cmds = storm_commands(&base);
    edit_all(&mut app, &cmds[..1]);
    save_as(&mut app, "X");
    assert!(s(&app).edit.st.save_open && !s(&app).edit.st.errors.is_empty());
}

#[test]
fn compare_with_parent_diffs_the_recorded_parent_and_lists_unsaved_edits_apart() {
    let mut app = env();
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let commands = storm_commands(&base);
    // baseline -> Rev A (the first two edits) -> Rev A2 (the other three, parent A).
    edit_all(&mut app, &commands[..2]);
    save_as(&mut app, "Rev A");
    edit_all(&mut app, &commands[2..]);
    save_as(&mut app, "Rev A2");
    assert!(!s(&app).edit.dirty, "{:?}", s(&app).notice);
    app.apply_editor(EditorAction::OpenBaseline);
    app.apply_editor(EditorAction::OpenRevision(RevisionId::new("rev-a2").unwrap()));
    assert_eq!(s(&app).edit.open_label.as_deref(), Some("Rev A2"));
    app.apply_editor(EditorAction::CompareWithParent(true));

    let e = &s(&app).edit;
    assert_eq!(e.compare_parent_label(), "Rev A", "the panel is labelled with the parent's label");
    let own = e.parent_changes.as_ref().expect("the parent diff");
    let ids: Vec<String> = own.entities.iter().map(|c| c.entity_id.to_string()).collect();
    assert_eq!(ids.len(), 1, "only A2's own entity change (the debris), not A's tower and house: {ids:?}");
    assert!(ids[0].contains("debris"), "{ids:?}");
    assert_eq!(own.closures.len(), 1, "A2 closed the segment; A did not");
    assert!(own.terrain.is_some(), "A2 raised the gate patch");
    let against_baseline = gor_scenario::diff(&base, &e.open_world);
    assert_eq!(against_baseline.entities.len(), 3, "the whole revision against the baseline is bigger");
    assert!(e.unsaved_changes.is_none(), "nothing is unsaved yet");

    // An unsaved edit appears as its own section and does not alter the revision's own list.
    let tower = base.entities.values().find(|x| x.kind == gor_core::entity::EntityKind::UtilityTower).unwrap().clone();
    let cmd = EditCommand::MoveEntity {
        command_id: gor_core::ids::CommandId::new("cmd-unsaved-yaw").unwrap(),
        entity_id: tower.id.clone(),
        pos: tower.pos,
        yaw_mdeg: Some(45_500),
    };
    // (The storm toppled the first tower; any fixed-position heading edit is a valid unsaved edit.)
    app.apply_editor(EditorAction::Command(cmd));
    let e = &s(&app).edit;
    assert!(e.dirty, "{:?}", e.st.errors);
    assert_eq!(e.parent_changes.as_ref().unwrap().entities.len(), 1);
    assert_eq!(e.unsaved_changes.as_ref().expect("unsaved section").entities.len(), 1);
    // D8: the heading-only edit is described as a rotation, not a move.
    let last = e.history.last().unwrap().summary.clone();
    assert!(last.starts_with("Rotate ") && last.ends_with(" to 45.5 degrees"), "{last}");
    assert!(!last.contains("Move"), "{last}");

    // Opening the revision whose parent is the baseline compares against the baseline.
    app.apply_editor(EditorAction::DiscardDraft);
    app.apply_editor(EditorAction::OpenRevision(RevisionId::new("rev-a").unwrap()));
    let e = &s(&app).edit;
    assert_eq!(e.compare_parent_label(), "Baseline");
    assert_eq!(e.parent_changes.as_ref().unwrap().entities.len(), 2, "A against the baseline: tower and house");
}

#[test]
fn a_heading_edit_that_also_moves_keeps_its_move_summary() {
    let mut app = env();
    open_ridge_road(&mut app);
    let base = baseline(&app);
    let tower = base.entities.values().next().unwrap().clone();
    let moved = gor_core::geom::PointMm::new(tower.pos.x_mm + 1_000, tower.pos.y_mm);
    for (i, (pos, yaw)) in [(tower.pos, Some(10_000)), (moved, Some(20_000)), (moved, None)].into_iter().enumerate() {
        app.apply_editor(EditorAction::Command(EditCommand::MoveEntity {
            command_id: gor_core::ids::CommandId::new(format!("cmd-{}", i + 1)).unwrap(),
            entity_id: tower.id.clone(),
            pos,
            yaw_mdeg: yaw,
        }));
    }
    let lines: Vec<String> = s(&app).edit.history.iter().map(|h| h.summary.clone()).collect();
    assert_eq!(lines.len(), 3, "{lines:?} {:?}", s(&app).edit.st.errors);
    assert!(lines[0].starts_with("Rotate ") && lines[0].ends_with(" to 10 degrees"), "{lines:?}");
    assert!(lines[1].starts_with("Move "), "a heading change with a new position is a move: {lines:?}");
    assert!(lines[2].starts_with("Move "), "{lines:?}");
}

#[test]
fn a_new_run_makes_the_2d_map_follow_the_vehicle() {
    let mut app = env();
    open_ridge_road(&mut app);
    let (registry, world) = (s(&app).profiles.registry.clone(), s(&app).edit.open_world.clone());
    let plan = stage3_plan(&world, &registry, Stage3Variant::Baseline).unwrap();
    assert!(!s(&app).view.follow_vehicle, "edit mode does not follow");
    app.apply_run_action(RunAction::CompilePlan(plan));
    assert_eq!(app.mode(), Some(Mode::Run));
    assert!(s(&app).view.follow_vehicle, "Run follows by default");
}
