//! "Compare with parent": what differs between two worlds.
//!
//! The result lists **Added**, **Changed** and **Removed** entries with their
//! IDs, in a stable order (kind first, then ID), plus a short human-readable
//! summary. Entries that sit on the road carry their route distance.
//!
//! Terrain is compared sample by sample, with samples shared across chunk
//! edges counted once. Both worlds are expected to hold the same chunks, which
//! edits never change; a chunk present in only one of them is ignored.

use gor_core::entity::{Entity, EntityKind};
use gor_core::geom::{PointMm, RectMm, distance_um};
use gor_core::ids::{EntityId, RouteId, SegmentId};
use gor_core::terrain::{ChunkIx, SampleIx};
use gor_core::units::{format_decimal, mm_as_m, um_as_km};
use gor_core::world::World;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::fmt::{group_thousands, plural};

/// An entity or closure is "on the road" when its nearest route is within 200 m.
pub const NEAR_ROUTE_UM: i64 = 200_000_000;

/// How many closed segments a summary line spells out before saying "+N more".
const SUMMARY_LISTED_SEGMENTS: usize = 3;

/// Added, changed or removed relative to the "before" world. A closure that is
/// *Added* was closed; one that is *Removed* was reopened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Changed => "changed",
            ChangeKind::Removed => "removed",
        }
    }
}

/// One field of an entity that differs, rendered for display.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    pub field: String,
    pub before: String,
    pub after: String,
}

impl FieldChange {
    /// `status: standing → fallen`.
    pub fn describe(&self) -> String {
        format!("{}: {} \u{2192} {}", self.field, self.before, self.after)
    }
}

/// An object that was added, changed or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityChange {
    pub kind: ChangeKind,
    pub entity_id: EntityId,
    pub entity_kind: EntityKind,
    pub name: String,
    /// What differs, for a *Changed* entry (empty for added and removed).
    pub changes: Vec<FieldChange>,
    /// Chainage of the nearest point on the nearest route, when that route is
    /// within [`NEAR_ROUTE_UM`] of the object.
    pub route_distance_um: Option<i64>,
    /// The object before (absent when added).
    pub before: Option<Entity>,
    /// The object after (absent when removed).
    pub after: Option<Entity>,
}

/// Where a segment sits on its route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentSpan {
    pub route_id: RouteId,
    /// Chainage range `[start_um, end_um)`.
    pub start_um: i64,
    pub end_um: i64,
}

/// A segment that was closed (*Added*) or reopened (*Removed*).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosureChange {
    pub kind: ChangeKind,
    pub segment_id: SegmentId,
    /// `None` only if neither world has a route that owns the segment.
    pub span: Option<SegmentSpan>,
    /// The segment's start chainage.
    pub route_distance_um: Option<i64>,
}

/// The terrain samples that differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainChange {
    pub samples_changed: usize,
    pub raised: usize,
    pub lowered: usize,
    /// Smallest rectangle containing every changed sample position; `max` is
    /// the position of the last changed sample (inclusive corner).
    pub bounds: RectMm,
    /// Every chunk that stores a changed sample, sorted.
    pub chunks: Vec<ChunkIx>,
    /// Smallest and largest change in height, millimetres (after minus before).
    pub min_delta_mm: i64,
    pub max_delta_mm: i64,
    /// Chainage nearest the middle of `bounds`, when a route is within 200 m.
    pub route_distance_um: Option<i64>,
}

/// Everything that differs between two worlds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    /// Sorted by kind (added, changed, removed), then entity ID.
    pub entities: Vec<EntityChange>,
    /// Sorted by kind (closed, reopened), then segment ID.
    pub closures: Vec<ClosureChange>,
    /// At most one entry: all terrain changes together.
    pub terrain: Option<TerrainChange>,
}

