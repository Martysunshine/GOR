//! Saved revisions of the open exercise: Open, the immutable Baseline, and
//! which one is open now.

use super::state::PendingOpen;
use super::toolbar::pending_open_row;
use super::{EditorAction, EditorState, EditorView, RevisionRow};
use crate::theme;
use egui::{Button, RichText, Ui};

/// Visible text of the baseline button.
pub const BASELINE_BUTTON: &str = "Open baseline";
/// The note under the list.
pub const BASELINE_NOTE: &str = "The installed baseline is immutable. Saving always creates a new revision.";

/// `"Open After storm"`: accessible name of a row's button.
pub fn open_label(row: &RevisionRow) -> String {
    format!("Open revision {}", row.label)
}

/// The label of a revision's parent, or its ID when the parent is not listed.
fn parent_text(ev: &EditorView, row: &RevisionRow) -> String {
    match &row.parent {
        None => "Baseline".to_string(),
        Some(p) => ev.revisions.iter().find(|r| &r.id == p).map_or_else(|| p.to_string(), |r| r.label.clone()),
    }
}

/// The revisions list. Open emits [`EditorAction::OpenRevision`], "Open
/// baseline" emits [`EditorAction::OpenBaseline`]; with unsaved edits the
/// first click asks for confirmation.
pub fn revisions_panel(ui: &mut Ui, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    let mut out = Vec::new();
    ui.heading("Revisions");
    let baseline_open = ev.current_revision.is_none();
    ui.horizontal_wrapped(|ui| {
        let text = if baseline_open { "Baseline (open)" } else { "Baseline" };
        ui.label(RichText::new(text).strong());
        let b = ui.add_enabled(!baseline_open, Button::new(BASELINE_BUTTON));
        if b.clicked() {
            if ev.dirty {
                st.pending_open = Some(PendingOpen::Baseline);
            } else {
                out.push(EditorAction::OpenBaseline);
            }
        }
    });
    if ev.revisions.is_empty() {
        ui.label(RichText::new("No saved revisions yet.").color(theme::TEXT_WEAK));
    }
    for row in ev.revisions {
        let is_open = ev.current_revision == Some(&row.id);
        ui.horizontal_wrapped(|ui| {
            let mut name = RichText::new(row.label.as_str()).strong();
            if is_open {
                name = name.color(theme::ACCENT);
            }
            ui.label(name);
            if is_open {
                ui.label(RichText::new("(open)").small().color(theme::ACCENT));
            }
            if row.is_head {
                ui.label(RichText::new("(latest)").small().color(theme::TEXT_WEAK));
            }
            ui.label(
                RichText::new(format!(
                    "{} command{}, parent {}",
                    row.command_count,
                    if row.command_count == 1 { "" } else { "s" },
                    parent_text(ev, row)
                ))
                .small()
                .color(theme::TEXT_WEAK),
            );
            let b = ui.add_enabled(!is_open, Button::new("Open")).accessible_name(open_label(row));
            if b.clicked() {
                if ev.dirty {
                    st.pending_open = Some(PendingOpen::Revision(row.id.clone()));
                } else {
                    out.push(EditorAction::OpenRevision(row.id.clone()));
                }
            }
        });
    }
    out.extend(pending_open_row(ui, st));
    ui.label(RichText::new(BASELINE_NOTE).small().color(theme::TEXT_WEAK));
    out
}
