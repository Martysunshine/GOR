//! Brush planning: determinism, falloff shapes, snapping, clamping, limits.

use crate::common::*;
use gor_core::geom::PointMm;
use gor_core::terrain::{ChunkIx, SampleIx};
use gor_core::world::World;
use gor_scenario::{Applied, Draft, EditCommand, Falloff, SampleChange, plan_brush};
use std::sync::Arc;

fn changes_of(cmd: &EditCommand) -> &[SampleChange] {
    match cmd {
        EditCommand::TerrainPatch { changes, .. } => changes,
        other => panic!("not a patch: {other:?}"),
    }
}

/// Squared distance, in mm^2, from the lattice sample to `center`.
fn d2(ix: SampleIx, center: PointMm) -> i128 {
    let dx = i128::from(ix.i * CELL_MM - center.x_mm);
    let dy = i128::from(ix.j * CELL_MM - center.y_mm);
    dx * dx + dy * dy
}

fn dq(c: &SampleChange) -> i64 {
    i64::from(c.new_q) - i64::from(c.old_q)
}

const CENTER: PointMm = PointMm::from_m(128, 64);
const RADIUS: i64 = 48_000;

#[test]
fn the_same_brush_twice_gives_byte_identical_json() {
    let w = reference_world();
    for falloff in [Falloff::Flat, Falloff::Linear, Falloff::Smooth] {
        let a = serde_json::to_string(&plan(&w, "p", CENTER, RADIUS, 1_500, falloff)).unwrap();
        let b = serde_json::to_string(&plan(&w, "p", CENTER, RADIUS, 1_500, falloff)).unwrap();
        assert_eq!(a, b, "{falloff:?}");
        assert!(!a.contains('.'), "integers only: {a}");
    }
}

