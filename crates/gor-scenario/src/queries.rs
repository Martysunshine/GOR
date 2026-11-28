//! One source of truth for "which objects exist".
//!
//! Picking, rendering and collision all start from the same set: the world's
//! entities. `surviving` is that set; the three ID lists below are filters
//! of it and nothing else, so they cannot drift apart. A removed object is in
//! none of them (it leaves no invisible collider), a fallen tower is in all
//! three, an open barrier is pickable and renderable but not a collider, and
//! debris is an object of its own.

use gor_core::entity::Entity;
use gor_core::geom::PointMm;
use gor_core::ids::EntityId;
use gor_core::world::World;

/// The single entity set the three queries derive from, in ID order.
fn surviving(world: &World) -> impl Iterator<Item = &Entity> {
    world.entities.values()
}

/// Objects the user can select.
pub fn pickable_ids(world: &World) -> Vec<EntityId> {
    surviving(world).map(|e| e.id.clone()).collect()
}

/// Objects the 2D map and the 3D view draw.
pub fn renderable_ids(world: &World) -> Vec<EntityId> {
    surviving(world).map(|e| e.id.clone()).collect()
}

/// Objects that block movement: everything except an open barrier. A fallen
/// tower blocks with its toppled footprint.
pub fn collider_ids(world: &World) -> Vec<EntityId> {
    surviving(world)
        .filter(|e| e.is_obstacle())
        .map(|e| e.id.clone())
        .collect()
}

/// Objects under a point, nearest first (ties by ID), by bounding circle.
pub fn pick_at(world: &World, p: PointMm) -> Vec<EntityId> {
    world
        .entities_near(p)
        .into_iter()
        .map(|e| e.id.clone())
        .collect()
}

/// Colliders under a point, nearest first (ties by ID), by bounding circle.
/// A toppled tower's circle is its whole length; a removed house has none.
pub fn colliders_at(world: &World, p: PointMm) -> Vec<EntityId> {
    world
        .entities_near(p)
        .into_iter()
        .filter(|e| e.is_obstacle())
        .map(|e| e.id.clone())
        .collect()
}

/// The collision footprint of one object: its local rectangle before yaw, at
/// its position and heading. `None` if the object is absent or not a collider.
pub fn collider_footprint(world: &World, id: &EntityId) -> Option<ColliderFootprint> {
    let e = world.entities.get(id).filter(|e| e.is_obstacle())?;
    let (min_x_mm, min_y_mm, max_x_mm, max_y_mm) = e.shape.local_footprint_mm(e.status);
    Some(ColliderFootprint {
        id: e.id.clone(),
        pos: e.pos,
        yaw_mdeg: e.yaw_mdeg,
        min_x_mm,
        min_y_mm,
        max_x_mm,
        max_y_mm,
    })
}

/// A collider's footprint: the rectangle `min..max` in the object's own frame,
/// to be rotated by `yaw_mdeg` about `pos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColliderFootprint {
    pub id: EntityId,
    pub pos: PointMm,
    pub yaw_mdeg: i32,
    pub min_x_mm: i64,
    pub min_y_mm: i64,
    pub max_x_mm: i64,
    pub max_y_mm: i64,
}
