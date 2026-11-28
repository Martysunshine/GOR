//! Tests of the profiles screen, driven headlessly through emitted actions.

use super::RunAction;
use super::profiles_screen::*;
use super::testkit;
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gor_core::INDICATIVE_LABEL;
use gor_core::ids::ProfileId;
use gor_profiles::{ProfileDraft, ProfileRegistry, builtin_profiles};

struct S {
    registry: ProfileRegistry,
    drafts: Vec<(String, ProfileDraft)>,
    feedback: Option<ProfileFeedback>,
    state: ProfilesState,
    actions: Vec<RunAction>,
}

impl S {
    fn new() -> Self {
        Self {
            registry: ProfileRegistry::with_builtins(),
            drafts: Vec::new(),
            feedback: None,
            state: ProfilesState::default(),
            actions: Vec::new(),
        }
    }
}

fn harness(s: S) -> Harness<'static, S> {
    testkit::builder(vec2(1600.0, 900.0)).build_ui_state(
        |ui, s: &mut S| {
            let view = ProfilesView { registry: &s.registry, drafts: &s.drafts, feedback: s.feedback.as_ref() };
            let a = profiles_screen(ui, &view, &mut s.state);
            s.actions.extend(a);
        },
        s,
    )
}

fn set_text(h: &mut Harness<'static, S>, label: &str, text: &str) {
    h.get_by_label(label).set_text_value_accesskit(text);
    h.run();
}

fn choose(h: &mut Harness<'static, S>, combo: &str, item: &str) {
    h.get_by_label(combo).click();
    h.run();
    h.get_by_label(item).click();
    h.run();
}

/// `error` is drawn to the right of `field`, on the same row.
#[track_caller]
fn assert_beside(h: &Harness<'static, S>, field: &str, error: &str) {
    let f = h.get_by_label(field).rect();
    let e = h.get_by_label_contains(error).rect();
    assert!(e.min.x >= f.max.x - 1.0, "error '{error}' ({e:?}) must be right of field '{field}' ({f:?})");
    assert!((e.center().y - f.center().y).abs() <= 16.0, "error '{error}' ({e:?}) must be on the row of '{field}' ({f:?})");
}

fn open_camera(h: &mut Harness<'static, S>) {
    h.get_by_label("Edit profile ridge-camera-v1").click();
    h.run();
}

#[test]
fn renders_three_frames_without_actions_and_lists_the_registry() {
    let mut h = harness(S::new());
    h.run_steps(3);
    assert!(h.state().actions.is_empty(), "{:?}", h.state().actions);
    h.get_by_label(INDICATIVE_LABEL);
    h.get_by_label("Edit profile ridge-camera-v1");
    h.get_by_label("Edit profile valley-rover-v1");
    assert_eq!(h.query_all_by_label("built-in").count(), 2, "both shipped profiles are flagged");
    for p in builtin_profiles() {
        let hash = p.content_hash();
        let short = crate::format::short_hash(&hash).to_string();
        h.get_by_label(&format!("Open {} v1 ({short})", p.profile_id));
    }
}

#[test]
fn the_limitation_note_is_always_visible() {
    let mut h = harness(S::new());
    h.get_by_label(LIMITATION_NOTE);
    open_camera(&mut h);
    h.get_by_label(LIMITATION_NOTE);
    assert!(LIMITATION_NOTE.contains("engine change"));
}

#[test]
fn opening_a_profile_fills_one_labelled_field_per_property() {
    let mut h = harness(S::new());
    open_camera(&mut h);
    assert_eq!(h.get_by_label("Display name").value().as_deref(), Some("Ridge camera inspector"));
    assert_eq!(h.get_by_label("Speed (m/s)").value().as_deref(), Some("8"));
    assert_eq!(h.get_by_label("Battery capacity (Wh)").value().as_deref(), Some("120"));
    assert_eq!(h.get_by_label("Active draw (W)").value().as_deref(), Some("160"));
    assert_eq!(h.get_by_label("Idle draw (W)").value().as_deref(), Some("40"));
    assert_eq!(h.get_by_label("Observation period (ticks)").value().as_deref(), Some("5"));
    assert_eq!(h.get_by_label("Buffer limit (observations)").value().as_deref(), Some("20"));
    assert_eq!(h.get_by_label("Provenance").value().as_deref(), Some("fictional exercise values"));
    h.get_by_label("Motion");
    h.get_by_label("Behaviour on service outage");
    assert!(h.query_by_label("unknown").is_none(), "a complete draft is not 'unknown'");
    // The opened version is already stored, so there is nothing new to save.
    assert!(h.get_by_label("Save version").accesskit_node().is_disabled());
    assert!(h.state().actions.is_empty());
}

