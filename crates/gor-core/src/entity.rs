//! Placed objects: buildings, utility towers, depots, barriers and debris.
//!
//! Each kind declares the statuses it supports; anything else is rejected.
//! An entity stores only its horizontal pose — its base height is always the
//! terrain height at that point, so reshaping terrain never leaves an object
//! floating or buried.

use crate::geom::{PointMm, coord_in_range};
use crate::ids::EntityId;
use serde::{Deserialize, Serialize};

/// The first supported kinds of placed object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Building,
    UtilityTower,
    Depot,
    Barrier,
    Debris,
}

/// Every status any kind can take. See [`EntityKind::supported_statuses`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityStatus {
    /// Building / depot / barrier: as built.
    Intact,
    /// Building / depot: standing but damaged.
    Damaged,
    /// Utility tower: upright.
    Standing,
    /// Utility tower: toppled. Changes its mesh and its obstacle footprint.
    Fallen,
    /// Barrier: open, not an obstacle.
    Open,
    /// Debris: lying on the ground.
    Present,
}

impl EntityKind {
    /// All kinds, in a fixed order (for menus and tests).
    pub const ALL: [EntityKind; 5] =
        [EntityKind::Building, EntityKind::UtilityTower, EntityKind::Depot, EntityKind::Barrier, EntityKind::Debris];

    /// The statuses this kind supports. The first is the default for a newly
    /// added object.
    pub fn supported_statuses(self) -> &'static [EntityStatus] {
        match self {
            EntityKind::Building => &[EntityStatus::Intact, EntityStatus::Damaged],
            EntityKind::UtilityTower => &[EntityStatus::Standing, EntityStatus::Fallen],
            EntityKind::Depot => &[EntityStatus::Intact, EntityStatus::Damaged],
            EntityKind::Barrier => &[EntityStatus::Intact, EntityStatus::Open],
            EntityKind::Debris => &[EntityStatus::Present],
        }
    }

    /// Status given to a newly added object of this kind.
    pub fn default_status(self) -> EntityStatus {
        self.supported_statuses()[0]
    }

    /// Whether `status` is valid for this kind.
    pub fn supports(self, status: EntityStatus) -> bool {
        self.supported_statuses().contains(&status)
    }

    /// Human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            EntityKind::Building => "Building",
            EntityKind::UtilityTower => "Utility tower",
            EntityKind::Depot => "Depot",
            EntityKind::Barrier => "Barrier",
            EntityKind::Debris => "Debris",
        }
    }

    /// Stable machine name (matches the serialised form).
    pub fn key(self) -> &'static str {
        match self {
            EntityKind::Building => "building",
            EntityKind::UtilityTower => "utility_tower",
            EntityKind::Depot => "depot",
            EntityKind::Barrier => "barrier",
            EntityKind::Debris => "debris",
        }
    }
}

impl EntityStatus {
    /// Human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            EntityStatus::Intact => "Intact",
            EntityStatus::Damaged => "Damaged",
            EntityStatus::Standing => "Standing",
            EntityStatus::Fallen => "Fallen",
            EntityStatus::Open => "Open",
            EntityStatus::Present => "Present",
        }
    }
    /// Stable machine name (matches the serialised form).
    pub fn key(self) -> &'static str {
        match self {
            EntityStatus::Intact => "intact",
            EntityStatus::Damaged => "damaged",
            EntityStatus::Standing => "standing",
            EntityStatus::Fallen => "fallen",
            EntityStatus::Open => "open",
            EntityStatus::Present => "present",
        }
    }
}

/// Geometry of an object, in its own frame before yaw is applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Shape {
    /// An axis-aligned box: `length_mm` along local x, `width_mm` along local y.
    Box { length_mm: i64, width_mm: i64, height_mm: i64 },
    /// A vertical mast (utility tower). When fallen it lies along local +x.
    Mast { height_mm: i64, radius_mm: i64 },
    /// A roughly conical heap.
    Pile { radius_mm: i64, height_mm: i64 },
    /// A reference to a bundled mesh asset, with its bounding box.
    Asset { asset: String, length_mm: i64, width_mm: i64, height_mm: i64 },
}

/// What is wrong with an entity.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum EntityError {
    /// `field` names the offending input so the UI can show the error beside it.
    #[error("{field}: {message}")]
    Field { field: &'static str, message: String },
}

impl EntityError {
    fn field(field: &'static str, message: impl Into<String>) -> Self {
        EntityError::Field { field, message: message.into() }
    }
    /// The name of the offending field.
    pub fn field_name(&self) -> &'static str {
        match self {
            EntityError::Field { field, .. } => field,
        }
    }
}

/// Longest entity name, in characters (Unicode scalar values, not bytes).
pub const MAX_NAME_CHARS: usize = 120;

/// Largest dimension accepted for any shape (2 km).
pub const MAX_DIMENSION_MM: i64 = 2_000_000;

