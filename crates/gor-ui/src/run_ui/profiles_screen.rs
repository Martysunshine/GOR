//! The profiles screen: the registry, **Duplicate profile**, and an editor form over a
//! [`ProfileDraft`] with field-level errors, the "unknown" badge and the unsupported-property list.
//!
//! ```text
//! +----------------------------------------------------------------------------+
//! | Indicative simulation ...                                          banner  |
//! +--------------------------+-------------------------------------------------+
//! | Profiles                 | The simulation can only evaluate ... (always)   |
//! |  ridge-camera-v1 [built] | Editing ridge-camera-pause        [unknown]     |
//! |   v1 1a2b3c4d  v2 ...    | Display name   [..............]                 |
//! | [Duplicate profile]      | Speed (m/s)    [6        ]  <error beside it>   |
//! | Saved drafts             | ...                                             |
//! | New profile              | [Validate] [Save version] [Save draft] [Revert] |
//! +--------------------------+-------------------------------------------------+
//! ```
//!
//! Every field is the raw text the author typed (numbers included); the form validates the whole
//! draft every frame with [`ProfileDraft::validate`], so **all** errors are visible at once, each
//! beside its field. Nothing is stored here: **Save version** emits
//! [`RunAction::SaveProfileVersion`] and the host answers through [`ProfilesView::feedback`].

use super::RunAction;
use super::widgets::{combo_row, error_cell, note, text_row};
use crate::banner::{BannerScope, banner};
use crate::format;
use crate::theme;
use egui::{Button, CentralPanel, Grid, Panel, Rangef, RichText, ScrollArea, TextEdit, Ui};
use gor_core::ids::ProfileId;
use gor_core::snapshot::MotionKind;
use gor_profiles::{
    FieldError, MAX_DISPLAY_NAME_CHARS, OutageBehaviour, ProfileDraft, ProfileRegistry, VehicleProfile, VersionRef, builtin_profiles,
};
use std::collections::BTreeSet;

/// The permanent statement of what a profile can and cannot express.
pub const LIMITATION_NOTE: &str = "The simulation can only evaluate the properties on this form. A new vehicle behaviour needs an engine change (and a behavioural test), not just a new profile.";
/// The message beside every unsupported property or value.
pub const UNSUPPORTED_MESSAGE: &str = "the simulation cannot evaluate this; a new behaviour needs an engine change";

/// The host's answer to the last thing the author asked for, shown above the buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileFeedback {
    /// A version was stored: `Saved as v2 (hash 1a2b3c4d5e6f)`.
    Saved(VersionRef),
    /// Something else the host wants to say.
    Info(String),
    /// The host could not do it.
    Error(String),
}

impl ProfileFeedback {
    /// The line shown to the author.
    pub fn text(&self) -> String {
        match self {
            ProfileFeedback::Saved(v) => format!("Saved as v{} (hash {})", v.version, hash12(&v.hash)),
            ProfileFeedback::Info(s) | ProfileFeedback::Error(s) => s.clone(),
        }
    }
}

fn hash12(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

fn hash6(hash: &str) -> &str {
    hash.get(..6).unwrap_or(hash)
}

/// `ridge-camera-v1 v1 (1a2b3c)`: how a profile version is named in combo boxes.
pub fn version_label(profile_id: &ProfileId, version: u32, hash: &str) -> String {
    format!("{profile_id} v{version} ({})", hash6(hash))
}

/// What the host gives the profiles screen each frame (read-only).
#[derive(Clone, Copy, Debug)]
pub struct ProfilesView<'a> {
    pub registry: &'a ProfileRegistry,
    /// Stored drafts by name (possibly "unknown").
    pub drafts: &'a [(String, ProfileDraft)],
    pub feedback: Option<&'a ProfileFeedback>,
}

/// The form for a duplicate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdNameForm {
    pub id: String,
    pub name: String,
}

/// The draft being edited and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorState {
    pub draft: ProfileDraft,
    /// What Revert returns to.
    pub original: ProfileDraft,
    /// The stored version it was opened from, if any.
    pub opened_from: Option<(ProfileId, u32)>,
    /// The name it was loaded from or will be saved under as a draft.
    pub draft_name: String,
    /// The draft as it was when Validate was clicked.
    pub validated: Option<ProfileDraft>,
}

impl EditorState {
    fn new(draft: ProfileDraft, opened_from: Option<(ProfileId, u32)>) -> Self {
        let draft_name = draft.profile_id.trim().to_string();
        Self { original: draft.clone(), draft, opened_from, draft_name, validated: None }
    }
}