#[test]
fn the_patch_stores_the_brush_footprint_and_the_exact_samples() {
    let w = reference_world();
    let cmd = plan(&w, "p", CENTER, RADIUS, 1_500, Falloff::Smooth);
    match &cmd {
        EditCommand::TerrainPatch {
            command_id,
            footprint,
            changes,
        } => {
            assert_eq!(command_id, &cid("p"));
            assert_eq!(
                (footprint.center, footprint.radius_mm, footprint.delta_mm),
                (CENTER, RADIUS, 1_500)
            );
            assert_eq!(footprint.falloff, Falloff::Smooth);
            for c in changes {
                assert_eq!(
                    c.old_q,
                    w.terrain.height_q(c.ix).unwrap(),
                    "old values are the real ones"
                );
                assert_ne!(c.old_q, c.new_q, "unchanged samples are skipped");
            }
            // Sorted, so the JSON never depends on iteration order.
            assert!(changes.windows(2).all(|p| p[0].ix < p[1].ix));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn flat_gives_every_sample_inside_the_circle_the_full_delta_and_nothing_outside() {
    let w = reference_world();
    let cmd = plan(&w, "p", CENTER, RADIUS, 1_500, Falloff::Flat);
    let r2 = i128::from(RADIUS) * i128::from(RADIUS);
    let changes = changes_of(&cmd);
    assert_eq!(
        changes.len(),
        29,
        "lattice points within 3 cells of the centre"
    );
    for c in changes {
        assert!(d2(c.ix, CENTER) <= r2);
        assert_eq!(dq(c), 15);
    }
    // Nothing outside the radius is touched, including a ring just beyond it.
    let mut draft = Draft::new(Arc::new(w.clone()), None);
    draft.apply(cmd).unwrap();
    for i in 0..=16 {
        for j in 0..=8 {
            let ix = SampleIx::new(i, j);
            if d2(ix, CENTER) > r2 {
                assert_eq!(
                    draft.current().terrain.height_q(ix),
                    w.terrain.height_q(ix),
                    "{ix:?}"
                );
            }
        }
    }
}

#[test]
fn linear_and_smooth_give_the_centre_the_full_delta_and_fade_to_nothing_at_the_edge() {
    let w = reference_world();
    for falloff in [Falloff::Linear, Falloff::Smooth] {
        let cmd = plan(&w, "p", CENTER, RADIUS, 1_500, falloff);
        let changes = changes_of(&cmd);
        let r2 = i128::from(RADIUS) * i128::from(RADIUS);
        let centre = changes
            .iter()
            .find(|c| c.ix == SampleIx::new(8, 4))
            .unwrap();
        assert_eq!(
            dq(centre),
            15,
            "{falloff:?}: the centre gets the full delta"
        );
        // Samples exactly on the rim have weight zero, so they are skipped.
        assert!(
            changes.iter().all(|c| d2(c.ix, CENTER) < r2),
            "{falloff:?}: no change on the rim"
        );
        // The change never grows with distance.
        let mut by_distance: Vec<(i128, i64)> =
            changes.iter().map(|c| (d2(c.ix, CENTER), dq(c))).collect();
        by_distance.sort();
        assert!(
            by_distance.windows(2).all(|p| p[0].1 >= p[1].1),
            "{falloff:?}: {by_distance:?}"
        );
        // The outermost kept samples are small next to the centre.
        assert!(
            by_distance.last().unwrap().1 <= 4,
            "{falloff:?}: {by_distance:?}"
        );
        assert!(changes.len() < 29);
    }
}

#[test]
fn flat_includes_the_rim_that_linear_and_smooth_leave_out() {
    let w = reference_world();
    let rim = [
        SampleIx::new(5, 4),
        SampleIx::new(11, 4),
        SampleIx::new(8, 1),
        SampleIx::new(8, 7),
    ];
    let flat = plan(&w, "p", CENTER, RADIUS, 1_500, Falloff::Flat);
    for ix in rim {
        assert!(
            changes_of(&flat).iter().any(|c| c.ix == ix),
            "flat includes {ix:?}"
        );
        for falloff in [Falloff::Linear, Falloff::Smooth] {
            let cmd = plan(&w, "p", CENTER, RADIUS, 1_500, falloff);
            assert!(
                !changes_of(&cmd).iter().any(|c| c.ix == ix),
                "{falloff:?} leaves out {ix:?}"
            );
        }
    }
}

#[test]
fn half_way_out_linear_and_smooth_both_give_half_the_delta_rounded_up() {
    // d = r / 2: weight exactly 1/2, so 7.5 quanta, which ties away from zero to 8.
    let w = reference_world();
    // A brush of radius 32 m makes 16 m (one cell) exactly half way.
    for falloff in [Falloff::Linear, Falloff::Smooth] {
        let cmd = plan(&w, "p", CENTER, 32_000, 1_500, falloff);
        let at = |i: i64, j: i64| {
            changes_of(&cmd)
                .iter()
                .find(|c| c.ix == SampleIx::new(i, j))
                .map(dq)
        };
        assert_eq!(at(8, 4), Some(15));
        assert_eq!(
            at(9, 4),
            Some(8),
            "{falloff:?}: 7.5 quanta ties away from zero"
        );
        assert_eq!(at(7, 4), Some(8));
        assert_eq!(at(8, 5), Some(8));
        assert_eq!(at(10, 4), None, "the rim");
    }
    // Lowering mirrors raising exactly (ties away from zero, not toward positive).
    let down = plan(&w, "p", CENTER, 32_000, -1_500, Falloff::Linear);
    assert_eq!(
        changes_of(&down)
            .iter()
            .find(|c| c.ix == SampleIx::new(9, 4))
            .map(dq),
        Some(-8)
    );
}

#[test]
fn linear_and_smooth_differ_where_they_should() {
    let w = reference_world();
    let linear = plan(&w, "p", CENTER, RADIUS, 1_500, Falloff::Linear);
    let smooth = plan(&w, "p", CENTER, RADIUS, 1_500, Falloff::Smooth);
    let at = |cmd: &EditCommand, i: i64, j: i64| {
        changes_of(cmd)
            .iter()
            .find(|c| c.ix == SampleIx::new(i, j))
            .map(dq)
    };
    // One cell out (d = r/3, t = 2/3): linear 10 quanta, smooth 3t^2 - 2t^3 = 20/27 -> 11.1 -> 11.
    assert_eq!(at(&linear, 9, 4), Some(10));
    assert_eq!(at(&smooth, 9, 4), Some(11));
    // Two cells out (d = 2r/3, t = 1/3): linear 5, smooth 7/27 -> 3.9 -> 4.
    assert_eq!(at(&linear, 10, 4), Some(5));
    assert_eq!(at(&smooth, 10, 4), Some(4));
}

#[test]
fn deltas_snap_to_the_100_mm_quantum_rounding_ties_away_from_zero() {
    let w = flat_world(1_000);
    let centre_dq = |delta_mm: i64| {
        let cmd = plan(&w, "p", CENTER, 16_000, delta_mm, Falloff::Flat);
        changes_of(&cmd)
            .iter()
            .find(|c| c.ix == SampleIx::new(8, 4))
            .map(dq)
    };
    assert_eq!(centre_dq(100), Some(1));
    assert_eq!(centre_dq(149), Some(1));
    assert_eq!(centre_dq(150), Some(2), "1.5 quanta rounds away from zero");
    assert_eq!(centre_dq(151), Some(2));
    assert_eq!(centre_dq(1_250), Some(13), "12.5 quanta");
    assert_eq!(centre_dq(-100), Some(-1));
    assert_eq!(centre_dq(-149), Some(-1));
    assert_eq!(
        centre_dq(-150),
        Some(-2),
        "-1.5 quanta rounds away from zero"
    );
    assert_eq!(centre_dq(-1_250), Some(-13));
    assert_eq!(centre_dq(100_000), Some(1_000));
    // The stored heights are whole quanta, so the applied height is a multiple of 100 mm.
    let cmd = plan(&w, "p", CENTER, 16_000, 150, Falloff::Flat);
    let mut draft = Draft::new(Arc::new(w.clone()), None);
    draft.apply(cmd).unwrap();
    assert_eq!(
        draft.current().terrain.height_mm(SampleIx::new(8, 4)),
        Some(100_000 + 200)
    );
}

#[test]
fn heights_clamp_at_the_pack_range_and_unchanged_samples_are_skipped() {
    // Four quanta below the ceiling: a +10 m raise can only add four.
    let w = flat_world(Z_MAX_Q - 4);
    let cmd = plan(&w, "p", CENTER, 16_000, 10_000, Falloff::Flat);
    for c in changes_of(&cmd) {
        assert_eq!(c.new_q, Z_MAX_Q);
        assert_eq!(dq(c), 4);
    }
    let w = flat_world(Z_MIN_Q + 3);
    let cmd = plan(&w, "p", CENTER, 16_000, -10_000, Falloff::Flat);
    assert!(changes_of(&cmd).iter().all(|c| c.new_q == Z_MIN_Q));

    // Already at the ceiling: nothing would change.
    let w = flat_world(Z_MAX_Q);
    let errs = plan_brush(&w, &brush("p", CENTER, 16_000, 1_000, Falloff::Smooth)).unwrap_err();
    assert_eq!(errs[0].field, "delta_mm");
    assert!(
        errs[0].message.contains("no sample would change"),
        "{}",
        errs[0].message
    );
    // ...but lowering there is fine.
    plan(&w, "p", CENTER, 16_000, -1_000, Falloff::Smooth);

    // A mixed hill: only the samples that can still rise are in the patch.
    let w = build(
        2,
        64_000,
        |i, j| if i < 8 { Z_MAX_Q } else { rolling(i, j) },
    );
    let cmd = plan(&w, "p", CENTER, 32_000, 1_000, Falloff::Flat);
    assert!(
        changes_of(&cmd).iter().all(|c| c.ix.i >= 8),
        "samples at the ceiling are skipped"
    );
}

#[test]
fn a_brush_leaving_loaded_terrain_is_an_error_on_the_field() {
    let w = reference_world(); // x 0..=256 m, y 0..=128 m
    // Centre off the terrain.
    let errs = plan_brush(
        &w,
        &brush("p", PointMm::from_m(500, 64), 16_000, 1_000, Falloff::Flat),
    )
    .unwrap_err();
    assert_eq!(
        errs.iter().map(|e| e.field.as_str()).collect::<Vec<_>>(),
        ["center"]
    );
    // Centre on the terrain, circle reaching past the west edge.
    let errs = plan_brush(
        &w,
        &brush("p", PointMm::from_m(10, 64), 48_000, 1_000, Falloff::Flat),
    )
    .unwrap_err();
    assert_eq!(errs[0].field, "radius_mm");
    assert!(
        errs[0].message.contains("outside the loaded terrain"),
        "{}",
        errs[0].message
    );
    // North edge.
    let errs = plan_brush(
        &w,
        &brush(
            "p",
            PointMm::from_m(128, 120),
            32_000,
            1_000,
            Falloff::Linear,
        ),
    )
    .unwrap_err();
    assert_eq!(errs[0].field, "radius_mm");
    // A circle that just fits is fine: centre 48 m from every edge it would touch.
    plan(
        &w,
        "p",
        PointMm::from_m(64, 64),
        48_000,
        1_000,
        Falloff::Flat,
    );
    // A circle whose far side lands exactly on the last loaded sample row is fine too.
    plan(
        &w,
        "p",
        PointMm::from_m(128, 64),
        64_000,
        1_000,
        Falloff::Flat,
    );
}

#[test]
fn radius_and_delta_limits_name_their_field() {
    let w = reference_world();
    let f = |radius: i64, delta: i64| {
        plan_brush(&w, &brush("p", CENTER, radius, delta, Falloff::Flat))
            .map_err(|e| e.into_iter().map(|e| e.field).collect::<Vec<_>>())
    };
    assert_eq!(f(15_999, 1_000), Err(vec!["radius_mm".to_string()]));
    assert_eq!(f(400_001, 1_000), Err(vec!["radius_mm".to_string()]));
    assert_eq!(f(0, 1_000), Err(vec!["radius_mm".to_string()]));
    assert_eq!(f(-16_000, 1_000), Err(vec!["radius_mm".to_string()]));
    assert_eq!(f(16_000, 99), Err(vec!["delta_mm".to_string()]));
    assert_eq!(f(16_000, 0), Err(vec!["delta_mm".to_string()]));
    assert_eq!(f(16_000, -99), Err(vec!["delta_mm".to_string()]));
    assert_eq!(f(16_000, 100_001), Err(vec!["delta_mm".to_string()]));
    assert_eq!(f(16_000, -100_001), Err(vec!["delta_mm".to_string()]));
    assert_eq!(
        f(0, 0),
        Err(vec!["radius_mm".to_string(), "delta_mm".to_string()])
    );
    assert!(f(16_000, 100).is_ok());
    assert!(f(16_000, -100).is_ok());
    // i64::MIN has no absolute value; it is still just a bad delta.
    assert_eq!(f(16_000, i64::MIN), Err(vec!["delta_mm".to_string()]));
}

#[test]
fn a_patch_wider_than_100_000_samples_is_refused_at_planning() {
    // 1 mm lattice, 400 m radius: far more samples than a patch may hold.
    let spec = gor_core::terrain::ChunkSpec {
        cells_per_side: 1,
        cell_mm: 1,
        z_quantum_mm: 100,
        z_min_mm: -100_000,
        z_max_mm: 500_000,
    };
    let mut terrain = gor_core::terrain::Terrain::new(spec).unwrap();
    terrain
        .insert_chunk(
            ChunkIx::new(0, 0),
            gor_core::terrain::Chunk {
                heights_q: vec![0; 4],
            },
        )
        .unwrap();
    let w = World::from_parts(
        reference_world().exercise,
        "tiny".into(),
        gor_core::world::ExerciseKind::Authored,
        terrain,
        gor_core::world::WorldData::default(),
    )
    .unwrap();
    let errs = plan_brush(
        &w,
        &brush("p", PointMm::new(0, 0), 16_000, 1_000, Falloff::Flat),
    )
    .unwrap_err();
    assert_eq!(errs[0].field, "radius_mm");
}

#[test]
fn a_brush_edit_keeps_the_seams_and_reports_exactly_the_chunks_it_touched() {
    let base = Arc::new(build(3, 64_000, rolling)); // chunks 0, 1, 2 along x
    let mut draft = Draft::new(base.clone(), None);
    base.terrain.verify_seams().unwrap();

    // Across the seam between chunks 0 and 1: both, and not chunk 2.
    let applied = draft
        .apply(plan(
            &base,
            "p-1",
            PointMm::from_m(128, 64),
            32_000,
            2_000,
            Falloff::Smooth,
        ))
        .unwrap();
    assert_eq!(
        applied.affected_chunks(),
        &[ChunkIx::new(0, 0), ChunkIx::new(1, 0)]
    );
    draft.current().terrain.verify_seams().unwrap();

    // The shared column (i = 8) is equal in both chunks, sample by sample.
    let spec = *draft.current().terrain.spec();
    let t = &draft.current().terrain;
    for j in 0..=8 {
        let s = SampleIx::new(8, j);
        let value = |c: ChunkIx| t.chunk(c).unwrap().heights_q[spec.local_index(c, s).unwrap()];
        assert_eq!(
            value(ChunkIx::new(0, 0)),
            value(ChunkIx::new(1, 0)),
            "seam sample {s:?}"
        );
    }

    // Wholly inside chunk 0, away from every edge: only chunk 0.
    let inside = draft
        .apply(plan(
            draft.current(),
            "p-2",
            PointMm::from_m(64, 64),
            16_000,
            1_000,
            Falloff::Flat,
        ))
        .unwrap();
    assert_eq!(inside.affected_chunks(), &[ChunkIx::new(0, 0)]);

    // A patch whose only seam sample is on the east edge still invalidates the neighbour.
    let edge = draft
        .apply(plan(
            draft.current(),
            "p-3",
            PointMm::from_m(240, 64),
            16_000,
            1_000,
            Falloff::Flat,
        ))
        .unwrap();
    assert_eq!(
        edge.affected_chunks(),
        &[ChunkIx::new(1, 0), ChunkIx::new(2, 0)]
    );
    draft.current().terrain.verify_seams().unwrap();

    // Undo, one patch at a time, restores each state exactly.
    draft.undo().unwrap();
    draft.undo().unwrap();
    draft.undo().unwrap();
    assert_eq!(
        draft.current().terrain.terrain_hash(),
        base.terrain.terrain_hash()
    );
    draft.current().terrain.verify_seams().unwrap();
}

#[test]
fn a_patch_with_no_changed_samples_reports_no_affected_chunks() {
    // A hand-written no-op patch (old == new) changes nothing, so nothing is invalidated.
    let base = Arc::new(reference_world());
    let ix = SampleIx::new(8, 4);
    let q = base.terrain.height_q(ix).unwrap();
    let cmd = EditCommand::TerrainPatch {
        command_id: cid("noop"),
        footprint: gor_scenario::TerrainFootprint {
            center: CENTER,
            radius_mm: 16_000,
            delta_mm: 100,
            falloff: Falloff::Flat,
        },
        changes: vec![SampleChange {
            ix,
            old_q: q,
            new_q: q,
        }],
    };
    let mut draft = Draft::new(base.clone(), None);
    match draft.apply(cmd).unwrap() {
        Applied::Done(fx) => assert!(fx.affected_chunks.is_empty()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reopening_applies_stored_samples_without_re_evaluating_the_brush() {
    // Edit a stored patch's footprint: the samples still win. This proves replay
    // reads `changes`, not the brush that produced them.
    let base = reference_world();
    let mut cmd = plan(&base, "p", CENTER, RADIUS, 1_500, Falloff::Smooth);
    let expected = {
        let mut d = Draft::new(Arc::new(base.clone()), None);
        d.apply(cmd.clone()).unwrap();
        d.current().terrain.terrain_hash()
    };
    if let EditCommand::TerrainPatch { footprint, .. } = &mut cmd {
        footprint.radius_mm = 400_000;
        footprint.delta_mm = -99_999;
        footprint.falloff = Falloff::Flat;
    }
    let mut d = Draft::new(Arc::new(base), None);
    d.apply(cmd).unwrap();
    assert_eq!(d.current().terrain.terrain_hash(), expected);
}
