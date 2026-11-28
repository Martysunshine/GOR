//! Validating a command against a world and applying it, with the inverse.
//!
//! Applying is two-phase and therefore atomic: [`validate_command`] reads the
//! world and collects *every* field error; only a command with no errors is
//! applied, and applying cannot fail. The same two functions serve the draft,
//! redo and revision replay, so all three agree by construction.

use crate::command::{EditCommand, SampleChange};
use crate::error::FieldError;
use gor_core::entity::{Entity, EntityError};
use gor_core::geom::PointMm;
use gor_core::ids::{EntityId, SegmentId};
use gor_core::terrain::{ChunkIx, MISSING_Q};
use gor_core::units::mm_as_m;
use gor_core::world::World;
use std::collections::BTreeSet;

/// Largest number of samples one terrain patch may change.
pub const MAX_PATCH_SAMPLES: usize = 100_000;

/// A bad patch of 100,000 samples would otherwise produce 100,000 errors.
const MAX_REPORTED_ERRORS: usize = 50;

/// Everything an edit can touch, for cache invalidation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// Every chunk that stores a changed sample, including neighbours across
    /// shared edges. Sorted.
    pub affected_chunks: Vec<ChunkIx>,
    /// Objects added, moved, changed or removed. Sorted.
    pub affected_entities: Vec<EntityId>,
    /// Segments closed or reopened. Sorted.
    pub affected_segments: Vec<SegmentId>,
}

impl Effects {
    /// Nothing was touched.
    pub fn is_empty(&self) -> bool {
        self.affected_chunks.is_empty()
            && self.affected_entities.is_empty()
            && self.affected_segments.is_empty()
    }

    pub(crate) fn merge(&mut self, other: Effects) {
        self.affected_chunks.extend(other.affected_chunks);
        self.affected_entities.extend(other.affected_entities);
        self.affected_segments.extend(other.affected_segments);
        self.affected_chunks.sort();
        self.affected_chunks.dedup();
        self.affected_entities.sort();
        self.affected_entities.dedup();
        self.affected_segments.sort();
        self.affected_segments.dedup();
    }
}

/// What it takes to take a command back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndoOp {
    /// Undo of an add.
    RemoveEntity(EntityId),
    /// Undo of a move, a status change or a removal: put the old object back.
    PutEntity(Entity),
    /// Undo of a close or a reopen: restore the previous closure state.
    SetClosed { segment: SegmentId, closed: bool },
    /// Undo of a terrain patch: write every `old_q` of the command back.
    Terrain,
}

fn position_error(p: PointMm) -> FieldError {
    FieldError::new(
        "pos",
        format!(
            "position ({}, {}) m is outside the loaded terrain",
            mm_as_m(p.x_mm),
            mm_as_m(p.y_mm)
        ),
    )
}

fn missing_entity(id: &EntityId) -> FieldError {
    FieldError::new("entity_id", format!("entity '{id}' does not exist"))
}

fn entity_error(e: EntityError) -> FieldError {
    match e {
        EntityError::Field { field, message } => FieldError::new(field, message),
    }
}