/// View state of the profiles screen. Nothing here is canonical.
#[derive(Clone, Debug, Default)]
pub struct ProfilesState {
    /// The profile highlighted in the list (the source of **Duplicate profile**).
    pub selected: Option<ProfileId>,
    pub editor: Option<EditorState>,
    /// The open "Duplicate profile" form.
    pub duplicate: Option<IdNameForm>,
    /// The open "New profile" (blank, unknown) form.
    pub blank: Option<IdNameForm>,
    /// Whether the "Paste profile JSON" box is open.
    pub import_open: bool,
    pub import_text: String,
    pub import_error: Option<String>,
}

impl ProfilesState {
    /// Open version `version` of a stored profile in the editor.
    pub fn open_version(&mut self, registry: &ProfileRegistry, id: &ProfileId, version: u32) {
        if let Some(v) = registry.versions(id).iter().find(|v| v.version == version) {
            self.selected = Some(id.clone());
            self.editor = Some(EditorState::new(ProfileDraft::from_profile(&v.profile), Some((id.clone(), v.version))));
        }
    }

    /// Open a draft (a stored one, or a copy) in the editor.
    pub fn open_draft(&mut self, draft: ProfileDraft) {
        self.editor = Some(EditorState::new(draft, None));
    }
}

/// Which problems a profile ID text has (`None`: it is a valid ID).
pub fn id_problem(text: &str) -> Option<String> {
    ProfileId::new(text.trim()).err().map(|e| e.to_string())
}

fn name_problem(text: &str) -> Option<String> {
    let chars = text.trim().chars().count();
    if chars == 0 {
        Some("must not be empty".to_string())
    } else if chars > MAX_DISPLAY_NAME_CHARS {
        Some(format!("is {chars} characters long; at most {MAX_DISPLAY_NAME_CHARS} are allowed"))
    } else {
        None
    }
}

/// Problems of a duplicate / new-profile form, as (ID errors, name errors).
pub fn form_problems(form: &IdNameForm, registry: &ProfileRegistry) -> (Vec<String>, Vec<String>) {
    let mut id_errors: Vec<String> = id_problem(&form.id).into_iter().collect();
    if id_errors.is_empty()
        && let Ok(id) = ProfileId::new(form.id.trim())
        && !registry.versions(&id).is_empty()
    {
        id_errors.push("a profile with this ID already exists; choose a new ID".to_string());
    }
    (id_errors, name_problem(&form.name).into_iter().collect())
}

const FORM_FIELDS: [&str; 10] = [
    "display_name",
    "motion",
    "cruise_m_per_s",
    "battery_wh",
    "active_draw_w",
    "idle_draw_w",
    "on_service_outage",
    "observation_period_ticks",
    "buffer_limit",
    "provenance",
];

/// The messages of the validation errors for one field.
fn errors_for(errors: &[FieldError], field: &str) -> Vec<String> {
    errors.iter().filter(|e| e.field == field).map(|e| e.message.clone()).collect()
}

/// Names of the numeric characteristics that are blank.
pub fn blank_numeric_fields(d: &ProfileDraft) -> Vec<&'static str> {
    [
        ("cruise_m_per_s", &d.cruise_m_per_s),
        ("battery_wh", &d.battery_wh),
        ("active_draw_w", &d.active_draw_w),
        ("idle_draw_w", &d.idle_draw_w),
        ("observation_period_ticks", &d.observation_period_ticks),
        ("buffer_limit", &d.buffer_limit),
    ]
    .into_iter()
    .filter(|(_, v)| v.trim().is_empty())
    .map(|(n, _)| n)
    .collect()
}

/// The properties and values of a draft the engine cannot evaluate: `(name, value)`.
pub fn unsupported_properties(d: &ProfileDraft) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let motion = d.motion.trim();
    if !motion.is_empty() && !MotionKind::ALL.iter().any(|m| m.key() == motion) {
        out.push(("motion".to_string(), motion.to_string()));
    }
    let behaviour = d.on_service_outage.trim();
    if !behaviour.is_empty() && OutageBehaviour::from_key(behaviour).is_none() {
        out.push(("on_service_outage".to_string(), behaviour.to_string()));
    }
    for (k, v) in &d.extra {
        out.push((k.clone(), v.to_string()));
    }
    out
}

