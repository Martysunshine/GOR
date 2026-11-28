//! The run pickers, the "common inputs locked" rule and the list of every input difference.

use super::state::{CompareAction, CompareUiState};
use super::views::{CompareView, RunChoice};
use crate::theme;
use egui::{Button, ComboBox, Frame, Grid, Margin, RichText, Ui};
use gor_analysis::{Comparison, InputDiff, InputKind, revision_label};

/// Accessible name and text of the lock box.
pub const LOCK_LABEL: &str = "Common inputs locked";
/// The banner shown when the box is on and the runs differ in more than the scenario edit.
pub const NOT_MATCHED_BANNER: &str = "These runs do not share the same inputs";
/// Shown when every input except the scenario edit itself is identical.
pub const INPUTS_MATCHED: &str = "Inputs matched: only the scenario edit differs";

/// First characters of a digest.
pub(crate) fn short(digest: &str) -> &str {
    digest.get(..12).unwrap_or(digest)
}

/// What a picker row shows: title, revision, final tick, short digest and the comparable badge.
pub fn run_label(run: &RunChoice) -> String {
    format!(
        "{} | {} | final tick {} | {} | {}",
        run.title,
        revision_label(run.revision.as_deref()),
        run.final_tick,
        short(&run.event_digest),
        if run.comparable { "comparable" } else { "not comparable" }
    )
}

/// The "Not comparable: <reason>" text, when either run is truncated or unfinished.
pub fn not_comparable_text(comparison: &Comparison) -> Option<String> {
    if comparison.is_comparable() {
        return None;
    }
    let reasons = &comparison.comparability.reasons;
    let why = if reasons.is_empty() { "a run did not finish".to_string() } else { reasons.join("; ") };
    Some(format!("Not comparable: {why}"))
}

/// Every input, changed ones first (comparison order inside each group).
pub fn input_rows(comparison: &Comparison) -> (Vec<&InputDiff>, Vec<&InputDiff>) {
    comparison.inputs.iter().partition(|d| d.kind == InputKind::Changed)
}

fn kind_text(kind: InputKind) -> &'static str {
    match kind {
        InputKind::Changed => "Changed",
        InputKind::Locked => "Locked",
    }
}

fn picker(ui: &mut Ui, label: &str, runs: &[RunChoice], current: Option<&gor_core::ids::RunId>) -> Option<gor_core::ids::RunId> {
    let mut picked = None;
    let selected = current
        .and_then(|id| runs.iter().find(|r| &r.id == id))
        .map_or_else(|| "Pick a saved run".to_string(), run_label);
    ComboBox::from_label(label).width(360.0).selected_text(selected).show_ui(ui, |ui| {
        if runs.is_empty() {
            ui.label(RichText::new("No saved runs yet").color(theme::TEXT_WEAK));
        }
        for r in runs {
            let is_current = current == Some(&r.id);
            if ui.selectable_label(is_current, run_label(r)).clicked() && !is_current {
                picked = Some(r.id.clone());
            }
        }
    });
    picked
}

/// Revision and profile versions beside each timeline.
fn timeline_facts(ui: &mut Ui, c: &Comparison) {
    Grid::new("gor.compare.facts").num_columns(3).spacing([14.0, 2.0]).show(ui, |ui| {
        ui.label("");
        ui.label(RichText::new("Baseline timeline").strong());
        ui.label(RichText::new("Variant timeline").strong());
        ui.end_row();
        let (b, v) = (&c.baseline.facts, &c.variant.facts);
        ui.label("Revision");
        ui.label(revision_label(b.scenario_revision.as_deref()));
        ui.label(revision_label(v.scenario_revision.as_deref()));
        ui.end_row();
        ui.label("Profile versions");
        for f in [b, v] {
            let text = f
                .profiles
                .iter()
                .map(|p| format!("{}: {} ({})", p.vehicle_id, p.profile_id, short(&p.profile_hash)))
                .collect::<Vec<_>>()
                .join("; ");
            ui.label(if text.is_empty() { "none".to_string() } else { text });
        }
        ui.end_row();
        ui.label("Seed / duration");
        ui.label(format!("{} / {} ticks", b.seed, b.duration_ticks));
        ui.label(format!("{} / {} ticks", v.seed, v.duration_ticks));
        ui.end_row();
    });
}

fn input_grid(ui: &mut Ui, id: &str, rows: &[&InputDiff]) {
    Grid::new(id.to_string()).num_columns(4).striped(true).spacing([14.0, 2.0]).show(ui, |ui| {
        ui.label(RichText::new("Input").strong());
        ui.label(RichText::new("Baseline").strong());
        ui.label(RichText::new("Variant").strong());
        ui.label(RichText::new("State").strong());
        ui.end_row();
        for d in rows {
            let changed = d.kind == InputKind::Changed;
            let colour = if changed { theme::WARN } else { theme::TEXT_WEAK };
            ui.label(RichText::new(d.field.as_str()).color(colour));
            ui.label(RichText::new(d.baseline.as_str()).color(colour));
            ui.label(RichText::new(d.variant.as_str()).color(colour));
            let state = RichText::new(kind_text(d.kind)).color(colour);
            ui.label(if changed { state.strong() } else { state });
            ui.end_row();
        }
    });
}

/// Pickers, Swap, the lock box, the not-matched banner and every input difference.
pub fn compare_screen(ui: &mut Ui, view: &CompareView<'_>, state: &mut CompareUiState) -> Vec<CompareAction> {
    let mut actions = Vec::new();
    ui.horizontal_wrapped(|ui| {
        if let Some(id) = picker(ui, "Baseline run", view.runs, view.baseline) {
            actions.push(CompareAction::PickBaseline(id));
        }
        if let Some(id) = picker(ui, "Variant run", view.runs, view.variant) {
            actions.push(CompareAction::PickVariant(id));
        }
        let both = view.baseline.is_some() && view.variant.is_some();
        if ui.add_enabled(both, Button::new("Swap")).on_hover_text("Exchange baseline and variant.").clicked() {
            actions.push(CompareAction::Swap);
        }
    });
    let Some(c) = view.comparison else {
        ui.label(RichText::new("Pick a baseline and a variant run to compare them.").color(theme::TEXT_WEAK));
        return actions;
    };

    if ui.checkbox(&mut state.locked, LOCK_LABEL).changed() {
        actions.push(CompareAction::LockInputs(state.locked));
    }
    let matched = c.is_matched();
    if state.locked && !matched {
        Frame::new().fill(theme::BANNER_BG).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.label(RichText::new(NOT_MATCHED_BANNER).strong().color(theme::WARN));
            let n = c.unlocked_changes().count();
            ui.label(RichText::new(format!("{n} input(s) differ besides the scenario edit; they are listed below.")).small().color(theme::BANNER_TEXT));
        });
    } else if matched {
        ui.label(RichText::new(INPUTS_MATCHED).color(theme::OK));
    }
    if let Some(text) = not_comparable_text(c) {
        ui.label(RichText::new(text).strong().color(theme::ERROR));
    }
    timeline_facts(ui, c);
    ui.add_space(4.0);

    let (changed, locked) = input_rows(c);
    ui.label(RichText::new(format!("Changed inputs ({})", changed.len())).strong());
    if changed.is_empty() {
        ui.label(RichText::new("No input differs.").color(theme::TEXT_WEAK));
    } else {
        input_grid(ui, "gor.compare.changed", &changed);
    }
    egui::CollapsingHeader::new(format!("Locked inputs ({})", locked.len())).id_salt("gor.compare.locked").show(ui, |ui| {
        input_grid(ui, "gor.compare.lockedgrid", &locked);
    });
    actions
}
