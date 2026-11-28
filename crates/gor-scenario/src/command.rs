//! The edit commands.
//!
//! Commands are plain, integer-only data. A command stores everything needed
//! to apply it again (and, for terrain, to prove it is not stale), so a saved
//! revision is just an ordered list of them.

use gor_core::entity::{Entity, EntityStatus};
use gor_core::geom::PointMm;
use gor_core::ids::{CommandId, EntityId, SegmentId};
use gor_core::terrain::SampleIx;
use serde::{Deserialize, Serialize};

/// How a brush's effect fades from its centre to its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
    /// Every sample inside the circle moves by the full delta.
    Flat,
    /// Weight `1 - d/r`: full at the centre, zero at the edge.
    Linear,
    /// Weight `3t^2 - 2t^3` with `t = 1 - d/r`: full at the centre, zero at the
    /// edge, with a flat approach at both ends.
    Smooth,
}

impl Falloff {
    pub fn label(self) -> &'static str {
        match self {
            Falloff::Flat => "flat",
            Falloff::Linear => "linear",
            Falloff::Smooth => "smooth",
        }
    }
}

/// The brush that produced a terrain patch.
///
/// Informational once the exact sample changes are stored: reopening a saved
/// revision applies [`SampleChange`]s and never re-evaluates this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainFootprint {
    pub center: PointMm,
    pub radius_mm: i64,
    /// Signed height change at the centre (positive raises).
    pub delta_mm: i64,
    pub falloff: Falloff,
}

/// One terrain sample's before and after, in stored height quanta.
///
/// `old_q` is the value the patch was planned against; a patch whose `old_q`
/// no longer matches the terrain is stale and is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleChange {
    pub ix: SampleIx,
    pub old_q: i16,
    pub new_q: i16,
}

/// One authored edit. Every variant carries its own [`CommandId`]; applying the
/// same ID twice to a draft is a no-op.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditCommand {
    /// Place a new object (its status is whatever the entity carries).
    AddEntity {
        command_id: CommandId,
        entity: Entity,
    },
    /// Move an object; `yaw_mdeg` of `None` keeps its heading.
    MoveEntity {
        command_id: CommandId,
        entity_id: EntityId,
        pos: PointMm,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        yaw_mdeg: Option<i32>,
    },
    /// Delete an object. Its selectable and collision geometry go with it.
    RemoveEntity {
        command_id: CommandId,
        entity_id: EntityId,
    },
    /// Change an object's status (a tower falls, a barrier opens).
    SetEntityStatus {
        command_id: CommandId,
        entity_id: EntityId,
        status: EntityStatus,
    },
    /// Close a route segment. A road is closed only by this explicit command.
    CloseSegment {
        command_id: CommandId,
        segment_id: SegmentId,
    },
    /// Reopen a closed route segment.
    ReopenSegment {
        command_id: CommandId,
        segment_id: SegmentId,
    },
    /// Raise or lower a bounded patch of terrain, as exact sample changes.
    TerrainPatch {
        command_id: CommandId,
        footprint: TerrainFootprint,
        changes: Vec<SampleChange>,
    },
}

impl EditCommand {
    /// The command's own ID.
    pub fn command_id(&self) -> &CommandId {
        match self {
            EditCommand::AddEntity { command_id, .. }
            | EditCommand::MoveEntity { command_id, .. }
            | EditCommand::RemoveEntity { command_id, .. }
            | EditCommand::SetEntityStatus { command_id, .. }
            | EditCommand::CloseSegment { command_id, .. }
            | EditCommand::ReopenSegment { command_id, .. }
            | EditCommand::TerrainPatch { command_id, .. } => command_id,
        }
    }

    /// Stable machine name (matches the serialised `type`).
    pub fn type_name(&self) -> &'static str {
        match self {
            EditCommand::AddEntity { .. } => "add_entity",
            EditCommand::MoveEntity { .. } => "move_entity",
            EditCommand::RemoveEntity { .. } => "remove_entity",
            EditCommand::SetEntityStatus { .. } => "set_entity_status",
            EditCommand::CloseSegment { .. } => "close_segment",
            EditCommand::ReopenSegment { .. } => "reopen_segment",
            EditCommand::TerrainPatch { .. } => "terrain_patch",
        }
    }
}
