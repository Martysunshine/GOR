//! The reference "After storm" revision, built with the same commands the
//! editor issues, on the real Ridge Road baseline (brief 02, "Reference
//! exercise"; decision D-15).
//!
//! 1. topple the Valley Yard tower (`vy-tower` becomes `fallen`);
//! 2. remove the vacant house (`vy-vacant-house`);
//! 3. add one debris pile beside the tower (its ID is the smallest unused
//!    `debris-<n>`, so `debris-1`);
//! 4. close segment `seg-041` (41.000 to 42.000 km, around the Valley Yard stop);
//! 5. raise a smooth hill patch of radius 96 m by 1.5 m at the Valley Yard gate.
//!    The gate is 48 m west of a terrain chunk seam, so the patch changes
//!    samples in chunks `c+0028_+0017` and `c+0029_+0017`.
//!
//! The revision holds the full command list from the installed baseline
//! (decision D-25). Command IDs are fixed, so building it twice gives the
//! identical file.

use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::ids::{CommandId, EntityId, LandmarkId, RevisionId, SegmentId};
use gor_core::terrain::ChunkIx;
use gor_core::world::World;
use gor_exercise::ridge_road;
use gor_scenario::{Brush, Draft, EditCommand, Falloff, Revision, plan_brush};
use std::sync::Arc;

/// Revision ID of the reference revision.
pub const AFTER_STORM_REVISION_ID: &str = "after-storm";
/// Its scenario label.
pub const AFTER_STORM_LABEL: &str = "After storm";
/// Radius of the terrain patch, millimetres (the `brush_example` of the orientation fixture).
pub const STORM_BRUSH_RADIUS_MM: i64 = 96_000;
/// Height raised at the patch centre, millimetres.
pub const STORM_BRUSH_DELTA_MM: i64 = 1_500;
/// The chunks the terrain patch must touch.
pub const STORM_CHUNKS: [ChunkIx; 2] = [ChunkIx { cx: 28, cy: 17 }, ChunkIx { cx: 29, cy: 17 }];

/// What building the revision produced.
pub struct StormBuild {
    pub draft: Draft,
    pub revision: Revision,
    /// Chunks touched by the terrain patch (including seam neighbours), sorted.
    pub patch_chunks: Vec<ChunkIx>,
    /// The ID given to the new debris pile.
    pub debris_id: EntityId,
}

fn cid(text: &str) -> CommandId {
    CommandId::new(text).expect("fixed command ids are valid")
}

/// Build the reference revision with ID `revision_id` and `label` on `base`.
pub fn build_after_storm(base: &Arc<World>, revision_id: &RevisionId, label: &str) -> Result<StormBuild, String> {
    let mut draft = Draft::new(Arc::clone(base), None);
    let fail = |step: &str, errors: Vec<gor_scenario::FieldError>| {
        format!(
            "the After storm edit '{step}' was rejected on the installed pack: {}. Remedy: the installed exercise is \
             not the Ridge Road pack this command expects; pass --assets <dir> for the bundled assets",
            gor_scenario::error::join_errors(&errors)
        )
    };

    let tower = EntityId::new(ridge_road::VY_TOWER).expect("valid id");
    let house = EntityId::new(ridge_road::VY_VACANT_HOUSE).expect("valid id");
    let segment = SegmentId::new(ridge_road::VALLEY_YARD_SEGMENT).expect("valid id");
    let gate = LandmarkId::new(ridge_road::YARD_GATE).expect("valid id");

    draft
        .apply(EditCommand::SetEntityStatus {
            command_id: cid("after-storm-01-topple-tower"),
            entity_id: tower.clone(),
            status: EntityStatus::Fallen,
        })
        .map_err(|e| fail("topple vy-tower", e))?;
    draft
        .apply(EditCommand::RemoveEntity { command_id: cid("after-storm-02-remove-house"), entity_id: house })
        .map_err(|e| fail("remove vy-vacant-house", e))?;

    let tower_pos = base
        .entity_pos(&tower)
        .ok_or_else(|| "the installed pack has no entity 'vy-tower'. Remedy: pass --assets <dir> for the bundled assets".to_string())?;
    let debris_id = draft.new_entity_id(EntityKind::Debris);
    draft
        .apply(EditCommand::AddEntity {
            command_id: cid("after-storm-03-add-debris"),
            entity: Entity {
                id: debris_id.clone(),
                kind: EntityKind::Debris,
                name: "Debris pile".into(),
                pos: PointMm::new(tower_pos.x_mm + 4_000, tower_pos.y_mm + 3_000),
                yaw_mdeg: 0,
                shape: Shape::Pile { radius_mm: 2_000, height_mm: 1_500 },
                status: EntityStatus::Present,
            },
        })
        .map_err(|e| fail("add the debris pile", e))?;
    draft
        .apply(EditCommand::CloseSegment { command_id: cid("after-storm-04-close-segment"), segment_id: segment })
        .map_err(|e| fail("close seg-041", e))?;

    let gate_pos = base
        .landmark_pos(&gate)
        .ok_or_else(|| "the installed pack has no landmark 'yard-gate'. Remedy: pass --assets <dir> for the bundled assets".to_string())?;
    let patch = plan_brush(
        draft.current(),
        &Brush {
            command_id: cid("after-storm-05-raise-gate-patch"),
            center: PointMm::new(gate_pos.x_mm, gate_pos.y_mm),
            radius_mm: STORM_BRUSH_RADIUS_MM,
            delta_mm: STORM_BRUSH_DELTA_MM,
            falloff: Falloff::Smooth,
        },
    )
    .map_err(|e| fail("plan the terrain patch", e))?;
    let applied = draft.apply(patch).map_err(|e| fail("raise the terrain patch", e))?;
    let patch_chunks: Vec<ChunkIx> = applied.affected_chunks().to_vec();
    for want in STORM_CHUNKS {
        if !patch_chunks.contains(&want) {
            return Err(format!(
                "the After storm terrain patch did not touch chunk {} (touched: {}). Remedy: the installed exercise is \
                 not the Ridge Road pack this command expects; pass --assets <dir> for the bundled assets",
                want.file_stem(),
                patch_chunks.iter().map(ChunkIx::file_stem).collect::<Vec<_>>().join(", ")
            ));
        }
    }

    let revision = Revision::from_draft(&draft, revision_id.clone(), label);
    Ok(StormBuild { draft, revision, patch_chunks, debris_id })
}

/// The After storm world exactly as a stored revision reopens it: the
/// revision replayed on `base` (so `exercise.revision_id` is `after-storm`).
pub fn after_storm_world(base: &Arc<World>) -> Result<Arc<World>, String> {
    let id = RevisionId::new(AFTER_STORM_REVISION_ID).expect("valid id");
    let build = build_after_storm(base, &id, AFTER_STORM_LABEL)?;
    let world = build.revision.replay(base).map_err(|e| format!("the After storm revision does not replay: {e}"))?;
    Ok(Arc::new(world))
}