#[test]
fn duplicate_asks_for_a_valid_new_id_and_name_and_emits_duplicate_profile() {
    let mut h = harness(S::new());
    assert!(h.get_by_label("Duplicate profile").accesskit_node().is_disabled(), "nothing selected yet");
    open_camera(&mut h);
    h.get_by_label("Duplicate profile").click();
    h.run();
    assert_eq!(h.get_by_label("New profile ID").value().as_deref(), Some("ridge-camera-v1-copy"));

    set_text(&mut h, "New profile ID", "Bad ID!");
    h.get_by_label_contains("may only contain a-z");
    assert!(h.get_by_label("Create duplicate").accesskit_node().is_disabled());

    set_text(&mut h, "New profile ID", "ridge-camera-v1");
    h.get_by_label_contains("already exists");
    assert!(h.get_by_label("Create duplicate").accesskit_node().is_disabled());

    set_text(&mut h, "New profile ID", "ridge-camera-pause");
    set_text(&mut h, "New display name", "");
    h.get_by_label("must not be empty");
    assert!(h.get_by_label("Create duplicate").accesskit_node().is_disabled());
    set_text(&mut h, "New display name", "Ridge camera (pause)");
    assert!(h.state().actions.is_empty(), "typing emits nothing");

    h.get_by_label("Create duplicate").click();
    h.run();
    assert_eq!(
        h.state().actions,
        vec![RunAction::DuplicateProfile {
            from: ProfileId::new("ridge-camera-v1").unwrap(),
            new_id: "ridge-camera-pause".into(),
            new_name: "Ridge camera (pause)".into()
        }]
    );
    // The editor now holds the copy; it is not stored until Save version.
    let editor = h.state().state.editor.clone().expect("the editor opened on the copy");
    assert_eq!(editor.draft.profile_id, "ridge-camera-pause");
    assert_eq!(editor.draft.display_name, "Ridge camera (pause)");
    assert_eq!(editor.draft.cruise_m_per_s, "8");
    assert!(h.state().registry.latest(&ProfileId::new("ridge-camera-pause").unwrap()).is_none());
    h.get_by_label("Editing ridge-camera-pause");
    assert!(!h.get_by_label("Save version").accesskit_node().is_disabled(), "a copy is new content under a new ID");
}

#[test]
fn field_level_errors_sit_beside_their_fields_all_at_once() {
    let mut h = harness(S::new());
    open_camera(&mut h);
    set_text(&mut h, "Battery capacity (Wh)", "");
    set_text(&mut h, "Speed (m/s)", "-3");
    set_text(&mut h, "Observation period (ticks)", "abc");
    set_text(&mut h, "Buffer limit (observations)", "20000");
    // The behaviour value comes from a pasted/imported profile: not one the engine supports.
    h.state_mut().state.editor.as_mut().unwrap().draft.on_service_outage = "hover".into();
    h.run();

    h.get_by_label("unknown"); // the badge
    assert_beside(&h, "Battery capacity (Wh)", "is unknown (blank)");
    assert_beside(&h, "Speed (m/s)", "cruise speed must be greater than 0 m/s");
    assert_beside(&h, "Observation period (ticks)", "'abc' is not a whole number");
    assert_beside(&h, "Buffer limit (observations)", "from 0 to 10000");
    assert_beside(&h, "Behaviour on service outage", "'hover' is not a supported outage behaviour");

    // The draft stays editable and Save is not offered; the reason a run is refused is visible.
    assert!(h.get_by_label("Save version").accesskit_node().is_disabled());
    assert!(h.get_by_label("Use in run").accesskit_node().is_disabled());
    h.get_by_label_contains("Cannot run: unknown characteristics (battery_wh blank)");
    assert!(h.state().actions.is_empty());

    // Fixing every field makes it valid again.
    set_text(&mut h, "Battery capacity (Wh)", "100");
    set_text(&mut h, "Speed (m/s)", "5");
    set_text(&mut h, "Observation period (ticks)", "5");
    set_text(&mut h, "Buffer limit (observations)", "20");
    choose(&mut h, "Behaviour on service outage", "pause_until_restored");
    assert!(h.query_by_label("unknown").is_none());
    assert!(!h.get_by_label("Save version").accesskit_node().is_disabled());
}

