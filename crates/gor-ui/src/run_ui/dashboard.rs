//! The dashboard: every observation with its **capture time and delivery time shown separately**.
//!
//! | Column | Meaning |
//! | --- | --- |
//! | ID | `<vehicle>.obs-<nnnn>` |
//! | Vehicle | who captured it |
//! | Captured at | capture tick and `mm:ss` |
//! | Delivered at | the tick it reached the dashboard, `not delivered` (still on board when the run ended) or `lost: buffer full` |
//! | Delay (ticks) | delivery tick minus capture tick, for delivered observations |
//! | Position (m) | x, y, z where the vehicle was at capture |
//!
//! Sortable by column (click the header). Rows captured or delivered at the replay cursor are
//! highlighted and rows still in the future of the cursor are drawn weakly. Clicking a row moves
//! the cursor to its capture tick.

use super::RunAction;
use super::palette;
use super::run_view::{RunView, mm_ss};
use super::table::{Column, RowStyle, table};
use crate::format;
use crate::theme;
use egui::{RichText, Ui};
use gor_sim::{Observation, ObservationFate};

/// A sortable column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Id,
    Vehicle,
    Captured,
    Delivered,
    Delay,
    Position,
}

impl SortColumn {
    pub const ALL: [SortColumn; 6] =
        [SortColumn::Id, SortColumn::Vehicle, SortColumn::Captured, SortColumn::Delivered, SortColumn::Delay, SortColumn::Position];

    pub fn title(self) -> &'static str {
        match self {
            SortColumn::Id => "ID",
            SortColumn::Vehicle => "Vehicle",
            SortColumn::Captured => "Captured at",
            SortColumn::Delivered => "Delivered at",
            SortColumn::Delay => "Delay (ticks)",
            SortColumn::Position => "Position (m)",
        }
    }

    fn width(self) -> f32 {
        match self {
            SortColumn::Id => 116.0,
            SortColumn::Vehicle => 60.0,
            SortColumn::Captured => 92.0,
            SortColumn::Delivered => 124.0,
            SortColumn::Delay => 96.0,
            SortColumn::Position => 175.0,
        }
    }
}

/// How the dashboard is sorted. View state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DashboardState {
    pub sort: SortColumn,
    pub descending: bool,
}

impl Default for DashboardState {
    fn default() -> Self {
        Self { sort: SortColumn::Captured, descending: false }
    }
}

impl DashboardState {
    /// Click on a column header: sort by it, or reverse the order if it is already the sort column.
    pub fn click_header(&mut self, column: SortColumn) {
        if self.sort == column {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = false;
        }
    }
}

/// What became of an observation, in dashboard terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashFate {
    /// Delivered at the capture tick.
    Immediate,
    /// Delivered later (flushed on restoration).
    Delayed,
    /// Still on board (undelivered).
    NotDelivered,
    /// Lost to a full buffer.
    Lost,
}

/// Where a row is relative to the replay cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowWhen {
    Past,
    /// Captured or delivered at the cursor tick.
    AtCursor,
    /// Captured after the cursor.
    Future,
}

/// One dashboard row, already formatted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashRow {
    pub obs_id: String,
    pub vehicle: String,
    pub capture_tick: u64,
    /// `10 (00:10)`.
    pub capture_text: String,
    pub delivery_tick: Option<u64>,
    /// `25 (00:25)`, `not delivered` or `lost: buffer full`.
    pub delivery_text: String,
    pub delay_ticks: Option<u64>,
    /// The delay as a number, or `-`.
    pub delay_text: String,
    /// `x, y, z` in metres: `100.000, 200.000, 2.000`.
    pub position_text: String,
    pub fate: DashFate,
    pub when: RowWhen,
    pos_mm: (i64, i64, i64),
}

fn row_of(o: &Observation, tick_ms: u32, cursor: u64) -> DashRow {
    let (delivery_tick, delivery_text, fate) = match o.fate {
        ObservationFate::Delivered { delivery_tick } => {
            let fate = if delivery_tick > o.capture_tick { DashFate::Delayed } else { DashFate::Immediate };
            (Some(delivery_tick), format!("{delivery_tick} ({})", mm_ss(delivery_tick, tick_ms)), fate)
        }
        ObservationFate::OnBoard => (None, "not delivered".to_string(), DashFate::NotDelivered),
        ObservationFate::Lost => (None, "lost: buffer full".to_string(), DashFate::Lost),
    };
    let delay_ticks = delivery_tick.map(|d| d.saturating_sub(o.capture_tick));
    let (x, y, z) = (format::mm_as_m3(o.pos.x_mm), format::mm_as_m3(o.pos.y_mm), format::mm_as_m3(o.pos.z_mm));
    let when = if o.capture_tick == cursor || delivery_tick == Some(cursor) {
        RowWhen::AtCursor
    } else if o.capture_tick > cursor {
        RowWhen::Future
    } else {
        RowWhen::Past
    };
    DashRow {
        obs_id: o.id.to_string(),
        vehicle: o.vehicle.to_string(),
        capture_tick: o.capture_tick,
        capture_text: format!("{} ({})", o.capture_tick, mm_ss(o.capture_tick, tick_ms)),
        delivery_tick,
        delivery_text,
        delay_ticks,
        delay_text: delay_ticks.map_or_else(|| "-".to_string(), |d| d.to_string()),
        position_text: format!("{x}, {y}, {z}"),
        fate,
        when,
        pos_mm: (o.pos.x_mm, o.pos.y_mm, o.pos.z_mm),
    }
}

