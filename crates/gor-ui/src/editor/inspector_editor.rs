//! Editing the selected object (or road segment): position, heading, status,
//! Topple and Remove. Every field shows its own validation error beside it.

use super::fields::{emit_validated, errors_beside, range_text};
use super::{EditorAction, EditorState, EditorView};
use crate::format;
use crate::theme;
use egui::{Button, ComboBox, Key, RichText, TextEdit, Ui};
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::ids::SegmentId;
use gor_core::snapshot::Selection;
use gor_core::units::{format_decimal, parse_decimal};
use gor_scenario::{EditCommand, FieldError};

/// Accessible names of the fields.
pub const POS_X_LABEL: &str = "Position x (m)";
pub const POS_Y_LABEL: &str = "Position y (m)";
pub const YAW_LABEL: &str = "Yaw (deg)";
pub const STATUS_LABEL: &str = "Object status";
pub const APPLY_POSITION: &str = "Apply position";
pub const APPLY_HEADING: &str = "Apply heading";
pub const TOPPLE: &str = "Topple";
pub const REMOVE: &str = "Remove";

/// `"10.000 m x 8.000 m x 6.000 m"` or the mast / pile equivalent.
pub fn size_text(shape: &Shape) -> String {
    let m = format::mm_as_m3;
    match shape {
        Shape::Box { length_mm, width_mm, height_mm } | Shape::Asset { length_mm, width_mm, height_mm, .. } => {
            format!("{} m x {} m x {} m", m(*length_mm), m(*width_mm), m(*height_mm))
        }
        Shape::Mast { height_mm, radius_mm } => format!("height {} m, radius {} m", m(*height_mm), m(*radius_mm)),
        Shape::Pile { radius_mm, height_mm } => format!("radius {} m, height {} m", m(*radius_mm), m(*height_mm)),
    }
}

/// Reload the text buffers when another object is selected or its pose changed.
fn sync_buffers(st: &mut EditorState, e: &Entity) {
    let pose = (e.pos, e.yaw_mdeg);
    let b = &mut st.pose;
    if b.entity.as_ref() != Some(&e.id) || b.loaded != Some(pose) {
        b.entity = Some(e.id.clone());
        b.loaded = Some(pose);
        b.x = format_decimal(e.pos.x_mm, 3, 3);
        b.y = format_decimal(e.pos.y_mm, 3, 3);
        b.yaw = format_decimal(i64::from(e.yaw_mdeg), 3, 3);
    }
}

fn parse_pos(st: &EditorState) -> Result<PointMm, FieldError> {
    let parse = |axis: &str, text: &str| {
        parse_decimal(text.trim(), 3).map_err(|e| FieldError::new("pos", format!("{axis}: {e}")))
    };
    Ok(PointMm::new(parse("x", &st.pose.x)?, parse("y", &st.pose.y)?))
}

fn parse_yaw(st: &EditorState) -> Result<i32, FieldError> {
    let mdeg = parse_decimal(st.pose.yaw.trim(), 3)
        .map_err(|e| FieldError::new("yaw_mdeg", format!("yaw '{}' is not a number of degrees (up to 3 decimals): {e}", st.pose.yaw.trim())))?;
    // Out-of-range values are left for validate_command to name precisely.
    Ok(i32::try_from(mdeg).unwrap_or(i32::MAX))
}

/// Whether `text` is a heading the scenario accepts: 0 up to (not including) 360 degrees.
fn yaw_text_is_valid(text: &str) -> bool {
    parse_decimal(text.trim(), 3).is_ok_and(|mdeg| (0..360_000).contains(&mdeg))
}

/// The editor inspector. `selection` is the shared selection of the map.
pub fn inspector_editor(ui: &mut Ui, ev: &EditorView, selection: Option<&Selection>, st: &mut EditorState) -> Vec<EditorAction> {
    let mut out = Vec::new();
    ui.heading("Edit object");
    match selection {
        Some(Selection::Entity(id)) => match ev.world.entities.get(id) {
            Some(e) => {
                let e = e.clone();
                entity_editor(ui, ev, &e, st, &mut out);
            }
            None => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Object {id} is not in this draft."));
                    errors_beside(ui, st, &["entity_id"]);
                });
            }
        },
        Some(Selection::Segment(id)) => segment_editor(ui, ev, id, st, &mut out),
        _ => {
            ui.label(RichText::new("Select an object or a road segment to edit it.").color(theme::TEXT_WEAK));
        }
    }
    out
}

