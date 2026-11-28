//! What the mode bar (and a test) can ask of the host besides the screens' own actions.

use crate::app_core::{AppCore, Mode, Screen};

/// One request of the mode bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    /// Show another mode of the opened exercise.
    SetMode(Mode),
    /// Reopen the unsaved draft that was found at start-up.
    RecoverDraft,
    /// Delete the unsaved draft that was found at start-up.
    DiscardRecoverable,
    /// After a save conflict: store a copy of the revision as a branch.
    SaveAsBranch,
    /// Forget the branch offer.
    DismissBranch,
    /// Clear the message line.
    DismissNotice,
}

impl AppCore {
    /// Apply one request of the mode bar.
    pub fn apply_host(&mut self, action: HostAction) {
        if self.screen != Screen::Exercise {
            return;
        }
        match action {
            HostAction::SetMode(mode) => {
                let store = self.store.as_ref().map_err(String::as_str);
                let Some(s) = self.session.as_mut() else { return };
                if s.mode == mode {
                    return;
                }
                if mode == Mode::Compare {
                    s.compare.back_to = Some(s.mode);
                    crate::compare_mode::enter(s, store);
                }
                if matches!(mode, Mode::Profiles | Mode::RunSetup) {
                    crate::profile_mode::reload(s, store);
                }
                if mode == Mode::Run
                    && let Ok(st) = store
                {
                    s.saved_runs = crate::run_mode::saved_run_entries(st);
                }
                s.set_mode(mode);
            }
            HostAction::RecoverDraft => self.recover_draft(),
            HostAction::DiscardRecoverable => self.discard_recoverable_draft(),
            HostAction::SaveAsBranch => self.save_as_branch(),
            HostAction::DismissBranch => {
                if let Some(s) = self.session.as_mut() {
                    s.edit.branch = None;
                }
            }
            HostAction::DismissNotice => {
                if let Some(s) = self.session.as_mut() {
                    s.notice = None;
                }
            }
        }
    }
}
