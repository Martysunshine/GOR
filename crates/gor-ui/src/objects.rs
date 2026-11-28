//! Searchable list of vehicles, landmarks, stops and objects.
//!
//! Clicking a row emits [`UiAction::Select`] and centres the 2D canvas on the
//! item (a view-only change). Every row has a stable accessible name,
//! `"Select <kind> <id>"` (e.g. `"Select vehicle drone-1"`), so tests and
//! screen readers can reach it whatever its visible text.

use crate::actions::UiAction;
use crate::view::ViewState;
use egui::{RichText, ScrollArea, TextEdit, Ui};
use gor_core::geom::PointMm;
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::world::World;

/// Accessible name of the filter field.
pub const FILTER_LABEL: &str = "Filter objects";

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectRow {
    pub selection: Selection,
    /// Group heading the row belongs to.
    pub group: &'static str,
    /// Visible text.
    pub text: String,
    /// Where to centre the canvas.
    pub pos: Option<PointMm>,
    /// Lower-case text the filter matches against.
    haystack: String,
}

/// `"Select vehicle drone-1"`, `"Select entity tower-1"`, ...
pub fn row_label(sel: &Selection) -> String {
    let key = sel.key();
    let (kind, id) = key.split_once(':').unwrap_or(("object", key.as_str()));
    format!("Select {kind} {id}")
}

/// All rows matching `filter` (case-insensitive, on ID, name and kind), in
/// group order: vehicles, landmarks, stops, objects; IDs ascending inside a group.
pub fn object_rows(world: &World, snapshot: &WorldSnapshot, filter: &str) -> Vec<ObjectRow> {
    let mut rows = Vec::new();
    let mut push = |selection: Selection, group: &'static str, id: &str, name: &str, extra: &str, pos: Option<PointMm>| {
        let text = if name.is_empty() { id.to_string() } else { format!("{id} \u{b7} {name}") };
        let haystack = format!("{group} {id} {name} {extra}").to_lowercase();
        rows.push(ObjectRow { selection, group, text, pos, haystack });
    };
    let mut vehicles: Vec<_> = snapshot.vehicles.iter().collect();
    vehicles.sort_by(|a, b| a.id.cmp(&b.id));
    for v in vehicles {
        push(Selection::Vehicle(v.id.clone()), "Vehicles", v.id.as_str(), &v.name, "vehicle", Some(v.pos.xy()));
    }
    for l in world.landmarks.values() {
        let pos = world.terrain.spec().sample_pos(l.sample);
        push(Selection::Landmark(l.id.clone()), "Landmarks", l.id.as_str(), &l.name, "landmark", Some(pos));
    }
    for s in world.stops.values() {
        let pos = world.routes.get(&s.route_id).map(|r| r.point_at(s.chainage_um));
        push(Selection::Stop(s.id.clone()), "Stops", s.id.as_str(), &s.name, "stop", pos);
    }
    for e in world.entities.values() {
        let extra = format!("entity {} {}", e.kind.label(), e.status.label());
        push(Selection::Entity(e.id.clone()), "Objects", e.id.as_str(), &e.name, &extra, Some(e.pos));
    }
    let needle = filter.trim().to_lowercase();
    if !needle.is_empty() {
        rows.retain(|r| needle.split_whitespace().all(|w| r.haystack.contains(w)));
    }
    rows
}

/// The filter field and the list. Returns `Select` when a row is clicked.
pub fn object_list(ui: &mut Ui, world: &World, snapshot: &WorldSnapshot, view: &mut ViewState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.add(
        TextEdit::singleline(&mut view.object_filter)
            .hint_text("Filter by name, ID or kind")
            .desired_width(f32::INFINITY),
    )
    .accessible_name(FILTER_LABEL);
    let rows = object_rows(world, snapshot, &view.object_filter);
    if rows.is_empty() {
        ui.label(RichText::new("No matching objects.").color(crate::theme::TEXT_WEAK));
        return actions;
    }
    ScrollArea::vertical().id_salt("gor.objects").auto_shrink([false, true]).show(ui, |ui| {
        let mut group = "";
        for row in &rows {
            if row.group != group {
                group = row.group;
                ui.add_space(2.0);
                ui.label(RichText::new(group).small().color(crate::theme::TEXT_WEAK));
            }
            let selected = view.selection.as_ref() == Some(&row.selection);
            let r = ui.selectable_label(selected, row.text.as_str()).accessible_name(row_label(&row.selection));
            if r.clicked() {
                actions.push(UiAction::Select(Some(row.selection.clone())));
                if let Some(p) = row.pos {
                    view.camera.centre_on(p.x_mm as f64 / 1_000.0, p.y_mm as f64 / 1_000.0);
                }
            }
        }
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::ids::VehicleId;

    struct State {
        world: World,
        snapshot: WorldSnapshot,
        view: ViewState,
        actions: Vec<UiAction>,
    }

    fn harness() -> Harness<'static, State> {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        Harness::builder().with_size(egui::vec2(320.0, 600.0)).build_ui_state(
            |ui, s: &mut State| {
                let a = object_list(ui, &s.world, &s.snapshot, &mut s.view);
                s.actions.extend(a);
            },
            State { world, snapshot, view: ViewState::default(), actions: Vec::new() },
        )
    }

    #[test]
    fn rows_cover_every_kind_and_filter_by_words() {
        let w = fixture_world();
        let s = fixture_snapshot(&w);
        assert_eq!(object_rows(&w, &s, "").len(), 2 + 2 + 1 + 3);
        let towers = object_rows(&w, &s, "TOWER");
        assert_eq!(towers.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["tower-1 \u{b7} Yard tower", "tower-2 \u{b7} Fallen tower"]);
        assert_eq!(object_rows(&w, &s, "tower fallen").len(), 1);
        assert_eq!(object_rows(&w, &s, "vehicle").len(), 2);
        assert_eq!(row_label(&towers[0].selection), "Select entity tower-1");
    }

    #[test]
    fn typing_in_the_filter_narrows_the_list() {
        let mut h = harness();
        h.get_by_label("Select vehicle drone-1");
        h.get_by_label("Select landmark mast-hill");
        h.get_by_label(FILTER_LABEL).click();
        h.run();
        h.get_by_label(FILTER_LABEL).type_text("rover");
        h.run();
        assert_eq!(h.state().view.object_filter, "rover");
        h.get_by_label("Select vehicle rover-1");
        assert!(h.query_by_label("Select vehicle drone-1").is_none());
        assert!(h.query_by_label("Select landmark mast-hill").is_none());
    }

    #[test]
    fn clicking_a_row_selects_and_centres_on_it() {
        let mut h = harness();
        h.get_by_label("Select vehicle drone-1").click();
        h.run();
        assert_eq!(
            h.state().actions,
            vec![UiAction::Select(Some(Selection::Vehicle(VehicleId::new("drone-1").unwrap())))]
        );
        let c = h.state().view.camera.centre_m;
        assert!((c[0] - 500.257).abs() < 1e-9 && (c[1] - 100.0).abs() < 1e-9);
        // The list never changes the selection itself: the host applies the action.
        assert_eq!(h.state().view.selection, None);
    }
}
