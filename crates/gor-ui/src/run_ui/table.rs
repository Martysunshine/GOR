//! A small virtualised table: fixed column widths, optional sortable header, clickable rows.
//!
//! `egui::Grid` lays out every row every frame; an event log can hold thousands of rows, so rows
//! are drawn with [`egui::ScrollArea::show_rows`] and only the visible ones cost anything.

use egui::{Button, Color32, Label, RichText, ScrollArea, Sense, Shape, Ui};

/// One column.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub title: &'static str,
    pub width: f32,
}

/// How one row is painted.
#[derive(Clone, Copy, Debug, Default)]
pub struct RowStyle {
    /// Background fill, if the row is highlighted.
    pub fill: Option<Color32>,
    /// Draw the text weakly (a row in the future of the replay cursor).
    pub weak: bool,
}

/// What the user did to the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableOutput {
    /// Index (into the displayed rows) of a clicked row.
    pub clicked_row: Option<usize>,
    /// Index of a clicked sortable header cell.
    pub clicked_header: Option<usize>,
}

/// Height of one row in points.
pub const ROW_HEIGHT: f32 = 20.0;

/// Draw the table in the space `ui` has left.
///
/// * `header_text(col)` is the visible header text; with `sortable` the header cells are buttons
///   whose accessible name is `Sort by <title>`.
/// * `cell(row, col)` is the text of a cell; `row_name(row)` the accessible name of the whole row.
#[allow(clippy::too_many_arguments)]
pub fn table(
    ui: &mut Ui,
    id: &'static str,
    cols: &[Column],
    rows: usize,
    sortable: bool,
    header_text: &dyn Fn(usize) -> String,
    style: &dyn Fn(usize) -> RowStyle,
    cell: &dyn Fn(usize, usize) -> String,
    row_name: &dyn Fn(usize) -> String,
) -> TableOutput {
    let mut out = TableOutput::default();
    // The columns have fixed widths; a narrow panel scrolls sideways instead of growing.
    ScrollArea::horizontal().id_salt((id, "sideways")).auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, c) in cols.iter().enumerate() {
                if sortable {
                    let b = ui
                        .add_sized([c.width, ROW_HEIGHT], Button::new(RichText::new(header_text(i)).strong()).frame(false))
                        .accessible_name(format!("Sort by {}", c.title));
                    if b.clicked() {
                        out.clicked_header = Some(i);
                    }
                } else {
                    ui.add_sized([c.width, ROW_HEIGHT], Label::new(RichText::new(header_text(i)).strong()));
                }
            }
        });
        ui.separator();
        ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show_rows(ui, ROW_HEIGHT, rows, |ui, range| {
            for row in range {
                let s = style(row);
                let fill_idx = ui.painter().add(Shape::Noop);
                let inner = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (ci, c) in cols.iter().enumerate() {
                        let mut text = RichText::new(cell(row, ci));
                        if s.weak {
                            text = text.color(crate::theme::TEXT_WEAK);
                        }
                        ui.add_sized([c.width, ROW_HEIGHT], Label::new(text).truncate());
                    }
                });
                let rect = inner.response.rect;
                if let Some(fill) = s.fill {
                    ui.painter().set(fill_idx, Shape::rect_filled(rect, 2.0, fill));
                }
                let click = ui.interact(rect, ui.scope_id().with((id, "row", row)), Sense::click()).accessible_name(row_name(row));
                if click.clicked() {
                    out.clicked_row = Some(row);
                }
            }
        });
    });
    out
}
