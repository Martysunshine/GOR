//! The mode bar of an opened exercise: Edit, Profiles, Run setup, Run, Compare, plus the lines that
//! must never be missed: the unsaved-draft offer, the save-conflict offer and the last message.

use egui::{Button, Panel, RichText, Ui};
use gor_ui::theme;

use crate::app_core::{ExerciseSession, Mode};
use crate::host::HostAction;

/// Draw the bar at the top of `ui`; the screen of the mode gets what is left.
pub fn mode_bar(ui: &mut Ui, s: &ExerciseSession) -> Vec<HostAction> {
    let mut out = Vec::new();
    Panel::top("gor.modebar").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Mode").small().color(theme::TEXT_WEAK));
            for mode in Mode::ALL {
                let r = ui.add(Button::selectable(s.mode == mode, mode.label())).accessible_name(mode.button_name());
                if r.clicked() && s.mode != mode {
                    out.push(HostAction::SetMode(mode));
                }
            }
            if s.mode != Mode::Edit {
                ui.separator();
                let text = RichText::new(format!("Runs use: {}", s.edit.status_text()));
                ui.label(if s.edit.dirty { text.color(theme::WARN) } else { text.color(theme::TEXT_WEAK) });
                if s.edit.dirty {
                    ui.label(RichText::new("(the unsaved edits are not in a run)").small().color(theme::TEXT_WEAK));
                }
            }
        });
        if s.mode == Mode::Edit
            && let Some(offer) = &s.edit.recover
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "An unsaved draft with {} edit{} was found (it continued from {}).",
                        offer.commands,
                        if offer.commands == 1 { "" } else { "s" },
                        offer.parent.as_ref().map_or_else(|| "the baseline".to_string(), ToString::to_string)
                    ))
                    .color(theme::WARN),
                );
                if ui.button("Recover draft").clicked() {
                    out.push(HostAction::RecoverDraft);
                }
                if ui.button("Discard draft").clicked() {
                    out.push(HostAction::DiscardRecoverable);
                }
            });
        }
        if s.mode == Mode::Edit
            && let Some(offer) = &s.edit.branch
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(offer.message.as_str()).color(theme::WARN));
                if ui.button("Save as branch").clicked() {
                    out.push(HostAction::SaveAsBranch);
                }
                if ui.button("Keep as saved").clicked() {
                    out.push(HostAction::DismissBranch);
                }
            });
        }
        if let Some(n) = &s.notice {
            ui.horizontal_wrapped(|ui| {
                ui.label(if n.error { RichText::new(n.text.as_str()).color(theme::ERROR) } else { RichText::new(n.text.as_str()) });
                if ui.small_button("Dismiss message").clicked() {
                    out.push(HostAction::DismissNotice);
                }
            });
        }
    });
    out
}