/// Why a draft cannot be run (`None`: it can, provided its content is stored).
pub fn cannot_run_reason(d: &ProfileDraft) -> Option<String> {
    let blank = blank_numeric_fields(d);
    if !blank.is_empty() {
        return Some(format!("Cannot run: unknown characteristics ({} blank). Fill them in to run.", blank.join(", ")));
    }
    d.validate().err().map(|e| format!("Cannot run: {} field problem{} to fix first.", e.len(), if e.len() == 1 { "" } else { "s" }))
}

fn is_builtin(id: &ProfileId) -> bool {
    builtin_profiles().iter().any(|p| &p.profile_id == id)
}

/// The profiles screen. See the module documentation.
pub fn profiles_screen(ui: &mut Ui, view: &ProfilesView<'_>, state: &mut ProfilesState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    Panel::top("gor.profiles.banner").show(ui, |ui| banner(ui, BannerScope::General));
    Panel::left("gor.profiles.list").default_size(330.0).size_range(Rangef::new(240.0, 520.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.profiles.list.scroll").auto_shrink([false, false]).show(ui, |ui| {
            actions.extend(list_panel(ui, view, state));
        });
    });
    CentralPanel::default().show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.profiles.editor.scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Vehicle profile");
            ui.label(RichText::new(LIMITATION_NOTE).color(theme::WARN));
            ui.add_space(6.0);
            actions.extend(editor_panel(ui, view, state));
        });
    });
    if !actions.is_empty() {
        ui.ctx().request_repaint();
    }
    actions
}

