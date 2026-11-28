//! Edit consistency (brief 02): picking, rendering and collision identify the
//! same surviving objects after edit, undo, redo and reload.

use crate::common::*;
use gor_core::entity::EntityStatus;
use gor_core::geom::PointMm;
use gor_core::ids::EntityId;
use gor_core::world::World;
use gor_scenario::queries::{
    ColliderFootprint, collider_footprint, collider_ids, colliders_at, pick_at, pickable_ids,
    renderable_ids,
};
use gor_scenario::{Draft, Revision};
use std::sync::Arc;

fn house() -> EntityId {
    eid("vy-vacant-house")
}

/// Pickable and renderable are one set; colliders are that set minus open barriers.
fn assert_consistent(w: &World) {
    let pick = pickable_ids(w);
    let render = renderable_ids(w);
    let collide = collider_ids(w);
    let all: Vec<EntityId> = w.entities.keys().cloned().collect();
    assert_eq!(pick, all);
    assert_eq!(render, all);
    let expected: Vec<EntityId> = w
        .entities
        .values()
        .filter(|e| e.is_obstacle())
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(collide, expected);
    assert!(
        collide.iter().all(|id| pick.contains(id)),
        "every collider can be picked and is drawn"
    );
}

fn in_all_three(w: &World, id: &EntityId) -> bool {
    pickable_ids(w).contains(id) && renderable_ids(w).contains(id) && collider_ids(w).contains(id)
}

fn in_none(w: &World, id: &EntityId) -> bool {
    !pickable_ids(w).contains(id)
        && !renderable_ids(w).contains(id)
        && !collider_ids(w).contains(id)
}

#[test]
fn a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay() {
    let base = Arc::new(reference_world());
    assert!(in_all_three(&base, &house()));
    assert_consistent(&base);

    let mut draft = Draft::new(base.clone(), None);
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
    }
    // After the edits.
    assert!(in_none(draft.current(), &house()), "edit");
    assert_consistent(draft.current());
    // After undo of everything the house is back in all three.
    let revision = Revision::from_draft(&draft, rid("after-storm"), "After storm");
    for _ in 0..5 {
        draft.undo().unwrap();
        assert_consistent(draft.current());
    }
    assert!(in_all_three(draft.current(), &house()), "undo");
    // After redo it is gone again.
    for _ in 0..5 {
        draft.redo().unwrap();
        assert_consistent(draft.current());
    }
    assert!(in_none(draft.current(), &house()), "redo");
    // And after reload (replay of the saved revision on a fresh base).
    let reloaded = Revision::from_json(&revision.to_json_pretty())
        .unwrap()
        .replay(&reference_world())
        .unwrap();
    assert!(in_none(&reloaded, &house()), "replay");
    assert_consistent(&reloaded);
    assert_eq!(pickable_ids(&reloaded), pickable_ids(draft.current()));
    assert_eq!(renderable_ids(&reloaded), renderable_ids(draft.current()));
    assert_eq!(collider_ids(&reloaded), collider_ids(draft.current()));
}

#[test]
fn the_deleted_house_leaves_no_invisible_collider_under_its_footprint() {
    let base = reference_world();
    // A point inside the house's footprint (its position is (160, 96) m, 10 m x 8 m).
    let inside = PointMm::new(161_000, 96_000);
    assert_eq!(colliders_at(&base, inside), [house()]);
    assert_eq!(pick_at(&base, inside), [house()]);
    let mut draft = Draft::new(Arc::new(base), None);
    draft.apply(remove("c", "vy-vacant-house")).unwrap();
    assert!(colliders_at(draft.current(), inside).is_empty());
    assert!(pick_at(draft.current(), inside).is_empty());
    draft.undo().unwrap();
    assert_eq!(colliders_at(draft.current(), inside), [house()]);
}

#[test]
fn a_fallen_tower_is_renderable_and_a_collider_with_its_toppled_footprint() {
    let base = Arc::new(reference_world());
    let tower = eid("tower-valley-yard");
    let along_the_fall = PointMm::from_m(115, 80); // 15 m east of the tower, inside the 30 m it lies along

    // Standing: a thin collider. Nothing is there 15 m away.
    assert!(collider_ids(&base).contains(&tower));
    assert!(colliders_at(&base, along_the_fall).is_empty());
    let standing = collider_footprint(&base, &tower).unwrap();
    assert_eq!((standing.min_x_mm, standing.max_x_mm), (-400, 400));

    let mut draft = Draft::new(base.clone(), None);
    draft
        .apply(set_status("c", "tower-valley-yard", EntityStatus::Fallen))
        .unwrap();
    let w = draft.current();
    assert!(pickable_ids(w).contains(&tower));
    assert!(renderable_ids(w).contains(&tower));
    assert!(collider_ids(w).contains(&tower));
    assert_eq!(
        colliders_at(w, along_the_fall),
        std::slice::from_ref(&tower)
    );
    let fallen = collider_footprint(w, &tower).unwrap();
    assert_eq!(
        fallen,
        ColliderFootprint {
            id: tower.clone(),
            pos: PointMm::from_m(100, 80),
            yaw_mdeg: 0,
            min_x_mm: 0,
            min_y_mm: -400,
            max_x_mm: 30_000,
            max_y_mm: 400
        }
    );
    // Standing it back up shrinks the footprint again.
    draft.undo().unwrap();
    assert!(colliders_at(draft.current(), along_the_fall).is_empty());
}

#[test]
fn an_open_barrier_is_renderable_and_pickable_but_not_a_collider() {
    let base = Arc::new(reference_world());
    let barrier = eid("barrier-yard");
    assert!(in_all_three(&base, &barrier));
    let mut draft = Draft::new(base, None);
    draft
        .apply(set_status("c", "barrier-yard", EntityStatus::Open))
        .unwrap();
    let w = draft.current();
    assert!(pickable_ids(w).contains(&barrier));
    assert!(renderable_ids(w).contains(&barrier));
    assert!(!collider_ids(w).contains(&barrier));
    assert!(collider_footprint(w, &barrier).is_none());
    assert_consistent(w);
    draft.undo().unwrap();
    assert!(collider_ids(draft.current()).contains(&barrier));
}

#[test]
fn debris_is_its_own_object_that_can_be_added_and_cleared() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    let id = draft.new_entity_id(gor_core::entity::EntityKind::Debris);
    draft
        .apply(debris("c-1", id.as_str(), PointMm::from_m(110, 72)))
        .unwrap();
    let w = draft.current();
    assert!(in_all_three(w, &id));
    // Adding debris touches no other object.
    assert_eq!(
        w.entities[&eid("tower-valley-yard")],
        base.entities[&eid("tower-valley-yard")]
    );
    assert_eq!(w.entities[&house()], base.entities[&house()]);
    // Clearing it removes only the debris.
    draft.apply(remove("c-2", id.as_str())).unwrap();
    assert!(in_none(draft.current(), &id));
    assert!(in_all_three(draft.current(), &house()));
    assert_consistent(draft.current());
}

#[test]
fn the_three_lists_stay_equal_by_construction_through_every_edit() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    assert_consistent(draft.current());
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
        assert_consistent(draft.current());
    }
    draft
        .apply(set_status("o", "barrier-yard", EntityStatus::Open))
        .unwrap();
    assert_consistent(draft.current());
    while draft.undo().is_some() {
        assert_consistent(draft.current());
    }
    while draft.redo().is_some() {
        assert_consistent(draft.current());
    }
}
