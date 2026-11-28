//! Missed inspections and the cause the variant's log records for each. A cause is shown only when
//! an event with the matching reason exists; otherwise the panel says "No recorded cause".

use super::state::CompareAction;
use super::views::CompareView;
use crate::theme;
use egui::{Button, RichText, Ui};
use gor_analysis::{Cause, Comparison, MissedStop};

/// The sentence for a cause, naming the recorded event. Nothing is invented for `NoRecordedCause`.
pub fn cause_text(cause: &Cause) -> String {
    match cause {
        Cause::Closure { segment_id, first_blocked_tick, event_seq } => {
            format!("Blocked at closed segment {segment_id}, first blocked at tick {first_blocked_tick} (event #{event_seq})")
        }
        Cause::BatteryExhausted { tick, event_seq } => format!("Battery exhausted at tick {tick} (event #{event_seq})"),
        Cause::OutagePause { since_tick, event_seq } => {
            format!("Paused for a service outage since tick {since_tick} and never resumed (event #{event_seq})")
        }
        Cause::NotAssignedInVariant => "Not assigned to this vehicle in the variant plan (see the input differences)".to_string(),
        Cause::NoRecordedCause => "No recorded cause".to_string(),
    }
}

/// The tick a click on the cause moves the replay cursor to: where the cause was recorded, or,
/// without a recorded cause, the tick the baseline completed the stop.
pub fn cause_tick(m: &MissedStop) -> u64 {
    match &m.cause {
        Cause::Closure { first_blocked_tick, .. } => *first_blocked_tick,
        Cause::BatteryExhausted { tick, .. } => *tick,
        Cause::OutagePause { since_tick, .. } => *since_tick,
        Cause::NotAssignedInVariant | Cause::NoRecordedCause => m.baseline_completed_tick,
    }
}

/// One missed stop as displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CauseRow {
    pub title: String,
    pub baseline_line: String,
    pub cause: String,
    pub recorded: bool,
    pub absent_in_baseline: bool,
    pub seek_tick: u64,
}

/// The rows of the panel.
pub fn cause_rows(c: &Comparison) -> Vec<CauseRow> {
    c.missed_stops
        .iter()
        .map(|m| CauseRow {
            title: format!("{} missed {}", m.vehicle_id, m.stop_id),
            baseline_line: format!("completed at tick {} in baseline (event #{})", m.baseline_completed_tick, m.baseline_completed_seq),
            cause: cause_text(&m.cause),
            recorded: m.cause.is_recorded(),
            absent_in_baseline: m.cause_absent_in_baseline,
            seek_tick: cause_tick(m),
        })
        .collect()
}

/// Every missed stop, its baseline completion and its recorded cause; clicking a cause emits
/// `SeekTick`.
pub fn cause_panel(ui: &mut Ui, view: &CompareView<'_>) -> Vec<CompareAction> {
    let mut actions = Vec::new();
    ui.heading("Missed inspections");
    let Some(c) = view.comparison else {
        ui.label(RichText::new("Pick two runs to trace a missed inspection.").color(theme::TEXT_WEAK));
        return actions;
    };
    let rows = cause_rows(c);
    if rows.is_empty() {
        ui.label("No inspection that the baseline completed was missed in the variant.");
    } else {
        ui.label(format!("{} inspection(s) completed in the baseline were missed in the variant.", rows.len()));
    }
    for r in &rows {
        ui.add_space(4.0);
        ui.label(RichText::new(r.title.as_str()).strong());
        ui.label(RichText::new(r.baseline_line.as_str()).color(theme::TEXT_WEAK));
        let colour = if r.recorded { theme::WARN } else { theme::TEXT_WEAK };
        let hover = if r.recorded {
            format!("Move the replay cursor to tick {}, where this cause was recorded.", r.seek_tick)
        } else {
            format!("Move the replay cursor to tick {}, where the baseline completed the stop.", r.seek_tick)
        };
        if ui.add(Button::new(RichText::new(r.cause.as_str()).color(colour)).frame(false)).on_hover_text(hover).clicked() {
            actions.push(CompareAction::SeekTick(r.seek_tick));
        }
        if r.absent_in_baseline {
            ui.label(RichText::new("Cause absent in baseline: the baseline recorded no matching event.").small().color(theme::ACCENT));
        }
    }
    if !c.gained_stops.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Completed in the variant only").strong());
        for g in &c.gained_stops {
            ui.label(format!("{} completed {} at tick {}", g.vehicle_id, g.stop_id, g.variant_completed_tick));
        }
    }
    actions
}
