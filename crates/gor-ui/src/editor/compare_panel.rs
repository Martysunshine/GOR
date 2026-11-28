//! "Compare with parent": what was added, changed and removed, with IDs and
//! route distance, a highlight checkbox per entry and a click to centre.

use super::fields::{ChangeLine, change_lines, ref_name};
use super::{EditorAction, EditorState, EditorView};
use crate::theme;
use egui::{Checkbox, RichText, TextEdit, Ui};
use gor_scenario::ChangeKind;

/// Accessible names.
pub const COMPARE_LABEL: &str = "Compare with parent";
pub const SHOW_CHANGED_LABEL: &str = "Show changed objects";
pub const FILTER_LABEL: &str = "Filter changes";

/// `"Highlight debris-1"`.
pub fn highlight_label(line: &ChangeLine) -> String {
    format!("Highlight {}", ref_name(&line.reference))
}

/// `"Jump to debris-1"`.
pub fn jump_label(line: &ChangeLine) -> String {
    format!("Jump to {}", ref_name(&line.reference))
}

fn group_title(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "Added",
        ChangeKind::Changed => "Changed",
        ChangeKind::Removed => "Removed",
    }
}

/// The compare panel. Turning the comparison on emits
/// [`EditorAction::CompareWithParent`]; the list is drawn while it is on.
pub fn compare_panel(ui: &mut Ui, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    let mut out = Vec::new();
    super::glyphs::install(ui.ctx());
    ui.heading("Compare");
    let before = st.compare;
    ui.checkbox(&mut st.compare, COMPARE_LABEL).on_hover_text("List what differs between this draft and the revision it continues.");
    if st.compare != before {
        out.push(EditorAction::CompareWithParent(st.compare));
    }
    if !st.compare {
        return out;
    }
    ui.label(RichText::new(format!("Parent: {}", ev.parent_label)).small().color(theme::TEXT_WEAK));
    ui.checkbox(&mut st.show_highlights, SHOW_CHANGED_LABEL)
        .on_hover_text("Draw the entries ticked below on the map.");
    let lines = change_lines(ev.compare_changes());
    let unsaved = ev.unsaved_changes.map(change_lines).unwrap_or_default();
    if lines.is_empty() && unsaved.is_empty() {
        ui.label(RichText::new("No differences.").color(theme::TEXT_WEAK));
        return out;
    }
    ui.add(TextEdit::singleline(&mut st.change_filter).hint_text("Filter by ID or text").desired_width(f32::INFINITY))
        .accessible_name(FILTER_LABEL);
    let needle = st.change_filter.trim().to_lowercase();
    if lines.is_empty() {
        ui.label(RichText::new(format!("No changes between {} and its parent.", ev.revision_name())).color(theme::TEXT_WEAK));
    }
    change_list(ui, st, &lines, &needle, "", &mut out);
    if !unsaved.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Unsaved changes ({})", unsaved.len())).strong().color(theme::WARN));
        change_list(ui, st, &unsaved, &needle, "Unsaved ", &mut out);
    }
    out
}

/// One list of change lines grouped as added / changed / removed. `scope` prefixes the group
/// titles ("Unsaved Added (2)") so the two lists of the panel cannot be mistaken for each other.
fn change_list(ui: &mut Ui, st: &mut EditorState, lines: &[ChangeLine], needle: &str, scope: &str, out: &mut Vec<EditorAction>) {
    let shown: Vec<&ChangeLine> =
        lines.iter().filter(|l| needle.split_whitespace().all(|w| l.haystack.contains(w))).collect();
    if shown.is_empty() && !lines.is_empty() {
        ui.label(RichText::new("No matching entries.").color(theme::TEXT_WEAK));
    }
    for kind in [ChangeKind::Added, ChangeKind::Changed, ChangeKind::Removed] {
        let group: Vec<&&ChangeLine> = shown.iter().filter(|l| l.kind == kind).collect();
        if group.is_empty() {
            continue;
        }
        ui.label(RichText::new(format!("{scope}{} ({})", group_title(kind), group.len())).strong());
        for line in group {
            ui.horizontal_wrapped(|ui| {
                let mut on = st.highlight.contains(&line.reference);
                let before = on;
                ui.add(Checkbox::without_text(&mut on)).accessible_name(highlight_label(line));
                if on != before {
                    if on {
                        st.highlight.insert(line.reference.clone());
                    } else {
                        st.highlight.remove(&line.reference);
                    }
                }
                let selected = st.selected_change.as_ref() == Some(&line.reference);
                if ui.selectable_label(selected, line.text.as_str()).clicked() {
                    st.selected_change = Some(line.reference.clone());
                    out.push(EditorAction::SelectChange(Some(line.reference.clone())));
                }
                if let Some(um) = line.route_distance_um {
                    let go = ui
                        .small_button("Go")
                        .accessible_name(jump_label(line))
                        .on_hover_text("Jump the map to this distance along the road.");
                    if go.clicked() {
                        out.push(EditorAction::JumpToKm(um / 1_000_000));
                    }
                }
            });
        }
    }
}