/// Compare `before` with `after`.
pub fn diff(before: &World, after: &World) -> ChangeSet {
    ChangeSet {
        entities: diff_entities(before, after),
        closures: diff_closures(before, after),
        terrain: diff_terrain(before, after),
    }
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty() && self.closures.is_empty() && self.terrain.is_none()
    }

    /// Number of entries across all three lists.
    pub fn entry_count(&self) -> usize {
        self.entities.len() + self.closures.len() + usize::from(self.terrain.is_some())
    }

    /// The short change summary, one line per kind of change, e.g.
    ///
    /// * `1 object toppled, 1 removed, 1 added`
    /// * `1 segment closed (seg-041, 41.000–42.000 km)`
    /// * `terrain raised: 1,204 samples in 2 chunks`
    ///
    /// An empty change set gives `["No changes"]`.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(line) = self.entity_line() {
            lines.push(line);
        }
        if let Some(line) = self.closure_line() {
            lines.push(line);
        }
        if let Some(t) = &self.terrain {
            let what = match (t.raised, t.lowered) {
                (_, 0) => "raised",
                (0, _) => "lowered",
                _ => "reshaped",
            };
            lines.push(format!(
                "terrain {what}: {} sample{} in {} chunk{}",
                group_thousands(t.samples_changed),
                plural(t.samples_changed),
                t.chunks.len(),
                plural(t.chunks.len())
            ));
        }
        if lines.is_empty() {
            lines.push("No changes".to_string());
        }
        lines
    }

    /// [`ChangeSet::summary_lines`] on one line, separated by `; `.
    pub fn summary(&self) -> String {
        self.summary_lines().join("; ")
    }

    fn entity_line(&self) -> Option<String> {
        let (mut toppled, mut status, mut moved, mut modified, mut removed, mut added) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for e in &self.entities {
            match (e.kind, &e.before, &e.after) {
                (ChangeKind::Added, ..) => added += 1,
                (ChangeKind::Removed, ..) => removed += 1,
                (ChangeKind::Changed, Some(b), Some(a)) => {
                    if b.status != a.status && a.status == gor_core::entity::EntityStatus::Fallen {
                        toppled += 1;
                    } else if b.status != a.status {
                        status += 1;
                    } else if b.pos != a.pos || b.yaw_mdeg != a.yaw_mdeg {
                        moved += 1;
                    } else {
                        modified += 1;
                    }
                }
                (ChangeKind::Changed, ..) => modified += 1,
            }
        }
        let parts: Vec<(usize, &str)> = [
            (toppled, "toppled"),
            (status, "status changed"),
            (moved, "moved"),
            (modified, "modified"),
            (removed, "removed"),
            (added, "added"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .collect();
        if parts.is_empty() {
            return None;
        }
        let text: Vec<String> = parts
            .iter()
            .enumerate()
            .map(|(i, (n, verb))| {
                if i == 0 {
                    format!("{n} object{} {verb}", plural(*n))
                } else {
                    format!("{n} {verb}")
                }
            })
            .collect();
        Some(text.join(", "))
    }

    fn closure_line(&self) -> Option<String> {
        let describe = |kind: ChangeKind, verb: &str| -> Option<String> {
            let hits: Vec<&ClosureChange> =
                self.closures.iter().filter(|c| c.kind == kind).collect();
            if hits.is_empty() {
                return None;
            }
            let mut listed: Vec<String> = hits
                .iter()
                .take(SUMMARY_LISTED_SEGMENTS)
                .map(|c| segment_text(c))
                .collect();
            if hits.len() > SUMMARY_LISTED_SEGMENTS {
                listed.push(format!("+{} more", hits.len() - SUMMARY_LISTED_SEGMENTS));
            }
            Some(format!(
                "{} segment{} {verb} ({})",
                hits.len(),
                plural(hits.len()),
                listed.join("; ")
            ))
        };
        let parts: Vec<String> = [
            describe(ChangeKind::Added, "closed"),
            describe(ChangeKind::Removed, "reopened"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(", "))
        }
    }
}

/// `seg-041, 41.000–42.000 km`.
fn segment_text(c: &ClosureChange) -> String {
    match &c.span {
        Some(s) => format!(
            "{}, {}\u{2013}{} km",
            c.segment_id,
            um_as_km(s.start_um),
            um_as_km(s.end_um)
        ),
        None => c.segment_id.to_string(),
    }
}

/// Chainage of the nearest point on the nearest route, if within 200 m.
fn route_distance_um(world: &World, p: PointMm) -> Option<i64> {
    let mut best: Option<(i64, i64)> = None;
    for route in world.routes.values() {
        let chainage = route.nearest_chainage_um(p);
        let d = distance_um(p, route.point_at(chainage));
        if best.is_none_or(|(best_d, _)| d < best_d) {
            best = Some((d, chainage));
        }
    }
    best.filter(|(d, _)| *d <= NEAR_ROUTE_UM)
        .map(|(_, chainage)| chainage)
}

fn point_text(p: PointMm) -> String {
    format!("({}, {}) m", mm_as_m(p.x_mm), mm_as_m(p.y_mm))
}

fn entity_field_changes(b: &Entity, a: &Entity) -> Vec<FieldChange> {
    let mut out = Vec::new();
    let mut push = |field: &str, before: String, after: String| {
        out.push(FieldChange {
            field: field.to_string(),
            before,
            after,
        })
    };
    if b.status != a.status {
        push(
            "status",
            b.status.key().to_string(),
            a.status.key().to_string(),
        );
    }
    if b.pos != a.pos {
        push("pos", point_text(b.pos), point_text(a.pos));
    }
    if b.yaw_mdeg != a.yaw_mdeg {
        push(
            "yaw",
            format!("{}\u{b0}", format_decimal(i64::from(b.yaw_mdeg), 3, 0)),
            format!("{}\u{b0}", format_decimal(i64::from(a.yaw_mdeg), 3, 0)),
        );
    }
    if b.shape != a.shape {
        let text = |e: &Entity| serde_json::to_string(&e.shape).unwrap_or_default();
        push("shape", text(b), text(a));
    }
    if b.name != a.name {
        push("name", format!("'{}'", b.name), format!("'{}'", a.name));
    }
    if b.kind != a.kind {
        push("kind", b.kind.key().to_string(), a.kind.key().to_string());
    }
    out
}

fn diff_entities(before: &World, after: &World) -> Vec<EntityChange> {
    let mut out = Vec::new();
    for (id, b) in &before.entities {
        match after.entities.get(id) {
            None => out.push(EntityChange {
                kind: ChangeKind::Removed,
                entity_id: id.clone(),
                entity_kind: b.kind,
                name: b.name.clone(),
                changes: Vec::new(),
                route_distance_um: route_distance_um(before, b.pos),
                before: Some(b.clone()),
                after: None,
            }),
            Some(a) if a != b => out.push(EntityChange {
                kind: ChangeKind::Changed,
                entity_id: id.clone(),
                entity_kind: a.kind,
                name: a.name.clone(),
                changes: entity_field_changes(b, a),
                route_distance_um: route_distance_um(after, a.pos),
                before: Some(b.clone()),
                after: Some(a.clone()),
            }),
            Some(_) => {}
        }
    }
    for (id, a) in &after.entities {
        if !before.entities.contains_key(id) {
            out.push(EntityChange {
                kind: ChangeKind::Added,
                entity_id: id.clone(),
                entity_kind: a.kind,
                name: a.name.clone(),
                changes: Vec::new(),
                route_distance_um: route_distance_um(after, a.pos),
                before: None,
                after: Some(a.clone()),
            });
        }
    }
    out.sort_by(|x, y| {
        x.kind
            .cmp(&y.kind)
            .then_with(|| x.entity_id.cmp(&y.entity_id))
    });
    out
}

fn span_of(world: &World, segment: &SegmentId) -> Option<SegmentSpan> {
    let (route, index) = world.route_of_segment(segment)?;
    let (start_um, end_um) = route.segment_range_um(index);
    Some(SegmentSpan {
        route_id: route.id().clone(),
        start_um,
        end_um,
    })
}

fn diff_closures(before: &World, after: &World) -> Vec<ClosureChange> {
    let closed = after
        .closed_segments
        .difference(&before.closed_segments)
        .map(|s| (ChangeKind::Added, s, after, before));
    let reopened = before
        .closed_segments
        .difference(&after.closed_segments)
        .map(|s| (ChangeKind::Removed, s, before, after));
    let mut out: Vec<ClosureChange> = closed
        .chain(reopened)
        .map(|(kind, segment, primary, other)| {
            let span = span_of(primary, segment).or_else(|| span_of(other, segment));
            ClosureChange {
                kind,
                segment_id: segment.clone(),
                route_distance_um: span.as_ref().map(|s| s.start_um),
                span,
            }
        })
        .collect();
    out.sort_by(|x, y| {
        x.kind
            .cmp(&y.kind)
            .then_with(|| x.segment_id.cmp(&y.segment_id))
    });
    out
}

fn diff_terrain(before: &World, after: &World) -> Option<TerrainChange> {
    let spec = *after.terrain.spec();
    let side = spec.samples_per_side();
    // Shared edge samples appear in several chunks; keying by sample counts each once.
    let mut changed: BTreeMap<SampleIx, (i16, i16)> = BTreeMap::new();
    for ix in after.terrain.chunk_ids() {
        let (Some(b), Some(a)) = (before.terrain.chunk(ix), after.terrain.chunk(ix)) else {
            continue;
        };
        if a == b {
            continue;
        }
        let origin = spec.chunk_origin_sample(ix);
        for (k, (old, new)) in b.heights_q.iter().zip(&a.heights_q).enumerate() {
            if old != new {
                let s = SampleIx::new(origin.i + (k % side) as i64, origin.j + (k / side) as i64);
                changed.insert(s, (*old, *new));
            }
        }
    }
    if changed.is_empty() {
        return None;
    }
    let (mut min_i, mut max_i, mut min_j, mut max_j) = (i64::MAX, i64::MIN, i64::MAX, i64::MIN);
    let (mut min_delta, mut max_delta) = (i64::MAX, i64::MIN);
    let (mut raised, mut lowered) = (0usize, 0usize);
    let mut chunks = BTreeSet::new();
    for (s, (old, new)) in &changed {
        min_i = min_i.min(s.i);
        max_i = max_i.max(s.i);
        min_j = min_j.min(s.j);
        max_j = max_j.max(s.j);
        let delta = (i64::from(*new) - i64::from(*old)) * spec.z_quantum_mm;
        min_delta = min_delta.min(delta);
        max_delta = max_delta.max(delta);
        if delta > 0 {
            raised += 1;
        } else {
            lowered += 1;
        }
        chunks.extend(after.terrain.loaded_owners(*s));
    }
    let bounds = RectMm {
        min: spec.sample_pos(SampleIx::new(min_i, min_j)),
        max: spec.sample_pos(SampleIx::new(max_i, max_j)),
    };
    let middle = PointMm::new(
        (bounds.min.x_mm + bounds.max.x_mm) / 2,
        (bounds.min.y_mm + bounds.max.y_mm) / 2,
    );
    Some(TerrainChange {
        samples_changed: changed.len(),
        raised,
        lowered,
        bounds,
        chunks: chunks.into_iter().collect(),
        min_delta_mm: min_delta,
        max_delta_mm: max_delta,
        route_distance_um: route_distance_um(after, middle),
    })
}
