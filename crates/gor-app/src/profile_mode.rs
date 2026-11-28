//! Profiles mode (Stage 3): the host side of `gor_ui::run_ui::profiles_screen`.
//!
//! The registry is the store's: every stored version of every profile, in version order, so a run
//! that names an old profile hash still resolves. Nothing is stored until **Save version**; saving
//! validates again, stores the next immutable version and answers through
//! [`ProfileFeedback::Saved`]. A duplicate only opens an editor on the copy.

use gor_profiles::{ProfileDraft, ProfileRegistry};
use gor_store::Store;
use gor_ui::run_ui::{ProfileFeedback, ProfilesState, RunAction};

use crate::app_core::{AppCore, ExerciseSession, Mode, Notice};

/// Everything Profiles mode keeps.
#[derive(Default)]
pub struct ProfilesSession {
    pub state: ProfilesState,
    /// Every stored version (and nothing else): what runs may use.
    pub registry: ProfileRegistry,
    /// Saved drafts by name.
    pub drafts: Vec<(String, ProfileDraft)>,
    pub feedback: Option<ProfileFeedback>,
}

fn store_text(e: &gor_store::StoreError) -> String {
    gor_cli::home::store_message(e)
}

/// Re-read the registry and the saved drafts from the store.
pub fn reload(s: &mut ExerciseSession, store: Result<&Store, &str>) {
    let Ok(store) = store else { return };
    match store.registry() {
        Ok(r) => s.profiles.registry = r,
        Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
    }
    let mut drafts = Vec::new();
    match store.list_profile_ids() {
        Ok(ids) => {
            for id in ids {
                let Ok(names) = store.list_profile_drafts(id.as_str()) else { continue };
                for name in names {
                    match store.load_profile_draft(id.as_str(), &name) {
                        Ok(d) => drafts.push((name, d)),
                        Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
                    }
                }
            }
        }
        Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
    }
    s.profiles.drafts = drafts;
}

/// Apply a profile action. `RunAction`s of the run screens are handled in [`crate::run_mode`].
pub fn handle(s: &mut ExerciseSession, store: Result<&Store, &str>, action: &RunAction) {
    let Ok(st) = store else {
        if let Err(why) = store {
            s.profiles.feedback = Some(ProfileFeedback::Error(format!("The profile folder is not open: {why}")));
        }
        return;
    };
    match action {
        RunAction::SaveProfileVersion(draft) => match draft.validate() {
            Ok(profile) => match st.save_profile_version(&profile) {
                Ok(version) => {
                    reload(s, Ok(st));
                    s.profiles.feedback = Some(ProfileFeedback::Saved(version));
                }
                Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
            },
            Err(errors) => {
                let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
                s.profiles.feedback = Some(ProfileFeedback::Error(format!("Nothing was saved: {}", lines.join("; "))));
            }
        },
        RunAction::DuplicateProfile { .. } => {
            // The screen already opened the editor on the copy; nothing is stored until Save version.
        }
        RunAction::SaveProfileDraft { name, draft } => match st.save_profile_draft(draft.profile_id.trim(), name, draft) {
            Ok(_) => {
                reload(s, Ok(st));
                s.profiles.feedback = Some(ProfileFeedback::Info(format!("Saved draft '{name}'")));
            }
            Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
        },
        RunAction::DeleteProfileDraft(name) => {
            let owner = s.profiles.drafts.iter().find(|(n, _)| n == name).map(|(_, d)| d.profile_id.trim().to_string());
            match owner {
                Some(profile) => match st.delete_profile_draft(&profile, name) {
                    Ok(()) => {
                        reload(s, Ok(st));
                        s.profiles.feedback = Some(ProfileFeedback::Info(format!("Deleted draft '{name}'")));
                    }
                    Err(e) => s.profiles.feedback = Some(ProfileFeedback::Error(store_text(&e))),
                },
                None => s.profiles.feedback = Some(ProfileFeedback::Error(format!("There is no saved draft '{name}'"))),
            }
        }
        RunAction::UseProfileInRun(id) => {
            // Take the saved profile into run setup: the first vehicle of its motion that has no
            // profile yet gets its latest version.
            if let Some(version) = s.profiles.registry.latest(id) {
                let hash = version.hash.clone();
                let motion = version.profile.motion;
                if let Some(v) = s.setup.state.vehicles.iter_mut().find(|v| v.motion == motion && v.profile_hash.is_none()) {
                    v.profile_hash = Some(hash);
                }
                s.set_mode(Mode::RunSetup);
                s.notice = Some(Notice::info(format!("Run setup: {id} is available in the profile list of its vehicles")));
            }
        }
        _ => {}
    }
}

impl AppCore {
    /// Apply an action of the profiles screen.
    pub fn apply_profile_action(&mut self, action: &RunAction) {
        let store = self.store.as_ref().map_err(String::as_str);
        if let Some(s) = self.session.as_mut() {
            handle(s, store, action);
        }
    }
}
