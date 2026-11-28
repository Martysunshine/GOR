//! The metrics panel: [`gor_analysis::RunMetrics`] with every number clickable.
//!
//! Clicking a metric emits [`RunAction::Filter`] with the event filter of
//! [`gor_analysis::evidence`] (the events the metric is made of) and [`RunAction::SeekTick`] with
//! its cursor tick, so the event log narrows to the evidence and the replay jumps to the first of
//! those events. The panel never computes a metric itself.

use super::RunAction;
use super::run_view::{RunResults, RunView};
use crate::theme;
use egui::{RichText, ScrollArea, Ui};
use gor_analysis::{MetricId, RunMetrics, evidence};
use gor_core::ids::VehicleId;

/// What the panel remembers. View state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricsState {
    /// The last clicked metric: its short name and the evidence sentence.
    pub last: Option<(String, String)>,
}

/// One row of the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricRow {
    pub metric: MetricId,
    /// `None`: the whole run.
    pub vehicle: Option<VehicleId>,
    /// `Battery use (drone-1)`.
    pub label: String,
    pub value: String,
}

impl MetricRow {
    /// The accessible name of the row's button.
    pub fn button_name(&self) -> String {
        format!("Metric: {}", self.label)
    }
}

/// The rows of the panel, in display order.
pub fn metric_rows(m: &RunMetrics) -> Vec<MetricRow> {
    let run = |metric: MetricId, value: String| MetricRow { metric, vehicle: None, label: metric.label().to_string(), value };
    let per_vehicle = |metric: MetricId, vehicle: &VehicleId, value: String| MetricRow {
        metric,
        vehicle: Some(vehicle.clone()),
        label: format!("{} ({vehicle})", metric.label()),
        value,
    };
    let mut rows = vec![run(MetricId::CompletedInspections, m.inspections.label())];
    rows.push(run(
        MetricId::UnfinishedInspections,
        if m.inspections.is_none_assigned() {
            "no assigned inspections".to_string()
        } else {
            (m.inspections.assigned() - m.inspections.completed()).to_string()
        },
    ));
    for v in &m.vehicles {
        rows.push(per_vehicle(
            MetricId::BatteryUse,
            &v.vehicle_id,
            format!("{} Wh used ({} to {} Wh)", v.energy_used_wh, v.energy_start_wh, v.energy_end_wh),
        ));
    }
    rows.push(run(MetricId::UnavailableTime, format!("{} ticks ({} s)", m.unavailable_ticks, m.unavailable_seconds)));
    let c = &m.observations;
    rows.push(run(MetricId::CapturedObservations, c.captured.to_string()));
    rows.push(run(MetricId::DeliveredObservations, c.delivered.to_string()));
    rows.push(run(MetricId::ImmediateObservations, c.immediate.to_string()));
    rows.push(run(MetricId::DelayedObservations, c.delayed.to_string()));
    rows.push(run(MetricId::UndeliveredObservations, c.undelivered.to_string()));
    rows.push(run(MetricId::OverflowObservations, c.overflow.to_string()));
    for v in &m.vehicles {
        if let Some(b) = &v.first_blocked {
            rows.push(per_vehicle(MetricId::FirstBlocked, &v.vehicle_id, format!("tick {} at segment {}", b.tick, b.segment_id)));
        }
    }
    for v in &m.vehicles {
        if let Some(t) = v.first_exhausted_tick {
            rows.push(per_vehicle(MetricId::FirstExhausted, &v.vehicle_id, format!("tick {t}")));
        }
    }
    rows
}

/// The evidence actions for one row: the event filter, then the cursor jump.
pub fn evidence_actions(results: &RunResults<'_>, row: &MetricRow) -> (Vec<RunAction>, String) {
    let ev = evidence(results.record, row.vehicle.as_ref(), row.metric);
    (vec![RunAction::Filter(ev.event_filter), RunAction::SeekTick(ev.cursor_tick)], ev.description)
}

/// The metrics panel.
pub fn metrics_panel(ui: &mut Ui, run: &RunView<'_>, state: &mut MetricsState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    ui.heading("Metrics");
    let Some(results) = &run.results else {
        ui.label(RichText::new("Metrics appear when the run has finished.").color(theme::TEXT_WEAK));
        return actions;
    };
    let m = results.metrics;
    ui.label(
        RichText::new("Click a metric to show the events it is made of and jump to the first of them.").small().color(theme::TEXT_WEAK),
    );
    ScrollArea::vertical().id_salt("gor.metrics.scroll").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("gor.metrics.grid").num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
            for row in metric_rows(m) {
                let r = ui.selectable_label(false, row.label.as_str()).accessible_name(row.button_name());
                ui.label(RichText::new(row.value.as_str()).monospace());
                ui.end_row();
                if r.clicked() {
                    let (a, description) = evidence_actions(results, &row);
                    state.last = Some((row.label.clone(), description));
                    actions.extend(a);
                }
            }
        });
        if let Some((_, description)) = &state.last {
            ui.add_space(6.0);
            ui.label(RichText::new("Evidence").strong());
            ui.label(RichText::new(description.as_str()).small());
        }
        ui.add_space(6.0);
        let f = &m.facts;
        ui.label(
            RichText::new(format!(
                "Run facts: {} ticks recorded, {} events, digest {}{}",
                f.final_tick,
                f.event_count,
                f.event_digest.get(..12).unwrap_or(&f.event_digest),
                if f.comparable { "" } else { " (not comparable: the run did not finish)" }
            ))
            .small()
            .color(theme::TEXT_WEAK),
        );
    });
    actions
}