impl Shape {
    /// Reject non-positive or absurd dimensions.
    pub fn validate(&self) -> Result<(), EntityError> {
        let check = |field: &'static str, v: i64| {
            if v <= 0 {
                Err(EntityError::field(field, "must be greater than zero"))
            } else if v > MAX_DIMENSION_MM {
                Err(EntityError::field(field, "is larger than 2000 m"))
            } else {
                Ok(())
            }
        };
        match self {
            Shape::Box { length_mm, width_mm, height_mm } => {
                check("shape.length_mm", *length_mm)?;
                check("shape.width_mm", *width_mm)?;
                check("shape.height_mm", *height_mm)
            }
            Shape::Mast { height_mm, radius_mm } => {
                check("shape.height_mm", *height_mm)?;
                check("shape.radius_mm", *radius_mm)
            }
            Shape::Pile { radius_mm, height_mm } => {
                check("shape.radius_mm", *radius_mm)?;
                check("shape.height_mm", *height_mm)
            }
            Shape::Asset { asset, length_mm, width_mm, height_mm } => {
                if asset.is_empty() {
                    return Err(EntityError::field("shape.asset", "must name an asset"));
                }
                check("shape.length_mm", *length_mm)?;
                check("shape.width_mm", *width_mm)?;
                check("shape.height_mm", *height_mm)
            }
        }
    }

    /// Vertical extent above the base when the object is in `status`.
    pub fn height_mm(&self, status: EntityStatus) -> i64 {
        match (self, status) {
            (Shape::Mast { radius_mm, .. }, EntityStatus::Fallen) => radius_mm * 2,
            (Shape::Box { height_mm, .. }, _)
            | (Shape::Mast { height_mm, .. }, _)
            | (Shape::Pile { height_mm, .. }, _)
            | (Shape::Asset { height_mm, .. }, _) => *height_mm,
        }
    }

    /// Footprint in the object's own frame as `(min_x, min_y, max_x, max_y)` in
    /// millimetres, before yaw. A fallen mast's footprint is the strip it lies
    /// along; a standing mast's is its base.
    pub fn local_footprint_mm(&self, status: EntityStatus) -> (i64, i64, i64, i64) {
        match (self, status) {
            (Shape::Mast { height_mm, radius_mm }, EntityStatus::Fallen) => (0, -radius_mm, *height_mm, *radius_mm),
            (Shape::Mast { radius_mm, .. }, _) | (Shape::Pile { radius_mm, .. }, _) => {
                (-radius_mm, -radius_mm, *radius_mm, *radius_mm)
            }
            (Shape::Box { length_mm, width_mm, .. }, _) | (Shape::Asset { length_mm, width_mm, .. }, _) => {
                (-length_mm / 2, -width_mm / 2, length_mm - length_mm / 2, width_mm - width_mm / 2)
            }
        }
    }
}

/// A placed object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub id: EntityId,
    pub kind: EntityKind,
    /// Display name; may be empty.
    pub name: String,
    /// Horizontal position of the object's origin.
    pub pos: PointMm,
    /// Rotation about +z, counter-clockwise from +x (east), in millidegrees `0..360_000`.
    pub yaw_mdeg: i32,
    pub shape: Shape,
    pub status: EntityStatus,
}

