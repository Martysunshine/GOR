//! "Compare with parent": added / changed / removed, ordering, route distance, summaries.

use crate::common::*;
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::geom::{PointMm, RectMm};
use gor_core::terrain::ChunkIx;
use gor_core::world::World;
use gor_scenario::{ChangeKind, ChangeSet, Draft, Falloff, NEAR_ROUTE_UM, SegmentSpan, diff};
use std::sync::Arc;

fn edited(base: &World, commands: Vec<gor_scenario::EditCommand>) -> World {
    let mut draft = Draft::new(Arc::new(base.clone()), None);
    for c in commands {
        draft.apply(c).unwrap();
    }
    draft.current().clone()
}

fn storm() -> (World, World) {
    let base = reference_world();
    let after = edited(&base, after_storm(&base));
    (base, after)
}

#[test]
fn identical_worlds_have_an_empty_change_set() {
    let w = reference_world();
    let changes = diff(&w, &w.clone());
    assert!(changes.is_empty());
    assert_eq!(changes.entry_count(), 0);
    assert_eq!(changes.summary_lines(), ["No changes"]);
    assert_eq!(changes, ChangeSet::default());
}

#[test]
fn entities_are_listed_added_then_changed_then_removed_each_sorted_by_id() {
    let base = reference_world();
    let after = edited(
        &base,
        vec![
            set_status("c-1", "tower-valley-yard", EntityStatus::Fallen),
            set_status("c-2", "barrier-yard", EntityStatus::Open),
            remove("c-3", "vy-vacant-house"),
            debris("c-4", "debris-2", PointMm::from_m(30, 30)),
            debris("c-5", "debris-1", PointMm::from_m(40, 30)),
        ],
    );
    let changes = diff(&base, &after);
    let order: Vec<(ChangeKind, &str)> = changes
        .entities
        .iter()
        .map(|e| (e.kind, e.entity_id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (ChangeKind::Added, "debris-1"),
            (ChangeKind::Added, "debris-2"),
            (ChangeKind::Changed, "barrier-yard"),
            (ChangeKind::Changed, "tower-valley-yard"),
            (ChangeKind::Removed, "vy-vacant-house"),
        ]
    );
    // Deterministic: the same comparison gives the same answer, however it is repeated.
    assert_eq!(diff(&base, &after), changes);
    // Reversed, additions become removals and vice versa.
    let back = diff(&after, &base);
    let back_order: Vec<(ChangeKind, &str)> = back
        .entities
        .iter()
        .map(|e| (e.kind, e.entity_id.as_str()))
        .collect();
    assert_eq!(
        back_order,
        [
            (ChangeKind::Added, "vy-vacant-house"),
            (ChangeKind::Changed, "barrier-yard"),
            (ChangeKind::Changed, "tower-valley-yard"),
            (ChangeKind::Removed, "debris-1"),
            (ChangeKind::Removed, "debris-2"),
        ]
    );
}

#[test]
fn a_changed_entity_shows_what_changed_in_words() {
    let (base, after) = storm();
    let changes = diff(&base, &after);
    let tower = changes
        .entities
        .iter()
        .find(|e| e.entity_id.as_str() == "tower-valley-yard")
        .unwrap();
    assert_eq!(tower.kind, ChangeKind::Changed);
    assert_eq!(tower.entity_kind, EntityKind::UtilityTower);
    let lines: Vec<String> = tower.changes.iter().map(|c| c.describe()).collect();
    assert_eq!(lines, ["status: standing \u{2192} fallen"]);
    assert_eq!(
        tower.before.as_ref().unwrap().status,
        EntityStatus::Standing
    );
    assert_eq!(tower.after.as_ref().unwrap().status, EntityStatus::Fallen);

    // A move shows the pose.
    let moved = edited(
        &base,
        vec![move_to(
            "m",
            "tower-valley-yard",
            PointMm::from_m(104, 80),
            Some(90_000),
        )],
    );
    let c = &diff(&base, &moved).entities[0];
    let lines: Vec<String> = c.changes.iter().map(|c| c.describe()).collect();
    assert_eq!(
        lines,
        [
            "pos: (100.0, 80.0) m \u{2192} (104.0, 80.0) m",
            "yaw: 0\u{b0} \u{2192} 90\u{b0}"
        ]
    );
}

