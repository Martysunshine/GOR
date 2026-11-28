//! Both runs' metrics side by side with a delta column. Clicking a metric emits `SelectMetric`.

use super::state::{CompareAction, CompareUiState};
use super::views::CompareView;
use crate::theme;
use egui::{Button, Grid, RichText, Ui};
use gor_analysis::{ABSENT, Comparison, MetricId, RunMetrics, VehicleMetrics};
use gor_core::ids::VehicleId;
use gor_core::units::uj_as_wh;

/// The brief-04 definitions, shown in a tooltip per row and in the legend.
pub const DEFINITIONS: [(MetricId, &str); 12] = [
    (
        MetricId::CompletedInspections,
        "Completed unique assigned stop IDs over assigned unique stop IDs. With nothing assigned it reads \"no assigned inspections\" (never a ratio with a zero denominator).",
    ),
    (MetricId::UnfinishedInspections, "Assigned unique stop IDs without an inspection.completed event."),
    (
        MetricId::BatteryUse,
        "Per vehicle: energy at tick 0 minus energy at the end of the run, in Wh. Run-wide: the sum over vehicles.",
    ),
    (
        MetricId::UnavailableTime,
        "Union of the telemetry-outage intervals clipped to the run, so overlapping outages count once.",
    ),
    (MetricId::CapturedObservations, "Observations captured: delivered + overflow + undelivered."),
    (MetricId::DeliveredObservations, "Observations that reached the dashboard: immediate + delayed."),
    (MetricId::ImmediateObservations, "Delivered at the tick they were captured."),
    (MetricId::DelayedObservations, "Delivered with a delivery tick later than the capture tick."),
    (
        MetricId::UndeliveredObservations,
        "Still held on board when the run ended. Counted separately from overflow.",
    ),
    (
        MetricId::OverflowObservations,
        "Lost because the on-board buffer was full. Counted separately from undelivered.",
    ),
    (MetricId::FirstBlocked, "The first tick a vehicle was blocked at a closed road segment."),
    (MetricId::FirstExhausted, "The tick a vehicle's battery ran out."),
];

fn definition(metric: MetricId) -> &'static str {
    DEFINITIONS.iter().find(|(m, _)| *m == metric).map_or("", |(_, d)| d)
}

/// One displayed row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricRow {
    /// `None`: the run-wide value.
    pub vehicle: Option<VehicleId>,
    pub metric: MetricId,
    pub baseline: String,
    pub variant: String,
    /// `"0"`, `"+3"`, `"-2"`, `"+1.5 Wh"` or `"n/a"`.
    pub delta: String,
}

/// The accessible name of a metric's button.
pub fn metric_button_name(vehicle: Option<&VehicleId>, metric: MetricId) -> String {
    format!("Inspect {} ({})", metric.label(), vehicle.map_or("all vehicles".to_string(), |v| v.to_string()))
}

#[derive(Clone, Copy)]
enum Unit {
    Count,
    Wh,
}

struct Val {
    text: String,
    n: Option<i64>,
}

impl Val {
    fn count(n: u64) -> Val {
        Val { text: n.to_string(), n: i64::try_from(n).ok() }
    }
    fn absent() -> Val {
        Val { text: ABSENT.to_string(), n: None }
    }
}

fn signed(n: i64) -> String {
    if n > 0 { format!("+{n}") } else { n.to_string() }
}

fn delta_text(b: &Val, v: &Val, unit: Unit) -> String {
    let (Some(b), Some(v)) = (b.n, v.n) else { return "n/a".to_string() };
    let d = v.saturating_sub(b);
    match unit {
        _ if d == 0 => "0".to_string(),
        Unit::Count => signed(d),
        Unit::Wh => format!("{}{} Wh", if d > 0 { "+" } else { "-" }, uj_as_wh(d.saturating_abs())),
    }
}