fn list_panel(ui: &mut Ui, view: &ProfilesView<'_>, state: &mut ProfilesState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    ui.heading("Profiles");
    let ids: Vec<ProfileId> = view.registry.ids().cloned().collect();
    if ids.is_empty() {
        ui.label(RichText::new("No profiles are stored yet.").color(theme::TEXT_WEAK));
    }
    for id in &ids {
        let versions = view.registry.versions(id);
        let name = versions.last().map(|v| v.profile.display_name.clone()).unwrap_or_default();
        ui.horizontal(|ui| {
            let selected = state.selected.as_ref() == Some(id);
            let r = ui.selectable_label(selected, format!("{id} - {name}")).accessible_name(format!("Edit profile {id}"));
            if r.clicked() {
                if let Some(last) = versions.last() {
                    let n = last.version;
                    state.open_version(view.registry, id, n);
                }
                state.duplicate = None;
            }
            if is_builtin(id) {
                ui.label(RichText::new("built-in").small().color(theme::ACCENT));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for v in versions {
                let text = format!("v{} {}", v.version, format::short_hash(&v.hash));
                let r = ui.small_button(text).accessible_name(format!("Open {id} v{} ({})", v.version, format::short_hash(&v.hash)));
                if r.clicked() {
                    state.open_version(view.registry, id, v.version);
                }
            }
        });
    }
    ui.add_space(4.0);
    let can_duplicate = state.selected.is_some();
    if ui
        .add_enabled(can_duplicate, Button::new("Duplicate profile"))
        .on_disabled_hover_text("Select a profile in the list first.")
        .clicked()
        && let Some(sel) = &state.selected
    {
        let name = view.registry.latest(sel).map(|v| v.profile.display_name.clone()).unwrap_or_default();
        state.blank = None;
        state.duplicate = Some(IdNameForm { id: format!("{sel}-copy"), name: format!("{name} (copy)") });
    }
    if let Some(form) = &mut state.duplicate {
        let (id_err, name_err) = form_problems(form, view.registry);
        let mut create = false;
        let mut cancel = false;
        ui.group(|ui| {
            ui.label(RichText::new("Duplicate profile").strong());
            Grid::new("gor.profiles.dup").num_columns(3).show(ui, |ui| {
                text_row(ui, "New profile ID", &mut form.id, "a-z, 0-9, - _ .", &id_err);
                text_row(ui, "New display name", &mut form.name, "display name", &name_err);
            });
            ui.horizontal(|ui| {
                create = ui.add_enabled(id_err.is_empty() && name_err.is_empty(), Button::new("Create duplicate")).clicked();
                cancel = ui.button("Cancel duplicate").clicked();
            });
        });
        if create && let Some(from) = state.selected.clone() {
            let (new_id, new_name) = (form.id.trim().to_string(), form.name.trim().to_string());
            if let (Some(src), Ok(nid)) = (view.registry.latest(&from), ProfileId::new(new_id.as_str())) {
                let copy = src.profile.duplicate(nid, new_name.clone());
                state.open_draft(ProfileDraft::from_profile(&copy));
                actions.push(RunAction::DuplicateProfile { from, new_id, new_name });
            }
            state.duplicate = None;
        } else if cancel {
            state.duplicate = None;
        }
    }

    ui.add_space(8.0);
    ui.separator();
    ui.heading("Saved drafts");
    if view.drafts.is_empty() {
        ui.label(RichText::new("No saved drafts.").color(theme::TEXT_WEAK));
    }
    for (name, draft) in view.drafts {
        ui.horizontal(|ui| {
            let r = ui.selectable_label(false, format!("{name}  [{}]", draft.label())).accessible_name(format!("Open draft {name}"));
            if r.clicked() {
                let mut editor = EditorState::new(draft.clone(), None);
                editor.draft_name = name.clone();
                state.editor = Some(editor);
                state.selected = None;
            }
            if ui.small_button("Delete").accessible_name(format!("Delete draft {name}")).clicked() {
                actions.push(RunAction::DeleteProfileDraft(name.clone()));
            }
        });
    }

    ui.add_space(8.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.heading("New profile");
    });
    if ui.button("New blank profile").on_hover_text("A source whose characteristics are not known yet: stored as 'unknown'.").clicked() {
        state.duplicate = None;
        state.blank = Some(IdNameForm { id: String::new(), name: String::new() });
    }
    if let Some(form) = &mut state.blank {
        let (id_err, name_err) = form_problems(form, view.registry);
        let mut create = false;
        let mut cancel = false;
        ui.group(|ui| {
            Grid::new("gor.profiles.blank").num_columns(3).show(ui, |ui| {
                text_row(ui, "Blank profile ID", &mut form.id, "a-z, 0-9, - _ .", &id_err);
                text_row(ui, "Blank profile name", &mut form.name, "display name", &name_err);
            });
            ui.horizontal(|ui| {
                create = ui.add_enabled(id_err.is_empty() && name_err.is_empty(), Button::new("Start blank profile")).clicked();
                cancel = ui.button("Cancel new profile").clicked();
            });
        });
        if create {
            let draft = ProfileDraft::new_unknown(form.id.trim(), form.name.trim());
            state.open_draft(draft);
            state.blank = None;
            state.selected = None;
        } else if cancel {
            state.blank = None;
        }
    }

    ui.add_space(8.0);
    if ui.button("Paste profile JSON").clicked() {
        state.import_open = !state.import_open;
    }
    if state.import_open {
        ui.add(
            TextEdit::multiline(&mut state.import_text).desired_rows(6).desired_width(f32::INFINITY).hint_text("{ \"profile_id\": ... }"),
        )
        .accessible_name("Profile JSON");
        if ui.button("Load JSON into editor").clicked() {
            match ProfileDraft::from_json(&state.import_text) {
                Ok(draft) => {
                    state.import_error = None;
                    state.open_draft(draft);
                    state.import_open = false;
                }
                Err(e) => state.import_error = Some(e.to_string()),
            }
        }
        if let Some(e) = &state.import_error {
            ui.label(RichText::new(e.as_str()).small().color(theme::ERROR));
        }
    }
    actions
}

