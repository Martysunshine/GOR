//! Small form helpers shared by the profile and run-setup screens.
//!
//! A form row is three cells in an [`egui::Grid`]: the label, the field (labelled for assistive
//! technology and for tests) and the field-level errors, so an error always sits **beside** the
//! field it is about.

use crate::theme;
use egui::{ComboBox, Response, RichText, TextEdit, Ui};

/// Width of a numeric text field.
pub const FIELD_WIDTH: f32 = 140.0;

/// The errors of one field, drawn small and red in the third cell of the row.
pub fn error_cell(ui: &mut Ui, errors: &[String]) {
    if errors.is_empty() {
        return;
    }
    ui.vertical(|ui| {
        for e in errors {
            ui.label(RichText::new(e.as_str()).small().color(theme::ERROR));
        }
    });
}

/// A labelled single-line text field in a grid row. Returns the field's response.
pub fn text_row(ui: &mut Ui, label: &str, text: &mut String, hint: &str, errors: &[String]) -> Response {
    text_row_named(ui, label, label, text, hint, errors)
}

/// Like [`text_row`] with an accessible name that differs from the visible label (a row that
/// repeats per vehicle names its vehicle).
pub fn text_row_named(ui: &mut Ui, label: &str, name: &str, text: &mut String, hint: &str, errors: &[String]) -> Response {
    let l = ui.label(label);
    let mut r = ui.add(TextEdit::singleline(text).hint_text(hint).desired_width(FIELD_WIDTH));
    if name == label {
        r = r.labelled_by(l.id);
    }
    let r = r.accessible_name(name);
    error_cell(ui, errors);
    ui.end_row();
    r
}

/// A labelled combo box over `(value, text)` options in a grid row. `current` is the selected
/// value; `selected_text` is shown. Returns the newly chosen value, if any.
pub fn combo_row<T: PartialEq + Clone>(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    selected_text: &str,
    current: Option<&T>,
    options: &[(T, String)],
    errors: &[String],
) -> Option<T> {
    combo_row_named(ui, salt, label, label, selected_text, current, options, errors)
}

/// Like [`combo_row`] with a separate accessible name.
#[allow(clippy::too_many_arguments)]
pub fn combo_row_named<T: PartialEq + Clone>(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    name: &str,
    selected_text: &str,
    current: Option<&T>,
    options: &[(T, String)],
    errors: &[String],
) -> Option<T> {
    let l = ui.label(label);
    let mut chosen = None;
    let r = combo(ui, salt, name, selected_text, current, options, &mut chosen);
    if name == label {
        r.labelled_by(l.id);
    }
    error_cell(ui, errors);
    ui.end_row();
    chosen
}

/// A combo box without a grid row (the caller lays it out). `label` is its accessible name.
pub fn combo<T: PartialEq + Clone>(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    selected_text: &str,
    current: Option<&T>,
    options: &[(T, String)],
    chosen: &mut Option<T>,
) -> Response {
    let r = ComboBox::from_id_salt(salt).selected_text(selected_text).width(FIELD_WIDTH + 40.0).show_ui(ui, |ui| {
        for (value, text) in options {
            let selected = current == Some(value);
            if ui.selectable_label(selected, text.as_str()).clicked() && !selected {
                *chosen = Some(value.clone());
            }
        }
    });
    r.response.accessible_name(label)
}

/// A weak explanatory line.
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_WEAK));
}

/// A small coloured badge such as `unknown`.
pub fn badge(ui: &mut Ui, text: &str, color: egui::Color32) -> Response {
    ui.label(RichText::new(text).strong().color(color).background_color(egui::Color32::from_black_alpha(90)))
}