fn row(vehicle: Option<&VehicleId>, metric: MetricId, unit: Unit, b: Val, v: Val) -> MetricRow {
    MetricRow {
        vehicle: vehicle.cloned(),
        metric,
        delta: delta_text(&b, &v, unit),
        baseline: b.text,
        variant: v.text,
    }
}

fn inspections_vals(i: &gor_analysis::Inspections) -> (Val, Val) {
    let completed = Val { text: i.label(), n: i64::try_from(i.completed()).ok() };
    let unfinished = if i.is_none_assigned() {
        Val { text: i.label(), n: Some(0) }
    } else {
        Val::count(i.assigned().saturating_sub(i.completed()))
    };
    (completed, unfinished)
}

fn wh(uj: i64) -> Val {
    Val { text: format!("{} Wh", uj_as_wh(uj)), n: Some(uj) }
}

fn counts(o: &gor_analysis::ObservationCounts) -> [(MetricId, Val); 6] {
    [
        (MetricId::CapturedObservations, Val::count(o.captured)),
        (MetricId::DeliveredObservations, Val::count(o.delivered)),
        (MetricId::ImmediateObservations, Val::count(o.immediate)),
        (MetricId::DelayedObservations, Val::count(o.delayed)),
        (MetricId::UndeliveredObservations, Val::count(o.undelivered)),
        (MetricId::OverflowObservations, Val::count(o.overflow)),
    ]
}

fn run_vals(m: &RunMetrics) -> Vec<(MetricId, Val)> {
    let (completed, unfinished) = inspections_vals(&m.inspections);
    let mut v = vec![
        (MetricId::CompletedInspections, completed),
        (MetricId::UnfinishedInspections, unfinished),
        (MetricId::BatteryUse, wh(m.energy_used_uj)),
        (
            MetricId::UnavailableTime,
            Val { text: format!("{} ticks ({} s)", m.unavailable_ticks, m.unavailable_seconds), n: i64::try_from(m.unavailable_ticks).ok() },
        ),
    ];
    v.extend(counts(&m.observations));
    v
}

fn vehicle_vals(m: &VehicleMetrics) -> Vec<(MetricId, Val)> {
    let (completed, unfinished) = inspections_vals(&m.inspections);
    let mut v = vec![
        (MetricId::CompletedInspections, completed),
        (MetricId::UnfinishedInspections, unfinished),
        (MetricId::BatteryUse, wh(m.energy_used_uj)),
    ];
    v.extend(counts(&m.observations));
    v.push((
        MetricId::FirstBlocked,
        m.first_blocked.as_ref().map_or_else(
            || Val { text: "never blocked".to_string(), n: None },
            |b| Val { text: format!("tick {} at {}", b.tick, b.segment_id), n: i64::try_from(b.tick).ok() },
        ),
    ));
    v.push((
        MetricId::FirstExhausted,
        m.first_exhausted_tick
            .map_or_else(|| Val { text: "never exhausted".to_string(), n: None }, |t| Val { text: format!("tick {t}"), n: i64::try_from(t).ok() }),
    ));
    v
}

fn unit_of(metric: MetricId) -> Unit {
    if metric == MetricId::BatteryUse { Unit::Wh } else { Unit::Count }
}

fn zip_rows(vehicle: Option<&VehicleId>, b: Vec<(MetricId, Val)>, v: Vec<(MetricId, Val)>) -> Vec<MetricRow> {
    let mut v = v.into_iter();
    b.into_iter().map(|(metric, bv)| row(vehicle, metric, unit_of(metric), bv, v.next().map_or_else(Val::absent, |x| x.1))).collect()
}

/// The run-wide rows.
pub fn metric_rows(c: &Comparison) -> Vec<MetricRow> {
    zip_rows(None, run_vals(&c.baseline), run_vals(&c.variant))
}