#[test]
fn added_and_removed_entries_carry_the_whole_object() {
    let (base, after) = storm();
    let changes = diff(&base, &after);
    let house = changes
        .entities
        .iter()
        .find(|e| e.kind == ChangeKind::Removed)
        .unwrap();
    assert_eq!(house.entity_id.as_str(), "vy-vacant-house");
    assert_eq!(house.name, "Vacant house");
    assert!(house.before.is_some() && house.after.is_none() && house.changes.is_empty());
    let pile = changes
        .entities
        .iter()
        .find(|e| e.kind == ChangeKind::Added)
        .unwrap();
    assert_eq!(pile.entity_id.as_str(), "debris-1");
    assert!(pile.before.is_none() && pile.after.is_some());
}

#[test]
fn route_distance_is_the_nearest_chainage_within_200_m_else_none() {
    let (base, after) = storm();
    let changes = diff(&base, &after);
    let dist = |id: &str| {
        changes
            .entities
            .iter()
            .find(|e| e.entity_id.as_str() == id)
            .unwrap()
            .route_distance_um
    };
    // Vertex 41 is at x = 0, so x metres east of it is chainage 41,000 m + x.
    assert_eq!(dist("tower-valley-yard"), Some(41_100_000_000));
    assert_eq!(dist("vy-vacant-house"), Some(41_160_000_000)); // a removed object uses the world it was in
    assert_eq!(dist("debris-1"), Some(41_110_000_000));

    // The same objects, with the road 400 m away from the terrain: nothing is "on the road".
    let far = build(2, -400_000, rolling);
    let far_after = edited(
        &far,
        vec![
            set_status("c", "tower-valley-yard", EntityStatus::Fallen),
            remove("r", "vy-vacant-house"),
        ],
    );
    for e in diff(&far, &far_after).entities {
        assert_eq!(e.route_distance_um, None, "{}", e.entity_id);
    }
}

#[test]
fn the_200_m_limit_is_inclusive() {
    assert_eq!(NEAR_ROUTE_UM, 200_000_000);
    // Road at y = -136 m. The tower moved to y = 64 m is exactly 200 m away; one millimetre more is not.
    let base = build(2, -136_000, rolling);
    let at = |y_mm: i64| {
        let after = edited(
            &base,
            vec![move_to(
                "m",
                "tower-valley-yard",
                PointMm::new(100_000, y_mm),
                None,
            )],
        );
        diff(&base, &after).entities[0].route_distance_um
    };
    assert_eq!(at(64_000), Some(41_100_000_000));
    assert_eq!(at(64_001), None);
    assert_eq!(at(63_999), Some(41_100_000_000));
}

#[test]
fn a_closure_lists_its_segment_range_route_and_start() {
    let (base, after) = storm();
    let changes = diff(&base, &after);
    assert_eq!(changes.closures.len(), 1);
    let c = &changes.closures[0];
    assert_eq!(c.kind, ChangeKind::Added, "a new closure is an added entry");
    assert_eq!(c.segment_id.as_str(), "seg-041");
    assert_eq!(
        c.span,
        Some(SegmentSpan {
            route_id: gor_core::ids::RouteId::new("ridge-road").unwrap(),
            start_um: 41_000_000_000,
            end_um: 42_000_000_000
        })
    );
    assert_eq!(c.route_distance_um, Some(41_000_000_000));

    // Reopening is the mirror image: a removed entry.
    let reopened = diff(&after, &base);
    assert_eq!(reopened.closures[0].kind, ChangeKind::Removed);
    assert_eq!(reopened.closures[0].span, c.span);
}

#[test]
fn closures_are_sorted_closed_first_then_reopened_each_by_segment_id() {
    let mut base = reference_world();
    base.closed_segments.insert(sid("seg-010"));
    base.closed_segments.insert(sid("seg-002"));
    let after = edited(
        &base,
        vec![
            close("a", "seg-041"),
            close("b", "seg-005"),
            reopen("c", "seg-010"),
            reopen("d", "seg-002"),
        ],
    );
    let changes = diff(&base, &after);
    let order: Vec<(ChangeKind, &str)> = changes
        .closures
        .iter()
        .map(|c| (c.kind, c.segment_id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (ChangeKind::Added, "seg-005"),
            (ChangeKind::Added, "seg-041"),
            (ChangeKind::Removed, "seg-002"),
            (ChangeKind::Removed, "seg-010"),
        ]
    );
    assert_eq!(
        diff(&base, &after).summary_lines(),
        [
            "2 segments closed (seg-005, 5.000\u{2013}6.000 km; seg-041, 41.000\u{2013}42.000 km), 2 segments reopened (seg-002, 2.000\u{2013}3.000 km; seg-010, 10.000\u{2013}11.000 km)"
        ]
    );
}

