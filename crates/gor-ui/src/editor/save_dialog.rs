//! The save dialog: the change summary first, then the label, then Save.

use super::fields::{change_lines, errors_beside};
use super::{EditorAction, EditorState, EditorView};
use crate::theme;
use egui::{Button, Context, Key, RichText, TextEdit, Window};
use gor_scenario::{ChangeKind, FieldError};

/// Window title.
pub const TITLE: &str = "Save as new revision";
/// Accessible name of the label field.
pub const LABEL_FIELD: &str = "Revision label";
pub const SAVE_BUTTON: &str = "Save";
pub const CANCEL_BUTTON: &str = "Cancel";
/// Longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 80;

/// The label to save, trimmed, or the error to show beside the field.
pub fn validate_label(text: &str) -> Result<String, FieldError> {
    let label = text.trim();
    let n = label.chars().count();
    if (1..=MAX_LABEL_CHARS).contains(&n) {
        Ok(label.to_string())
    } else if n == 0 {
        Err(FieldError::new("label", "a revision needs a label (1 to 80 characters)"))
    } else {
        Err(FieldError::new("label", format!("is {n} characters long; the limit is {MAX_LABEL_CHARS}")))
    }
}

/// Show the dialog while [`EditorState::save_open`] is set. Save emits
/// [`EditorAction::SaveRevision`] (only with a valid label) and closes it;
/// Cancel closes it. The change summary lines are shown verbatim.
pub fn save_dialog(ctx: &Context, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    let mut out = Vec::new();
    if !st.save_open {
        return out;
    }
    super::glyphs::install(ctx);
    let mut open = true;
    let mut close = false;
    Window::new(TITLE).open(&mut open).collapsible(false).resizable(true).default_width(460.0).show(ctx, |ui| {
        ui.label(RichText::new("Changes since the baseline").strong());
        for line in ev.changes.summary_lines() {
            ui.label(line);
        }
        let lines = change_lines(ev.changes);
        if !lines.is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("gor.editor.save.details").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                for kind in [ChangeKind::Added, ChangeKind::Changed, ChangeKind::Removed] {
                    let group: Vec<_> = lines.iter().filter(|l| l.kind == kind).collect();
                    if group.is_empty() {
                        continue;
                    }
                    ui.label(RichText::new(match kind {
                        ChangeKind::Added => "Added",
                        ChangeKind::Changed => "Changed",
                        ChangeKind::Removed => "Removed",
                    }).small().color(theme::TEXT_WEAK));
                    for l in group {
                        ui.label(format!("  {}", l.text));
                    }
                }
            });
        }
        ui.separator();
        ui.label(RichText::new(format!("Continues: {}", ev.revision_name())).small().color(theme::TEXT_WEAK));
        let mut submit = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Label");
            let r = ui
                .add(TextEdit::singleline(&mut st.save_label).hint_text("e.g. After storm").desired_width(240.0))
                .accessible_name(LABEL_FIELD);
            submit = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.label(RichText::new(format!("{}/{MAX_LABEL_CHARS}", st.save_label.trim().chars().count())).small().color(theme::TEXT_WEAK));
            errors_beside(ui, st, &["label"]);
        });
        ui.label(RichText::new("The baseline never changes. Saving creates a new revision.").small().color(theme::TEXT_WEAK));
        ui.horizontal(|ui| {
            if ui.add(Button::new(SAVE_BUTTON)).clicked() || submit {
                match validate_label(&st.save_label) {
                    Ok(label) => {
                        st.errors.retain(|e| e.field != "label");
                        out.push(EditorAction::SaveRevision { label });
                        close = true;
                    }
                    Err(e) => {
                        st.errors.retain(|e| e.field != "label");
                        st.errors.push(e);
                    }
                }
            }
            if ui.button(CANCEL_BUTTON).clicked() {
                st.errors.retain(|e| e.field != "label");
                close = true;
            }
        });
    });
    if !open || close {
        st.save_open = false;
    }
    out
}
