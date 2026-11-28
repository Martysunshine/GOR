//! Integer geometry in the exercise frame (`x` east, `y` north, `z` up).

use serde::{Deserialize, Serialize};

/// A horizontal position, millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub struct PointMm {
    pub x_mm: i64,
    pub y_mm: i64,
}

impl PointMm {
    pub const fn new(x_mm: i64, y_mm: i64) -> Self {
        Self { x_mm, y_mm }
    }
    /// From whole metres.
    pub const fn from_m(x_m: i64, y_m: i64) -> Self {
        Self { x_mm: x_m * 1_000, y_mm: y_m * 1_000 }
    }
    pub const fn with_z(self, z_mm: i64) -> PosMm {
        PosMm { x_mm: self.x_mm, y_mm: self.y_mm, z_mm }
    }
}

/// A 3D position, millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub struct PosMm {
    pub x_mm: i64,
    pub y_mm: i64,
    pub z_mm: i64,
}

impl PosMm {
    pub const fn new(x_mm: i64, y_mm: i64, z_mm: i64) -> Self {
        Self { x_mm, y_mm, z_mm }
    }
    pub const fn from_m(x_m: i64, y_m: i64, z_m: i64) -> Self {
        Self { x_mm: x_m * 1_000, y_mm: y_m * 1_000, z_mm: z_m * 1_000 }
    }
    pub const fn xy(self) -> PointMm {
        PointMm { x_mm: self.x_mm, y_mm: self.y_mm }
    }
}

/// An axis-aligned rectangle, millimetres, inclusive of `min`, exclusive of `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RectMm {
    pub min: PointMm,
    pub max: PointMm,
}

impl RectMm {
    pub fn contains(&self, p: PointMm) -> bool {
        p.x_mm >= self.min.x_mm && p.x_mm < self.max.x_mm && p.y_mm >= self.min.y_mm && p.y_mm < self.max.y_mm
    }
    pub fn width_mm(&self) -> i64 {
        self.max.x_mm - self.min.x_mm
    }
    pub fn height_mm(&self) -> i64 {
        self.max.y_mm - self.min.y_mm
    }
    /// Smallest rectangle containing both.
    pub fn union(&self, other: &RectMm) -> RectMm {
        RectMm {
            min: PointMm::new(self.min.x_mm.min(other.min.x_mm), self.min.y_mm.min(other.min.y_mm)),
            max: PointMm::new(self.max.x_mm.max(other.max.x_mm), self.max.y_mm.max(other.max.y_mm)),
        }
    }
}

/// Floor of the square root of `n`.
pub fn isqrt_u128(n: u128) -> u128 {
    n.isqrt()
}

/// Square root of `n` rounded to the nearest integer (ties round up).
pub fn isqrt_round_u128(n: u128) -> u128 {
    let r = n.isqrt();
    // (r + 0.5)^2 = r^2 + r + 0.25, so round up when n - r^2 > r.
    if n - r * r > r { r + 1 } else { r }
}

/// Planimetric distance between two points, in micrometres, rounded to the
/// nearest micrometre. Integer-only, so identical on every platform.
pub fn distance_um(a: PointMm, b: PointMm) -> i64 {
    let dx = i128::from(b.x_mm - a.x_mm) * 1_000;
    let dy = i128::from(b.y_mm - a.y_mm) * 1_000;
    let sq = (dx * dx + dy * dy) as u128;
    i64::try_from(isqrt_round_u128(sq)).expect("distance fits in i64 micrometres")
}

/// `a * b / c` in 128-bit, rounded to nearest (ties away from zero).
/// `c` must be positive.
pub fn mul_div_round(a: i64, b: i64, c: i64) -> i64 {
    assert!(c > 0, "divisor must be positive");
    let num = i128::from(a) * i128::from(b);
    let c = i128::from(c);
    let q = if num >= 0 { (num + c / 2) / c } else { -((-num + c / 2) / c) };
    i64::try_from(q).expect("mul_div_round result fits in i64")
}

/// Floor division for possibly negative numerators; `d` must be positive.
pub fn div_floor(n: i64, d: i64) -> i64 {
    n.div_euclid(d)
}

/// Non-negative remainder; `d` must be positive.
pub fn rem_floor(n: i64, d: i64) -> i64 {
    n.rem_euclid(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_matches_known_triangles() {
        // 3-4-5 in metres.
        assert_eq!(distance_um(PointMm::from_m(0, 0), PointMm::from_m(3, 4)), 5_000_000);
        // Order and sign do not matter.
        assert_eq!(distance_um(PointMm::from_m(3, 4), PointMm::from_m(0, 0)), 5_000_000);
        assert_eq!(distance_um(PointMm::from_m(-3, -4), PointMm::from_m(0, 0)), 5_000_000);
        // 1 m diagonal = sqrt(2) m = 1_414_213.56... um -> rounds to ...214.
        assert_eq!(distance_um(PointMm::from_m(0, 0), PointMm::from_m(1, 1)), 1_414_214);
        // Zero length.
        assert_eq!(distance_um(PointMm::from_m(7, 7), PointMm::from_m(7, 7)), 0);
        // 80 km fits comfortably.
        assert_eq!(distance_um(PointMm::from_m(0, 0), PointMm::from_m(80_000, 0)), 80_000_000_000);
    }

    #[test]
    fn rounding_square_root() {
        assert_eq!(isqrt_round_u128(0), 0);
        assert_eq!(isqrt_round_u128(2), 1); // 1.414
        assert_eq!(isqrt_round_u128(3), 2); // 1.732
        assert_eq!(isqrt_round_u128(6), 2); // 2.449
        assert_eq!(isqrt_round_u128(7), 3); // 2.646
        assert_eq!(isqrt_round_u128(1_000_000), 1_000);
    }

    #[test]
    fn mul_div_rounds_to_nearest_away_from_zero_on_ties() {
        assert_eq!(mul_div_round(10, 1, 4), 3); // 2.5 -> 3
        assert_eq!(mul_div_round(-10, 1, 4), -3); // -2.5 -> -3
        assert_eq!(mul_div_round(9, 1, 4), 2); // 2.25 -> 2
        assert_eq!(mul_div_round(i64::MAX / 2, 2, 2), i64::MAX / 2);
    }

    #[test]
    fn floor_division_handles_negative_coordinates() {
        assert_eq!(div_floor(-1, 64), -1);
        assert_eq!(rem_floor(-1, 64), 63);
        assert_eq!(div_floor(-64, 64), -1);
        assert_eq!(rem_floor(-64, 64), 0);
        assert_eq!(div_floor(63, 64), 0);
    }

    #[test]
    fn rect_contains_is_half_open() {
        let r = RectMm { min: PointMm::new(0, 0), max: PointMm::new(10, 10) };
        assert!(r.contains(PointMm::new(0, 0)));
        assert!(r.contains(PointMm::new(9, 9)));
        assert!(!r.contains(PointMm::new(10, 0)));
    }
}