fn entity_editor(ui: &mut Ui, ev: &EditorView, e: &Entity, st: &mut EditorState, out: &mut Vec<EditorAction>) {
    sync_buffers(st, e);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("ID").color(theme::TEXT_WEAK));
        ui.label(RichText::new(e.id.as_str()).monospace());
        errors_beside(ui, st, &["entity_id", "id"]);
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Kind").color(theme::TEXT_WEAK));
        ui.label(e.kind.label());
        if !e.name.is_empty() {
            ui.label(RichText::new(format!("\u{b7} {}", e.name)).color(theme::TEXT_WEAK));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Size").color(theme::TEXT_WEAK));
        ui.label(size_text(&e.shape));
        errors_beside(ui, st, &["shape"]);
    });

    // Position.
    let mut apply_pos = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Position");
        ui.label("x");
        let rx = ui.add(TextEdit::singleline(&mut st.pose.x).desired_width(84.0)).accessible_name(POS_X_LABEL);
        ui.label("y");
        let ry = ui.add(TextEdit::singleline(&mut st.pose.y).desired_width(84.0)).accessible_name(POS_Y_LABEL);
        let enter = (rx.lost_focus() || ry.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
        apply_pos = ui.button(APPLY_POSITION).clicked() || enter;
        errors_beside(ui, st, &["pos"]);
    });
    if apply_pos {
        match parse_pos(st) {
            Err(err) => st.errors = vec![err],
            Ok(pos) if pos == e.pos => st.errors.clear(),
            Ok(pos) => {
                let cmd = EditCommand::MoveEntity {
                    command_id: (ev.next_command_id)(0),
                    entity_id: e.id.clone(),
                    pos,
                    yaw_mdeg: None,
                };
                emit_validated(ev, st, cmd, out);
            }
        }
    }

    // Heading.
    let mut apply_yaw = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Yaw");
        let r = ui.add(TextEdit::singleline(&mut st.pose.yaw).desired_width(84.0)).accessible_name(YAW_LABEL);
        if r.changed() && yaw_text_is_valid(&st.pose.yaw) {
            // The text now says something acceptable: a stale yaw error must not outlive it.
            st.errors.retain(|e| e.field != "yaw_mdeg");
        }
        ui.label("deg");
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        apply_yaw = ui.button(APPLY_HEADING).clicked() || enter;
        errors_beside(ui, st, &["yaw_mdeg"]);
    });
    if apply_yaw {
        match parse_yaw(st) {
            Err(err) => st.errors = vec![err],
            Ok(yaw) if yaw == e.yaw_mdeg => st.errors.clear(),
            Ok(yaw) => {
                let cmd = EditCommand::MoveEntity {
                    command_id: (ev.next_command_id)(0),
                    entity_id: e.id.clone(),
                    pos: e.pos,
                    yaw_mdeg: Some(yaw),
                };
                emit_validated(ev, st, cmd, out);
            }
        }
    }

    // Status: only what this kind supports is offered.
    let mut chosen: Option<EntityStatus> = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Status");
        ComboBox::from_id_salt("gor.editor.status")
            .selected_text(e.status.label())
            .show_ui(ui, |ui| {
                for s in e.kind.supported_statuses() {
                    if ui.selectable_label(*s == e.status, s.label()).clicked() && *s != e.status {
                        chosen = Some(*s);
                    }
                }
            })
            .response
            .accessible_name(STATUS_LABEL);
        errors_beside(ui, st, &["status"]);
    });
    if let Some(status) = chosen {
        let cmd = EditCommand::SetEntityStatus { command_id: (ev.next_command_id)(0), entity_id: e.id.clone(), status };
        emit_validated(ev, st, cmd, out);
    }

    // Quick actions.
    ui.horizontal_wrapped(|ui| {
        if e.kind == EntityKind::UtilityTower {
            let can = e.status != EntityStatus::Fallen;
            let topple = ui
                .add_enabled(can, Button::new(TOPPLE))
                .on_hover_text("Set the tower's status to fallen: it lies down and blocks its footprint.")
                .on_disabled_hover_text("This tower is already fallen.");
            if topple.clicked() {
                let cmd = EditCommand::SetEntityStatus {
                    command_id: (ev.next_command_id)(0),
                    entity_id: e.id.clone(),
                    status: EntityStatus::Fallen,
                };
                emit_validated(ev, st, cmd, out);
            }
        }
        if ui.button(REMOVE).on_hover_text("Delete this object. Its selectable and collision geometry go with it.").clicked() {
            let cmd = EditCommand::RemoveEntity { command_id: (ev.next_command_id)(0), entity_id: e.id.clone() };
            emit_validated(ev, st, cmd, out);
        }
    });
}

fn segment_editor(ui: &mut Ui, ev: &EditorView, id: &SegmentId, st: &mut EditorState, out: &mut Vec<EditorAction>) {
    let Some((route, index)) = ev.world.route_of_segment(id) else {
        ui.label(format!("Segment {id} is not on any route."));
        return;
    };
    let (a, b) = route.segment_range_um(index);
    let closed = ev.world.is_segment_closed(id);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Segment").color(theme::TEXT_WEAK));
        ui.label(RichText::new(id.as_str()).monospace());
        ui.label(range_text(a, b));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Road").color(theme::TEXT_WEAK));
        ui.label(if closed { "Closed" } else { "Open" });
    });
    ui.horizontal_wrapped(|ui| {
        let close = ui.add_enabled(!closed, Button::new("Close this segment"));
        if close.clicked() {
            let cmd = EditCommand::CloseSegment { command_id: (ev.next_command_id)(0), segment_id: id.clone() };
            emit_validated(ev, st, cmd, out);
        }
        let reopen = ui.add_enabled(closed, Button::new("Reopen this segment"));
        if reopen.clicked() {
            let cmd = EditCommand::ReopenSegment { command_id: (ev.next_command_id)(0), segment_id: id.clone() };
            emit_validated(ev, st, cmd, out);
        }
    });
}