fn editor_panel(ui: &mut Ui, view: &ProfilesView<'_>, state: &mut ProfilesState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let Some(editor) = &mut state.editor else {
        ui.label(RichText::new("Select a profile to edit it, duplicate one, or start a new profile.").color(theme::TEXT_WEAK));
        if let Some(fb) = view.feedback {
            feedback_line(ui, fb);
        }
        return actions;
    };

    let result = editor.draft.validate();
    let errors: Vec<FieldError> = result.as_ref().err().cloned().unwrap_or_default();
    let valid = result.is_ok();
    let stored = result.as_ref().ok().and_then(|p| view.registry.get_by_hash(&p.content_hash()));

    // --- header ---
    ui.horizontal(|ui| {
        let id = editor.draft.profile_id.trim();
        ui.label(RichText::new(format!("Editing {}", if id.is_empty() { "(no ID yet)" } else { id })).heading());
        if ProfileId::new(id).is_ok_and(|p| is_builtin(&p)) {
            ui.label(RichText::new("built-in").small().color(theme::ACCENT));
        }
        if editor.draft.is_unknown() {
            super::widgets::badge(ui, gor_profiles::UNKNOWN_LABEL, theme::WARN)
                .on_hover_text("A numeric characteristic is blank. The draft stays editable but cannot be run.");
        }
        if editor.draft != editor.original && stored.is_none() {
            ui.label(RichText::new("unsaved changes").small().color(theme::TEXT_WEAK));
        }
    });
    match &editor.opened_from {
        Some((id, v)) => note(ui, &format!("Opened from {id} v{v}. Saving stores the next version of {}.", editor.draft.profile_id.trim())),
        None => note(ui, "A new profile: it has no stored version yet."),
    }
    if let Some(p) = stored {
        ui.label(
            RichText::new(format!("This exact content is stored as {} v{} (hash {})", p.profile.profile_id, p.version, hash12(&p.hash)))
                .color(theme::OK),
        );
    }

    // --- the form ---
    let draft = &mut editor.draft;
    Grid::new("gor.profiles.form").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Profile ID");
        ui.label(RichText::new(draft.profile_id.as_str()).monospace());
        error_cell(ui, &errors_for(&errors, "profile_id"));
        ui.end_row();

        text_row(ui, "Display name", &mut draft.display_name, "shown in lists", &errors_for(&errors, "display_name"));

        let motions: Vec<(String, String)> = MotionKind::ALL.iter().map(|m| (m.key().to_string(), m.key().to_string())).collect();
        let current = (!draft.motion.is_empty()).then(|| draft.motion.clone());
        let shown = if draft.motion.trim().is_empty() { "(choose)".to_string() } else { draft.motion.clone() };
        if let Some(m) = combo_row(ui, "gor.profiles.motion", "Motion", &shown, current.as_ref(), &motions, &errors_for(&errors, "motion"))
        {
            draft.motion = m;
        }

        text_row(ui, "Speed (m/s)", &mut draft.cruise_m_per_s, "e.g. 8", &errors_for(&errors, "cruise_m_per_s"));
        text_row(ui, "Battery capacity (Wh)", &mut draft.battery_wh, "e.g. 120", &errors_for(&errors, "battery_wh"));
        text_row(ui, "Active draw (W)", &mut draft.active_draw_w, "e.g. 160", &errors_for(&errors, "active_draw_w"));
        text_row(ui, "Idle draw (W)", &mut draft.idle_draw_w, "e.g. 40", &errors_for(&errors, "idle_draw_w"));

        let behaviours: Vec<(String, String)> = OutageBehaviour::ALL.iter().map(|b| (b.key().to_string(), b.key().to_string())).collect();
        let current = (!draft.on_service_outage.is_empty()).then(|| draft.on_service_outage.clone());
        let shown = if draft.on_service_outage.trim().is_empty() { "(choose)".to_string() } else { draft.on_service_outage.clone() };
        if let Some(b) = combo_row(
            ui,
            "gor.profiles.behaviour",
            "Behaviour on service outage",
            &shown,
            current.as_ref(),
            &behaviours,
            &errors_for(&errors, "on_service_outage"),
        ) {
            draft.on_service_outage = b;
        }

        text_row(
            ui,
            "Observation period (ticks)",
            &mut draft.observation_period_ticks,
            "e.g. 5",
            &errors_for(&errors, "observation_period_ticks"),
        );
        text_row(ui, "Buffer limit (observations)", &mut draft.buffer_limit, "0 to 10000", &errors_for(&errors, "buffer_limit"));
        text_row(ui, "Provenance", &mut draft.provenance, "where the values come from", &errors_for(&errors, "provenance"));
    });
    // Anything validate() found that no form row shows (a bad schema version from pasted JSON).
    let extra_keys: BTreeSet<&String> = draft.extra.keys().collect();
    for e in errors.iter().filter(|e| e.field != "profile_id" && !FORM_FIELDS.contains(&e.field.as_str()) && !extra_keys.contains(&e.field))
    {
        ui.label(RichText::new(format!("{}: {}", e.field, e.message)).small().color(theme::ERROR));
    }

    // --- unsupported properties, shown directly ---
    let unsupported = unsupported_properties(draft);
    if !unsupported.is_empty() {
        ui.add_space(6.0);
        ui.group(|ui| {
            ui.label(RichText::new("Unsupported properties").strong().color(theme::ERROR));
            let mut remove: Option<String> = None;
            for (name, value) in &unsupported {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{name} = {value}")).monospace());
                    ui.label(RichText::new(UNSUPPORTED_MESSAGE).small().color(theme::ERROR));
                    if draft.extra.contains_key(name)
                        && ui.small_button("Remove").accessible_name(format!("Remove property {name}")).clicked()
                    {
                        remove = Some(name.clone());
                    }
                });
            }
            if let Some(name) = remove {
                draft.extra.remove(&name);
            }
        });
    }

    // --- buttons and the reason a draft cannot run ---
    ui.add_space(8.0);
    let mut validate_clicked = false;
    let mut save_version = false;
    let mut save_draft = false;
    let mut revert = false;
    let mut use_in_run = false;
    let run_reason = cannot_run_reason(&editor.draft)
        .or_else(|| stored.is_none().then(|| "Save a version first: a run uses a stored version.".to_string()));
    let draft_name_problem = id_problem(&editor.draft_name);
    ui.horizontal_wrapped(|ui| {
        validate_clicked = ui.button("Validate").on_hover_text("Check every field; all problems are listed beside their fields.").clicked();
        save_version = ui
            .add_enabled(valid && stored.is_none(), Button::new("Save version"))
            .on_disabled_hover_text(if valid { "This exact content is already stored." } else { "Fix the fields marked in red first." })
            .clicked();
        save_draft = ui
            .add_enabled(draft_name_problem.is_none(), Button::new("Save draft"))
            .on_hover_text("Keep this unfinished profile; it can be 'unknown' and is not offered to runs.")
            .on_disabled_hover_text("Give the draft a valid name first.")
            .clicked();
        revert = ui.add_enabled(editor.draft != editor.original, Button::new("Revert")).clicked();
        use_in_run = ui
            .add_enabled(run_reason.is_none(), Button::new("Use in run"))
            .on_disabled_hover_text(run_reason.clone().unwrap_or_default())
            .clicked();
    });
    ui.horizontal(|ui| {
        ui.label("Draft name");
        let r = ui.add(TextEdit::singleline(&mut editor.draft_name).desired_width(180.0)).accessible_name("Draft name");
        let _ = r;
        if let Some(p) = &draft_name_problem {
            ui.label(RichText::new(p.as_str()).small().color(theme::ERROR));
        }
    });
    if validate_clicked {
        editor.validated = Some(editor.draft.clone());
    }
    let validated_now = editor.validated.as_ref() == Some(&editor.draft);
    let status = match (&result, validated_now) {
        (Ok(_), true) => RichText::new(format!("{} Validation passed: no problems.", theme::CHECK_MARK)).color(theme::OK),
        (Err(e), true) => {
            RichText::new(format!("Validation failed: {} problem{}.", e.len(), if e.len() == 1 { "" } else { "s" })).color(theme::ERROR)
        }
        (Ok(_), false) => RichText::new("Not validated yet. Click Validate.").color(theme::TEXT_WEAK),
        (Err(e), false) => RichText::new(format!("{} problem{} to fix.", e.len(), if e.len() == 1 { "" } else { "s" })).color(theme::WARN),
    };
    ui.label(status);
    if let Some(reason) = &run_reason {
        ui.label(RichText::new(reason.as_str()).color(theme::WARN));
    }
    if let Some(fb) = view.feedback {
        feedback_line(ui, fb);
    }

    if save_version {
        actions.push(RunAction::SaveProfileVersion(editor.draft.clone()));
    }
    if save_draft {
        actions.push(RunAction::SaveProfileDraft { name: editor.draft_name.trim().to_string(), draft: editor.draft.clone() });
    }
    if revert {
        editor.draft = editor.original.clone();
    }
    if use_in_run && let Ok(p) = &result {
        actions.push(RunAction::UseProfileInRun(p.profile_id.clone()));
    }
    actions
}

fn feedback_line(ui: &mut Ui, fb: &ProfileFeedback) {
    let color = match fb {
        ProfileFeedback::Saved(_) => theme::OK,
        ProfileFeedback::Info(_) => theme::TEXT,
        ProfileFeedback::Error(_) => theme::ERROR,
    };
    ui.label(RichText::new(fb.text()).color(color));
}

/// The profile versions a run may use, in registry order: only those that validate (an unrunnable
/// stored version is never offered). `motion` restricts to one motion kind.
pub fn runnable_versions(registry: &ProfileRegistry, motion: Option<MotionKind>) -> Vec<(VersionRef, VehicleProfile)> {
    let mut out = Vec::new();
    for id in registry.ids() {
        for v in registry.versions(id) {
            if v.profile.validate().is_ok() && motion.is_none_or(|m| m == v.profile.motion) {
                out.push((v.version_ref(), v.profile.clone()));
            }
        }
    }
    out
}