/// Check `cmd` against `world` without changing it.
///
/// Returns every field error found, or `Ok(())` when the command can be
/// applied. See the crate docs for the field names.
pub fn validate_command(world: &World, cmd: &EditCommand) -> Result<(), Vec<FieldError>> {
    let mut errs = Vec::new();
    match cmd {
        EditCommand::AddEntity { entity, .. } => {
            if world.entities.contains_key(&entity.id) {
                errs.push(FieldError::new(
                    "id",
                    format!("an entity with id '{}' already exists", entity.id),
                ));
            }
            if let Err(e) = entity.validate() {
                errs.push(entity_error(e));
            }
            if world.terrain.height_mm_at(entity.pos).is_none() {
                errs.push(position_error(entity.pos));
            }
        }
        EditCommand::MoveEntity {
            entity_id,
            pos,
            yaw_mdeg,
            ..
        } => {
            if !world.entities.contains_key(entity_id) {
                errs.push(missing_entity(entity_id));
            }
            if let Some(yaw) = yaw_mdeg
                && !(0..360_000).contains(yaw)
            {
                errs.push(FieldError::new(
                    "yaw_mdeg",
                    "must be in 0..360000 (millidegrees)",
                ));
            }
            if world.terrain.height_mm_at(*pos).is_none() {
                errs.push(position_error(*pos));
            }
        }
        EditCommand::RemoveEntity { entity_id, .. } => {
            if !world.entities.contains_key(entity_id) {
                errs.push(missing_entity(entity_id));
            }
        }
        EditCommand::SetEntityStatus {
            entity_id, status, ..
        } => match world.entities.get(entity_id) {
            None => errs.push(missing_entity(entity_id)),
            Some(e) => {
                if !e.kind.supports(*status) {
                    errs.push(FieldError::new(
                        "status",
                        format!(
                            "{} does not support status '{}' (supported: {})",
                            e.kind.label(),
                            status.key(),
                            e.kind
                                .supported_statuses()
                                .iter()
                                .map(|s| s.key())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                }
            }
        },
        EditCommand::CloseSegment { segment_id, .. } => {
            if world.route_of_segment(segment_id).is_none() {
                errs.push(FieldError::new(
                    "segment_id",
                    format!("segment '{segment_id}' does not exist on any route"),
                ));
            } else if world.is_segment_closed(segment_id) {
                errs.push(FieldError::new(
                    "segment_id",
                    format!("segment '{segment_id}' is already closed"),
                ));
            }
        }
        EditCommand::ReopenSegment { segment_id, .. } => {
            if world.route_of_segment(segment_id).is_none() {
                errs.push(FieldError::new(
                    "segment_id",
                    format!("segment '{segment_id}' does not exist on any route"),
                ));
            } else if !world.is_segment_closed(segment_id) {
                errs.push(FieldError::new(
                    "segment_id",
                    format!("segment '{segment_id}' is already open (it is not closed)"),
                ));
            }
        }
        EditCommand::TerrainPatch { changes, .. } => validate_patch(world, changes, &mut errs),
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

fn validate_patch(world: &World, changes: &[SampleChange], errs: &mut Vec<FieldError>) {
    if changes.is_empty() {
        errs.push(FieldError::new(
            "changes",
            "a terrain patch must change at least one sample",
        ));
        return;
    }
    if changes.len() > MAX_PATCH_SAMPLES {
        errs.push(FieldError::new(
            "changes",
            format!(
                "has {} samples; a patch may change at most {MAX_PATCH_SAMPLES}",
                changes.len()
            ),
        ));
        return;
    }
    let spec = world.terrain.spec();
    let z_min_q = spec.z_min_mm / spec.z_quantum_mm;
    let z_max_q = spec.z_max_mm / spec.z_quantum_mm;
    let mut seen = BTreeSet::new();
    for (i, c) in changes.iter().enumerate() {
        if errs.len() >= MAX_REPORTED_ERRORS {
            break;
        }
        if !seen.insert(c.ix) {
            errs.push(FieldError::new(
                format!("changes[{i}].ix"),
                format!(
                    "sample ({}, {}) appears more than once in the patch",
                    c.ix.i, c.ix.j
                ),
            ));
            continue;
        }
        match world.terrain.height_q(c.ix) {
            None => errs.push(FieldError::new(
                format!("changes[{i}].ix"),
                format!(
                    "sample ({}, {}) is not in the loaded terrain",
                    c.ix.i, c.ix.j
                ),
            )),
            Some(current) if current != c.old_q => errs.push(FieldError::new(
                format!("changes[{i}].old_q"),
                format!(
                    "stale patch: sample ({}, {}) is now {current}, the patch expects {}",
                    c.ix.i, c.ix.j, c.old_q
                ),
            )),
            Some(_) => {}
        }
        if c.new_q == MISSING_Q {
            errs.push(FieldError::new(
                format!("changes[{i}].new_q"),
                format!("{MISSING_Q} is the reserved missing-height value, not a height"),
            ));
        } else if !(z_min_q..=z_max_q).contains(&i64::from(c.new_q)) {
            errs.push(FieldError::new(
                format!("changes[{i}].new_q"),
                format!(
                    "{} is outside the allowed range {z_min_q}..={z_max_q}",
                    c.new_q
                ),
            ));
        }
    }
}

/// Apply a command that [`validate_command`] accepted. Cannot fail.
pub(crate) fn apply_validated(world: &mut World, cmd: &EditCommand) -> UndoOp {
    const VALIDATED: &str = "the command was validated against this world";
    match cmd {
        EditCommand::AddEntity { entity, .. } => {
            world.entities.insert(entity.id.clone(), entity.clone());
            UndoOp::RemoveEntity(entity.id.clone())
        }
        EditCommand::MoveEntity {
            entity_id,
            pos,
            yaw_mdeg,
            ..
        } => {
            let e = world.entities.get_mut(entity_id).expect(VALIDATED);
            let old = e.clone();
            e.pos = *pos;
            if let Some(yaw) = yaw_mdeg {
                e.yaw_mdeg = *yaw;
            }
            UndoOp::PutEntity(old)
        }
        EditCommand::RemoveEntity { entity_id, .. } => {
            UndoOp::PutEntity(world.entities.remove(entity_id).expect(VALIDATED))
        }
        EditCommand::SetEntityStatus {
            entity_id, status, ..
        } => {
            let e = world.entities.get_mut(entity_id).expect(VALIDATED);
            let old = e.clone();
            e.status = *status;
            UndoOp::PutEntity(old)
        }
        EditCommand::CloseSegment { segment_id, .. } => {
            world.closed_segments.insert(segment_id.clone());
            UndoOp::SetClosed {
                segment: segment_id.clone(),
                closed: false,
            }
        }
        EditCommand::ReopenSegment { segment_id, .. } => {
            world.closed_segments.remove(segment_id);
            UndoOp::SetClosed {
                segment: segment_id.clone(),
                closed: true,
            }
        }
        EditCommand::TerrainPatch { changes, .. } => {
            for c in changes {
                world.terrain.set_height_q(c.ix, c.new_q).expect(VALIDATED);
            }
            UndoOp::Terrain
        }
    }
}

/// Take back a command that was applied with the returned `op`.
pub(crate) fn revert(world: &mut World, cmd: &EditCommand, op: &UndoOp) {
    match op {
        UndoOp::RemoveEntity(id) => {
            world.entities.remove(id);
        }
        UndoOp::PutEntity(old) => {
            world.entities.insert(old.id.clone(), old.clone());
        }
        UndoOp::SetClosed { segment, closed } => {
            if *closed {
                world.closed_segments.insert(segment.clone());
            } else {
                world.closed_segments.remove(segment);
            }
        }
        UndoOp::Terrain => {
            if let EditCommand::TerrainPatch { changes, .. } = cmd {
                for c in changes {
                    world
                        .terrain
                        .set_height_q(c.ix, c.old_q)
                        .expect("an applied patch's samples are loaded and in range");
                }
            }
        }
    }
}

/// Validate, then apply.
pub(crate) fn apply_command(
    world: &mut World,
    cmd: &EditCommand,
) -> Result<UndoOp, Vec<FieldError>> {
    validate_command(world, cmd)?;
    Ok(apply_validated(world, cmd))
}

/// What `cmd` touches in `world`.
pub(crate) fn effects_of(world: &World, cmd: &EditCommand) -> Effects {
    let mut fx = Effects::default();
    match cmd {
        EditCommand::AddEntity { entity, .. } => fx.affected_entities.push(entity.id.clone()),
        EditCommand::MoveEntity { entity_id, .. }
        | EditCommand::RemoveEntity { entity_id, .. }
        | EditCommand::SetEntityStatus { entity_id, .. } => {
            fx.affected_entities.push(entity_id.clone())
        }
        EditCommand::CloseSegment { segment_id, .. }
        | EditCommand::ReopenSegment { segment_id, .. } => {
            fx.affected_segments.push(segment_id.clone());
        }
        EditCommand::TerrainPatch { changes, .. } => {
            let mut chunks = BTreeSet::new();
            for c in changes.iter().filter(|c| c.old_q != c.new_q) {
                chunks.extend(world.terrain.loaded_owners(c.ix));
            }
            fx.affected_chunks = chunks.into_iter().collect();
        }
    }
    fx
}
