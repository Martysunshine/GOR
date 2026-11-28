//! The last beat of the demonstration: the three answers, and the observations captured while the
//! service was unavailable with their capture and delivery times shown separately.

use super::state::CompareAction;
use super::views::CompareView;
use crate::theme;
use egui::{Button, Grid, Label, RichText, Ui};
use gor_analysis::{DemoAnswers, ObservationOutcome};
use gor_core::units::mm_as_m;

/// One observation captured while disconnected, as displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerRow {
    pub observation_id: String,
    pub vehicle: String,
    pub capture_tick: u64,
    pub position: String,
    /// `queued -> delivered at tick N`, `lost: buffer full` or `undelivered ...`.
    pub fate: String,
    /// `"80"`, or `"not delivered"`.
    pub delivery_tick: String,
    /// `"80"`, or `"not restored"`.
    pub restoration_tick: String,
}

/// The table rows, in log order.
pub fn answer_rows(a: &DemoAnswers) -> Vec<AnswerRow> {
    a.recorded_while_disconnected
        .iter()
        .map(|d| {
            let arrival = a.reached_dashboard.iter().find(|r| r.observation_id == d.observation_id);
            let queued = if d.queued_seq.is_some() { "queued -> " } else { "" };
            let (fate, delivery) = match d.outcome {
                ObservationOutcome::Delivered { delivery_tick, .. } => {
                    (format!("{queued}delivered at tick {delivery_tick}"), delivery_tick.to_string())
                }
                ObservationOutcome::Overflow { .. } => ("lost: buffer full".to_string(), "not delivered".to_string()),
                ObservationOutcome::Undelivered => (format!("{queued}undelivered (still on board at the end)"), "not delivered".to_string()),
            };
            AnswerRow {
                observation_id: d.observation_id.to_string(),
                vehicle: d.vehicle_id.to_string(),
                capture_tick: d.capture_tick,
                position: format!("({}, {}, {})", mm_as_m(d.pos.x_mm), mm_as_m(d.pos.y_mm), mm_as_m(d.pos.z_mm)),
                fate,
                delivery_tick: delivery,
                restoration_tick: arrival.and_then(|r| r.restoration_tick).map_or_else(|| "not restored".to_string(), |t| t.to_string()),
            }
        })
        .collect()
}

const SECTIONS: [(&str, &str); 3] = [
    ("(a)", "Why was an inspection missed?"),
    ("(b)", "What did the vehicles record while the service was unavailable?"),
    ("(c)", "When did those observations reach the dashboard?"),
];

/// The three answers and the disconnected-observation table. Clicking an observation ID moves the
/// replay cursor to its capture tick.
pub fn answers_panel(ui: &mut Ui, view: &CompareView<'_>) -> Vec<CompareAction> {
    let mut actions = Vec::new();
    ui.heading("Answers");
    let Some(answers) = view.answers else {
        ui.label(RichText::new("Pick two runs to see the answers.").color(theme::TEXT_WEAK));
        return actions;
    };
    let lines = answers.text_lines();
    for (prefix, title) in SECTIONS {
        ui.add_space(4.0);
        ui.label(RichText::new(format!("{prefix} {title}")).strong());
        for line in lines.iter().filter(|l| l.starts_with(prefix)) {
            ui.add(Label::new(line.trim_start_matches(prefix).trim_start()).wrap());
        }
    }
    ui.add_space(6.0);
    ui.label(RichText::new("Captured while disconnected").strong());
    let rows = answer_rows(answers);
    if rows.is_empty() {
        ui.label(RichText::new("No observation was captured while the service was unavailable.").color(theme::TEXT_WEAK));
        return actions;
    }
    egui::ScrollArea::horizontal().id_salt("gor.compare.answers.table").show(ui, |ui| {
        Grid::new("gor.compare.answers.grid").num_columns(7).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
            for h in ["Observation", "Vehicle", "Captured at tick", "Position (m)", "Fate", "Delivered at tick", "Service restored at tick"] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for r in &rows {
                if ui
                    .add(Button::new(r.observation_id.as_str()).frame(false))
                    .on_hover_text("Move the replay cursor to the capture tick.")
                    .clicked()
                {
                    actions.push(CompareAction::SeekTick(r.capture_tick));
                }
                ui.label(r.vehicle.as_str());
                ui.label(r.capture_tick.to_string());
                ui.label(r.position.as_str());
                ui.label(r.fate.as_str());
                ui.label(r.delivery_tick.as_str());
                ui.label(r.restoration_tick.as_str());
                ui.end_row();
            }
        });
    });
    actions
}