#[test]
fn the_terrain_entry_counts_samples_chunks_bounds_and_the_extremes() {
    let (base, after) = storm();
    let t = diff(&base, &after).terrain.unwrap();
    assert_eq!(t.samples_changed, 21);
    assert_eq!((t.raised, t.lowered), (21, 0));
    assert_eq!(t.chunks, [ChunkIx::new(0, 0), ChunkIx::new(1, 0)]);
    // Samples 6..=10 by 2..=6 (+-2 cells of 16 m around sample (8, 4)).
    assert_eq!(
        t.bounds,
        RectMm {
            min: PointMm::new(96_000, 32_000),
            max: PointMm::new(160_000, 96_000)
        }
    );
    assert_eq!(t.max_delta_mm, 1_500);
    assert_eq!(t.min_delta_mm, 200);
    // The middle of the patch is (128 m, 64 m): on the road's chainage 41,128 m.
    assert_eq!(t.route_distance_um, Some(41_128_000_000));
}

#[test]
fn a_shared_edge_sample_is_counted_once() {
    let base = reference_world();
    // Radius 16 m flat at the seam: centre (8,4) plus (7,4), (9,4), (8,3), (8,5): five samples, two of them on the seam column.
    let after = edited(
        &base,
        vec![plan(
            &base,
            "p",
            PointMm::from_m(128, 64),
            16_000,
            1_000,
            Falloff::Flat,
        )],
    );
    let t = diff(&base, &after).terrain.unwrap();
    assert_eq!(t.samples_changed, 5);
    assert_eq!(t.chunks.len(), 2);
}

#[test]
fn terrain_summaries_say_raised_lowered_or_reshaped() {
    let base = reference_world();
    let lowered = edited(
        &base,
        vec![plan(
            &base,
            "p",
            PointMm::from_m(64, 64),
            32_000,
            -1_000,
            Falloff::Flat,
        )],
    );
    assert_eq!(
        diff(&base, &lowered).summary_lines(),
        ["terrain lowered: 13 samples in 1 chunk"]
    );
    let both = edited(
        &base,
        vec![
            plan(
                &base,
                "p",
                PointMm::from_m(64, 64),
                16_000,
                1_000,
                Falloff::Flat,
            ),
            plan(
                &base,
                "q",
                PointMm::from_m(112, 64),
                16_000,
                -1_000,
                Falloff::Flat,
            ),
        ],
    );
    let t = diff(&base, &both).terrain.unwrap();
    assert!(t.raised > 0 && t.lowered > 0);
    assert!(
        diff(&base, &both).summary_lines()[0].starts_with("terrain reshaped: "),
        "{:?}",
        diff(&base, &both).summary_lines()
    );
}

#[test]
fn entity_summaries_pick_the_right_verb() {
    let base = reference_world();
    let line = |commands: Vec<gor_scenario::EditCommand>| {
        diff(&base, &edited(&base, commands)).summary_lines()
    };
    assert_eq!(
        line(vec![set_status(
            "a",
            "tower-valley-yard",
            EntityStatus::Fallen
        )]),
        ["1 object toppled"]
    );
    assert_eq!(
        line(vec![set_status("a", "barrier-yard", EntityStatus::Open)]),
        ["1 object status changed"]
    );
    assert_eq!(
        line(vec![move_to(
            "a",
            "barrier-yard",
            PointMm::from_m(10, 10),
            None
        )]),
        ["1 object moved"]
    );
    assert_eq!(
        line(vec![
            remove("a", "vy-vacant-house"),
            remove("b", "barrier-yard")
        ]),
        ["2 objects removed"]
    );
    assert_eq!(
        line(vec![
            debris("a", "debris-1", PointMm::from_m(10, 10)),
            debris("b", "debris-2", PointMm::from_m(20, 10)),
            set_status("c", "tower-valley-yard", EntityStatus::Fallen),
        ]),
        ["1 object toppled, 2 added"]
    );
    assert_eq!(
        line(vec![close("a", "seg-003")]),
        ["1 segment closed (seg-003, 3.000\u{2013}4.000 km)"]
    );
}

#[test]
fn undoing_everything_leaves_an_empty_change_summary() {
    let base = Arc::new(reference_world());
    let mut draft = Draft::new(base.clone(), None);
    for cmd in after_storm(&base) {
        draft.apply(cmd).unwrap();
    }
    assert_eq!(draft.changes().entry_count(), 3 + 1 + 1);
    while draft.undo().is_some() {}
    assert!(draft.changes().is_empty());
    assert_eq!(draft.changes().summary_lines(), ["No changes"]);
}

#[test]
fn the_change_set_serialises_as_integers_only() {
    let (base, after) = storm();
    gor_core::canon::to_canonical_bytes(&diff(&base, &after)).unwrap();
}