/// The rows in capture order (the order the engine recorded them), with the cursor applied.
pub fn dashboard_rows(run: &RunView<'_>) -> Vec<DashRow> {
    run.observations.iter().map(|o| row_of(o, run.tick_ms(), run.cursor())).collect()
}

/// Sort rows in place. Undelivered and lost rows sort after delivered ones by delivery time and
/// after every delay; ties keep capture order.
pub fn sort_rows(rows: &mut [DashRow], state: &DashboardState) {
    let key = |r: &DashRow| -> (u64, u64, String) {
        match state.sort {
            SortColumn::Id => (0, 0, r.obs_id.clone()),
            SortColumn::Vehicle => (0, 0, r.vehicle.clone()),
            SortColumn::Captured => (r.capture_tick, 0, String::new()),
            SortColumn::Delivered => (r.delivery_tick.unwrap_or(u64::MAX), 0, String::new()),
            SortColumn::Delay => (r.delay_ticks.unwrap_or(u64::MAX), 0, String::new()),
            SortColumn::Position => {
                // Offset so that negative coordinates sort before positive ones as text.
                let k = |v: i64| format!("{:020}", i128::from(v) + (1i128 << 63));
                (0, 0, format!("{}|{}|{}", k(r.pos_mm.0), k(r.pos_mm.1), k(r.pos_mm.2)))
            }
        }
    };
    rows.sort_by(|a, b| {
        let o = key(a).cmp(&key(b));
        if state.descending { o.reverse() } else { o }
    });
}

/// `6 captured · 3 immediate · 2 delayed · 1 lost · 0 undelivered`.
pub fn dashboard_summary_line(rows: &[DashRow]) -> String {
    let count = |f: DashFate| rows.iter().filter(|r| r.fate == f).count();
    format!(
        "{} captured \u{b7} {} immediate \u{b7} {} delayed \u{b7} {} lost \u{b7} {} undelivered",
        rows.len(),
        count(DashFate::Immediate),
        count(DashFate::Delayed),
        count(DashFate::Lost),
        count(DashFate::NotDelivered)
    )
}

/// The text of one cell.
pub fn cell_text(row: &DashRow, column: SortColumn) -> String {
    match column {
        SortColumn::Id => row.obs_id.clone(),
        SortColumn::Vehicle => row.vehicle.clone(),
        SortColumn::Captured => row.capture_text.clone(),
        SortColumn::Delivered => row.delivery_text.clone(),
        SortColumn::Delay => row.delay_text.clone(),
        SortColumn::Position => row.position_text.clone(),
    }
}

/// The dashboard panel.
pub fn dashboard_panel(ui: &mut Ui, run: &RunView<'_>, state: &mut DashboardState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    ui.heading("Observations reaching the dashboard");
    let mut rows = dashboard_rows(run);
    ui.label(RichText::new(dashboard_summary_line(&rows)).strong());
    if !run.is_finished() {
        ui.label(
            RichText::new("The run is still being computed; observations on board are not delivered yet.").small().color(theme::TEXT_WEAK),
        );
    }
    if rows.is_empty() {
        ui.label(RichText::new("No observations were captured.").color(theme::TEXT_WEAK));
        return actions;
    }
    sort_rows(&mut rows, state);
    let columns: Vec<Column> = SortColumn::ALL.iter().map(|c| Column { title: c.title(), width: c.width() }).collect();
    let arrow = |c: SortColumn| {
        if state.sort != c {
            ""
        } else if state.descending {
            " v"
        } else {
            " ^"
        }
    };
    let out = table(
        ui,
        "gor.dashboard.table",
        &columns,
        rows.len(),
        true,
        &|c| format!("{}{}", SortColumn::ALL[c].title(), arrow(SortColumn::ALL[c])),
        &|r| match rows[r].when {
            RowWhen::AtCursor => RowStyle { fill: Some(palette::ROW_AT_CURSOR), weak: false },
            RowWhen::Future => RowStyle { fill: None, weak: true },
            RowWhen::Past => RowStyle::default(),
        },
        &|r, c| cell_text(&rows[r], SortColumn::ALL[c]),
        &|r| format!("Observation {}", rows[r].obs_id),
    );
    if let Some(c) = out.clicked_header {
        state.click_header(SortColumn::ALL[c]);
    }
    if let Some(r) = out.clicked_row {
        actions.push(RunAction::SeekTick(rows[r].capture_tick));
    }
    actions
}
