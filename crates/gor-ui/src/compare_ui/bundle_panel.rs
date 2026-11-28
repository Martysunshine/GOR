//! Export, import and rerun of a portable evidence bundle.
//!
//! The word "Reproduced" appears **only** for a rerun that reproduced the recording. A successful
//! import is labelled "Checksums verified (not yet reproduced)".

use super::state::{CompareAction, CompareUiState};
use super::views::{BundleView, ExportOutcome, ImportOutcome, ImportSummary, RerunOutcome};
use crate::theme;
use egui::{Button, Label, RichText, TextEdit, Ui};

/// The only place the word "Reproduced" is shown (a rerun that matched the recording).
pub const REPRODUCED_LABEL: &str = "Reproduced";
/// What a successful import says.
pub const CHECKSUMS_ONLY_LABEL: &str = "Checksums verified (not yet reproduced)";
/// What a failed import says: nothing was loaded (all or nothing).
pub const NO_RUN_LOADED: &str = "No run was loaded";
/// Why a rerun is still needed after the checksums pass.
pub const NOTE_CHECKSUMS: &str =
    "Checksums detect damage. Only a rerun detects an edit that also recomputes the summary.";

/// `"1.33 MiB"`, `"12.50 KiB"` or `"512 B"` (two decimals, rounded to nearest).
pub fn format_size(bytes: u64) -> String {
    const KIB: u128 = 1024;
    const MIB: u128 = 1024 * 1024;
    let b = u128::from(bytes);
    let (unit, name) = if b >= MIB {
        (MIB, "MiB")
    } else if b >= KIB {
        (KIB, "KiB")
    } else {
        return format!("{bytes} B");
    };
    let hundredths = (b * 100 + unit / 2) / unit;
    format!("{}.{:02} {name}", hundredths / 100, hundredths % 100)
}

fn path_row(ui: &mut Ui, label: &str, text: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(TextEdit::singleline(text).hint_text(hint).desired_width(260.0)).labelled_by(l.id).accessible_name(label);
    });
}

fn export_section(ui: &mut Ui, view: &BundleView<'_>, state: &mut CompareUiState, actions: &mut Vec<CompareAction>) {
    ui.label(RichText::new("Export").strong());
    path_row(ui, "Export path", &mut state.export_path, super::state::DEFAULT_EXPORT_NAME);
    let ready = !state.export_path.trim().is_empty();
    if ui.add_enabled(ready, Button::new("Export bundle")).on_hover_text("Write both runs and the comparison to one portable file.").clicked() {
        actions.push(CompareAction::ExportBundle { path: state.export_path.trim().to_string() });
    }
    match view.export {
        Some(ExportOutcome::Done(r)) => {
            ui.add(Label::new(RichText::new(format!("Exported {}, sha256 {}", format_size(r.bytes), r.sha256)).color(theme::OK)).wrap());
            ui.label(RichText::new(r.path.as_str()).small().color(theme::TEXT_WEAK));
        }
        Some(ExportOutcome::Failed(message)) => {
            ui.add(Label::new(RichText::new(format!("Export failed: {message}")).color(theme::ERROR)).wrap());
        }
        None => {}
    }
}

fn summary(ui: &mut Ui, s: &ImportSummary) {
    ui.label(format!("Format version {}", s.format_version));
    ui.label(format!("Model version {}", s.model_version));
    ui.label(format!("Engine build {}", s.engine_build_id));
    let list = |v: &[String]| if v.is_empty() { "none".to_string() } else { v.join("; ") };
    ui.add(Label::new(format!("Runs: {}", list(&s.runs))).wrap());
    ui.add(Label::new(format!("Revisions: {}", list(&s.revisions))).wrap());
    ui.add(Label::new(format!("Profiles: {}", list(&s.profiles))).wrap());
    ui.label(format!("Assets: {}", s.asset_count));
}

fn import_section(ui: &mut Ui, view: &BundleView<'_>, state: &mut CompareUiState, actions: &mut Vec<CompareAction>) {
    ui.label(RichText::new("Import").strong());
    path_row(ui, "Import path", &mut state.import_path, "path to a .gorbundle file");
    let ready = !state.import_path.trim().is_empty();
    if ui.add_enabled(ready, Button::new("Import bundle")).clicked() {
        actions.push(CompareAction::ImportBundle { path: state.import_path.trim().to_string() });
    }
    match view.import {
        Some(ImportOutcome::Imported(s)) => {
            // Once a rerun has reproduced the recording the stronger statement replaces this one.
            if !matches!(view.rerun, Some(RerunOutcome::Reproduced { .. })) {
                ui.label(RichText::new(CHECKSUMS_ONLY_LABEL).strong().color(theme::WARN));
            }
            summary(ui, s);
        }
        Some(ImportOutcome::Failed(f)) => {
            ui.label(RichText::new("Import failed").strong().color(theme::ERROR));
            if let Some(asset) = &f.asset {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Failing file:");
                    ui.label(RichText::new(asset.as_str()).strong().color(theme::ERROR));
                });
            }
            ui.add(Label::new(f.message.as_str()).wrap());
            ui.label(RichText::new(NO_RUN_LOADED).strong());
        }
        None => {}
    }
}

fn rerun_section(ui: &mut Ui, view: &BundleView<'_>, actions: &mut Vec<CompareAction>) {
    ui.label(RichText::new("Rerun the bundle").strong());
    let imported = view.has_import();
    let rerun = ui.add_enabled(imported, Button::new("Rerun")).on_hover_text("Run the imported plans again and compare the event logs.").on_disabled_hover_text("Import a bundle first.");
    if rerun.clicked() {
        actions.push(CompareAction::RerunBundle);
    }
    match view.rerun {
        Some(RerunOutcome::Reproduced { event_digest }) => {
            ui.label(RichText::new(REPRODUCED_LABEL).strong().color(theme::OK));
            ui.add(Label::new(RichText::new(format!("Event digest {event_digest}")).small().color(theme::TEXT_WEAK)).wrap());
        }
        Some(RerunOutcome::NotReproduced { what_differs }) => {
            ui.label(RichText::new("Not reproduced: the rerun differs from the recording").strong().color(theme::ERROR));
            for line in what_differs {
                ui.add(Label::new(format!("- {line}")).wrap());
            }
        }
        Some(RerunOutcome::NotAttempted { reason }) => {
            ui.label(RichText::new("Not attempted: incompatible conditions").strong().color(theme::WARN));
            ui.add(Label::new(reason.as_str()).wrap());
        }
        None => {}
    }
}

/// Export, import, rerun and open-report controls with their results.
pub fn bundle_panel(ui: &mut Ui, view: &BundleView<'_>, state: &mut CompareUiState) -> Vec<CompareAction> {
    let mut actions = Vec::new();
    ui.heading("Evidence bundle");
    export_section(ui, view, state, &mut actions);
    ui.separator();
    import_section(ui, view, state, &mut actions);
    ui.separator();
    rerun_section(ui, view, &mut actions);
    if ui.add_enabled(view.has_import(), Button::new("Open report")).clicked() {
        actions.push(CompareAction::OpenReport);
    }
    ui.add_space(4.0);
    ui.add(Label::new(RichText::new(NOTE_CHECKSUMS).small().color(theme::TEXT_WEAK)).wrap());
    actions
}