#[test]
fn a_blank_new_profile_is_unknown_editable_and_cannot_run() {
    let mut h = harness(S::new());
    h.get_by_label("New blank profile").click();
    h.run();
    assert!(h.get_by_label("Start blank profile").accesskit_node().is_disabled(), "an ID is needed first");
    set_text(&mut h, "Blank profile ID", "survey-drone");
    set_text(&mut h, "Blank profile name", "Survey drone");
    h.get_by_label("Start blank profile").click();
    h.run();
    h.get_by_label("Editing survey-drone");
    h.get_by_label("unknown");
    assert!(h.get_by_label("Use in run").accesskit_node().is_disabled());
    assert!(h.get_by_label("Save version").accesskit_node().is_disabled());
    h.get_by_label_contains("Cannot run: unknown characteristics");
    // Still editable: fill one number in.
    set_text(&mut h, "Speed (m/s)", "7");
    assert_eq!(h.state().state.editor.as_ref().unwrap().draft.cruise_m_per_s, "7");
    // An unknown draft can be kept as a draft.
    h.get_by_label("Save draft").click();
    h.run();
    match h.state().actions.as_slice() {
        [RunAction::SaveProfileDraft { name, draft }] => {
            assert_eq!(name, "survey-drone");
            assert!(draft.is_unknown());
            assert_eq!(draft.label(), "unknown");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn saved_drafts_are_listed_with_their_label_opened_and_deleted() {
    let mut s = S::new();
    s.drafts.push(("survey-drone".into(), ProfileDraft::new_unknown("survey-drone", "Survey drone")));
    let mut h = harness(s);
    h.get_by_label("Open draft survey-drone").click();
    h.run();
    h.get_by_label("Editing survey-drone");
    h.get_by_label("unknown");
    h.get_by_label("Delete draft survey-drone").click();
    h.run();
    assert_eq!(h.state().actions, vec![RunAction::DeleteProfileDraft("survey-drone".into())]);
}

#[test]
fn unsupported_properties_are_listed_with_the_engine_change_message() {
    let json = r#"{
      "schema_version": 1, "profile_id": "hover-drone", "display_name": "Hover drone",
      "motion": "hover", "cruise_m_per_s": 8, "battery_wh": 120, "active_draw_w": 160, "idle_draw_w": 40,
      "on_service_outage": "buffer_observations", "observation_period_ticks": 5, "buffer_limit": 20,
      "provenance": "fictional exercise values", "max_altitude_m": 120
    }"#;
    let mut h = harness(S::new());
    h.get_by_label("Paste profile JSON").click();
    h.run();
    h.state_mut().state.import_text = json.to_string();
    h.run();
    h.get_by_label("Load JSON into editor").click();
    h.run();
    h.get_by_label("Unsupported properties");
    h.get_by_label("max_altitude_m = 120");
    h.get_by_label("motion = hover");
    assert_eq!(h.query_all_by_label(UNSUPPORTED_MESSAGE).count(), 2, "one message per unsupported property");
    assert_eq!(UNSUPPORTED_MESSAGE, "the simulation cannot evaluate this; a new behaviour needs an engine change");
    assert!(h.get_by_label("Save version").accesskit_node().is_disabled());
    // Removing the extra property clears its row; the unsupported motion remains until changed.
    h.get_by_label("Remove property max_altitude_m").click();
    h.run();
    assert!(h.query_by_label("max_altitude_m = 120").is_none());
    h.get_by_label("motion = hover");
    choose(&mut h, "Motion", "aerial_waypoints");
    assert!(h.query_by_label("Unsupported properties").is_none());
    assert!(!h.get_by_label("Save version").accesskit_node().is_disabled());
}

#[test]
fn bad_json_is_reported_not_loaded() {
    let mut h = harness(S::new());
    h.get_by_label("Paste profile JSON").click();
    h.run();
    h.state_mut().state.import_text = "{ not json".into();
    h.get_by_label("Load JSON into editor").click();
    h.run();
    h.get_by_label_contains("not readable JSON");
    assert!(h.state().state.editor.is_none());
}

#[test]
fn validate_reports_and_save_version_emits_the_draft_only_when_valid() {
    let mut h = harness(S::new());
    open_camera(&mut h);
    set_text(&mut h, "Speed (m/s)", "6");
    h.get_by_label("Not validated yet. Click Validate.");
    h.get_by_label("Validate").click();
    h.run();
    h.get_by_label_contains("Validation passed: no problems.");
    // Editing again invalidates the validation notice.
    set_text(&mut h, "Speed (m/s)", "0");
    h.get_by_label("1 problem to fix.");
    h.get_by_label("Validate").click();
    h.run();
    h.get_by_label("Validation failed: 1 problem.");
    h.get_by_label("Save version").click();
    h.run();
    assert!(h.state().actions.is_empty(), "a disabled Save emits nothing");

    set_text(&mut h, "Speed (m/s)", "6");
    h.get_by_label("Save version").click();
    h.run();
    let expected = ProfileDraft { cruise_m_per_s: "6".into(), ..ProfileDraft::from_profile(&builtin_profiles()[0]) };
    assert_eq!(h.state().actions, vec![RunAction::SaveProfileVersion(expected.clone())]);

    // The host stores it and answers; the screen shows the answer and the content as stored.
    let version = h.state_mut().registry.add(expected.validate().unwrap());
    assert_eq!(version.version, 2, "a new version; v1 is untouched");
    h.state_mut().feedback = Some(ProfileFeedback::Saved(version.clone()));
    h.run();
    h.get_by_label(&format!("Saved as v2 (hash {})", &version.hash[..12]));
    h.get_by_label_contains("This exact content is stored as ridge-camera-v1 v2");
    assert!(h.get_by_label("Save version").accesskit_node().is_disabled(), "already stored");
    assert!(!h.get_by_label("Use in run").accesskit_node().is_disabled());
    h.state_mut().actions.clear();
    h.get_by_label("Use in run").click();
    h.run();
    assert_eq!(h.state().actions, vec![RunAction::UseProfileInRun(ProfileId::new("ridge-camera-v1").unwrap())]);
}

#[test]
fn revert_restores_the_opened_draft() {
    let mut h = harness(S::new());
    open_camera(&mut h);
    assert!(h.get_by_label("Revert").accesskit_node().is_disabled());
    set_text(&mut h, "Speed (m/s)", "99");
    h.get_by_label("unsaved changes");
    h.get_by_label("Revert").click();
    h.run();
    assert_eq!(h.get_by_label("Speed (m/s)").value().as_deref(), Some("8"));
    assert!(h.state().actions.is_empty());
}

#[test]
fn version_labels_and_runnable_versions_follow_the_registry() {
    let id = ProfileId::new("ridge-camera-v1").unwrap();
    assert_eq!(version_label(&id, 2, "1a2b3c4d5e6f"), "ridge-camera-v1 v2 (1a2b3c)");
    let mut registry = ProfileRegistry::with_builtins();
    let mut broken = builtin_profiles()[0].clone();
    broken.cruise_mm_per_s = 0; // stored without judgement by `add`, but it cannot run
    registry.add(broken);
    let all = runnable_versions(&registry, None);
    assert_eq!(all.len(), 2, "the invalid stored version is not offered");
    let ground = runnable_versions(&registry, Some(gor_core::snapshot::MotionKind::GroundRoad));
    assert_eq!(ground.len(), 1);
    assert_eq!(ground[0].0.profile_id.as_str(), "valley-rover-v1");
}