impl Entity {
    /// Check every field; the error names the offending one.
    pub fn validate(&self) -> Result<(), EntityError> {
        if !(0..360_000).contains(&self.yaw_mdeg) {
            return Err(EntityError::field("yaw_mdeg", "must be in 0..360000 (millidegrees)"));
        }
        if !self.kind.supports(self.status) {
            return Err(EntityError::field(
                "status",
                format!(
                    "{} does not support status '{}' (supported: {})",
                    self.kind.label(),
                    self.status.key(),
                    self.kind.supported_statuses().iter().map(|s| s.key()).collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        if self.name.chars().count() > MAX_NAME_CHARS {
            return Err(EntityError::field("name", "is longer than 120 characters"));
        }
        if !coord_in_range(self.pos.x_mm) {
            return Err(EntityError::field("pos.x_mm", "is outside +-10000 km (+-10000000000 mm)"));
        }
        if !coord_in_range(self.pos.y_mm) {
            return Err(EntityError::field("pos.y_mm", "is outside +-10000 km (+-10000000000 mm)"));
        }
        self.shape.validate()
    }

    /// Whether this object currently blocks movement (has collision geometry).
    /// An open barrier does not.
    pub fn is_obstacle(&self) -> bool {
        !(self.kind == EntityKind::Barrier && self.status == EntityStatus::Open)
    }

    /// Radius of a circle around `pos` that contains the whole footprint for
    /// any yaw. Conservative; used for fast culling and coarse picking.
    pub fn bounding_radius_mm(&self) -> i64 {
        let (x0, y0, x1, y1) = self.shape.local_footprint_mm(self.status);
        let fx = x0.abs().max(x1.abs());
        let fy = y0.abs().max(y1.abs());
        // ceil(sqrt(fx^2 + fy^2))
        let sq = (i128::from(fx) * i128::from(fx) + i128::from(fy) * i128::from(fy)) as u128;
        let r = sq.isqrt();
        (if r * r == sq { r } else { r + 1 }) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tower(status: EntityStatus) -> Entity {
        Entity {
            id: EntityId::new("tower-valley-yard").unwrap(),
            kind: EntityKind::UtilityTower,
            name: "Valley Yard tower".into(),
            pos: PointMm::from_m(100, 200),
            yaw_mdeg: 0,
            shape: Shape::Mast { height_mm: 30_000, radius_mm: 400 },
            status,
        }
    }

    #[test]
    fn each_kind_declares_its_statuses() {
        assert_eq!(EntityKind::UtilityTower.supported_statuses(), &[EntityStatus::Standing, EntityStatus::Fallen]);
        assert_eq!(EntityKind::Debris.supported_statuses(), &[EntityStatus::Present]);
        for kind in EntityKind::ALL {
            assert!(!kind.supported_statuses().is_empty());
            assert!(kind.supports(kind.default_status()));
        }
    }

    #[test]
    fn an_unsupported_status_is_rejected_at_the_status_field() {
        let mut e = tower(EntityStatus::Standing);
        e.validate().unwrap();
        e.status = EntityStatus::Damaged; // a tower cannot be "damaged"
        let err = e.validate().unwrap_err();
        assert_eq!(err.field_name(), "status");
        assert!(err.to_string().contains("standing, fallen"), "{err}");
    }

    #[test]
    fn invalid_geometry_is_rejected_at_the_offending_field() {
        let mut e = tower(EntityStatus::Standing);
        e.shape = Shape::Mast { height_mm: 0, radius_mm: 400 };
        assert_eq!(e.validate().unwrap_err().field_name(), "shape.height_mm");
        e.shape = Shape::Mast { height_mm: 30_000, radius_mm: -1 };
        assert_eq!(e.validate().unwrap_err().field_name(), "shape.radius_mm");
        e.shape = Shape::Box { length_mm: 5_000_000, width_mm: 1, height_mm: 1 };
        assert_eq!(e.validate().unwrap_err().field_name(), "shape.length_mm");
        let mut e = tower(EntityStatus::Standing);
        e.yaw_mdeg = 360_000;
        assert_eq!(e.validate().unwrap_err().field_name(), "yaw_mdeg");
    }

    #[test]
    fn the_name_limit_counts_characters_not_bytes() {
        let mut e = tower(EntityStatus::Standing);
        e.name = "Ж".repeat(70); // 70 characters, 140 bytes
        e.validate().unwrap();
        e.name = "Ж".repeat(120);
        e.validate().unwrap();
        e.name = "Ж".repeat(121);
        assert_eq!(e.validate().unwrap_err().field_name(), "name");
        // ASCII behaves as before.
        e.name = "a".repeat(120);
        e.validate().unwrap();
        e.name = "a".repeat(121);
        assert_eq!(e.validate().unwrap_err().field_name(), "name");
    }

    #[test]
    fn positions_beyond_ten_thousand_kilometres_are_rejected() {
        let mut e = tower(EntityStatus::Standing);
        e.pos = PointMm::new(crate::geom::MAX_COORD_MM, -crate::geom::MAX_COORD_MM);
        e.validate().unwrap();
        e.pos = PointMm::new(crate::geom::MAX_COORD_MM + 1, 0);
        assert_eq!(e.validate().unwrap_err().field_name(), "pos.x_mm");
        e.pos = PointMm::new(0, i64::MIN);
        assert_eq!(e.validate().unwrap_err().field_name(), "pos.y_mm");
    }

    #[test]
    fn a_fallen_tower_changes_footprint_and_height() {
        let up = tower(EntityStatus::Standing);
        let down = tower(EntityStatus::Fallen);
        assert_eq!(up.shape.local_footprint_mm(up.status), (-400, -400, 400, 400));
        assert_eq!(down.shape.local_footprint_mm(down.status), (0, -400, 30_000, 400));
        assert_eq!(up.shape.height_mm(up.status), 30_000);
        assert_eq!(down.shape.height_mm(down.status), 800);
        assert!(down.bounding_radius_mm() >= 30_000);
        assert!(up.bounding_radius_mm() < 1_000);
    }

    #[test]
    fn an_open_barrier_is_not_an_obstacle() {
        let mut b = Entity {
            id: EntityId::new("barrier-1").unwrap(),
            kind: EntityKind::Barrier,
            name: String::new(),
            pos: PointMm::from_m(0, 0),
            yaw_mdeg: 90_000,
            shape: Shape::Box { length_mm: 6_000, width_mm: 300, height_mm: 1_000 },
            status: EntityStatus::Intact,
        };
        assert!(b.is_obstacle());
        b.status = EntityStatus::Open;
        b.validate().unwrap();
        assert!(!b.is_obstacle());
    }

    #[test]
    fn serialised_names_are_stable() {
        let json = serde_json::to_string(&tower(EntityStatus::Fallen)).unwrap();
        assert!(json.contains("\"kind\":\"utility_tower\""), "{json}");
        assert!(json.contains("\"status\":\"fallen\""), "{json}");
        assert!(json.contains("\"type\":\"mast\""), "{json}");
        assert_eq!(EntityKind::UtilityTower.key(), "utility_tower");
        assert_eq!(EntityStatus::Fallen.key(), "fallen");
    }
}