/// The rows of every vehicle present in either run, by vehicle ID. A vehicle missing from one
/// run shows `(absent)` there and `n/a` as delta.
pub fn vehicle_metric_rows(c: &Comparison) -> Vec<(VehicleId, Vec<MetricRow>)> {
    let mut ids: Vec<&VehicleId> = c.baseline.vehicles.iter().chain(&c.variant.vehicles).map(|v| &v.vehicle_id).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let b = c.baseline.vehicles.iter().find(|v| &v.vehicle_id == id);
            let v = c.variant.vehicles.iter().find(|v| &v.vehicle_id == id);
            let rows = match (b, v) {
                (Some(b), Some(v)) => zip_rows(Some(id), vehicle_vals(b), vehicle_vals(v)),
                (Some(b), None) => zip_rows(Some(id), vehicle_vals(b), vec![]),
                (None, Some(v)) => {
                    let vals = vehicle_vals(v);
                    let empty: Vec<(MetricId, Val)> = vals.iter().map(|(m, _)| (*m, Val::absent())).collect();
                    zip_rows(Some(id), empty, vals)
                }
                (None, None) => vec![],
            };
            (id.clone(), rows)
        })
        .collect()
}

fn rows_grid(ui: &mut Ui, id: &str, rows: &[MetricRow], selected: &Option<(Option<VehicleId>, MetricId)>, actions: &mut Vec<CompareAction>) {
    Grid::new(id.to_string()).num_columns(4).striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
        ui.label(RichText::new("Metric").strong());
        ui.label(RichText::new("Baseline").strong());
        ui.label(RichText::new("Variant").strong());
        ui.label(RichText::new("Delta").strong());
        ui.end_row();
        for r in rows {
            let is_selected = selected.as_ref().is_some_and(|(v, m)| *v == r.vehicle && *m == r.metric);
            let button = ui
                .add(Button::selectable(is_selected, r.metric.label()))
                .accessible_name(metric_button_name(r.vehicle.as_ref(), r.metric))
                .on_hover_text(format!("{} Click to show the events it is made of.", definition(r.metric)));
            if button.clicked() {
                actions.push(CompareAction::SelectMetric { vehicle: r.vehicle.clone(), metric: r.metric });
            }
            ui.label(r.baseline.as_str());
            ui.label(r.variant.as_str());
            let colour = if r.delta == "0" || r.delta == "n/a" { theme::TEXT_WEAK } else { theme::WARN };
            ui.label(RichText::new(r.delta.as_str()).color(colour));
            ui.end_row();
        }
    });
}

/// Both runs side by side with deltas (`variant - baseline`).
pub fn metrics_table(ui: &mut Ui, view: &CompareView<'_>, state: &CompareUiState) -> Vec<CompareAction> {
    let mut actions = Vec::new();
    ui.heading("Metrics");
    let Some(c) = view.comparison else {
        ui.label(RichText::new("Pick two runs to see their metrics.").color(theme::TEXT_WEAK));
        return actions;
    };
    if c.all_deltas_zero() {
        ui.label(RichText::new("Every delta is 0.").color(theme::TEXT_WEAK));
    }
    rows_grid(ui, "gor.compare.metrics.run", &metric_rows(c), &state.selected_metric, &mut actions);
    for (vehicle, rows) in vehicle_metric_rows(c) {
        egui::CollapsingHeader::new(format!("Vehicle {vehicle}")).id_salt(("gor.compare.metrics.vehicle", vehicle.as_str())).default_open(true).show(ui, |ui| {
            rows_grid(ui, &format!("gor.compare.metrics.{vehicle}"), &rows, &state.selected_metric, &mut actions);
        });
    }
    egui::CollapsingHeader::new("How these are counted").id_salt("gor.compare.legend").show(ui, |ui| {
        for (metric, text) in DEFINITIONS {
            ui.label(RichText::new(metric.label()).strong());
            ui.label(RichText::new(text).small().color(theme::TEXT_WEAK));
        }
    });
    actions
}
