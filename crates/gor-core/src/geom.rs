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

/// Largest magnitude accepted for any authored horizontal or vertical
/// coordinate: 10,000 km, in millimetres. Records beyond it (entities,
/// landmarks, route vertices, air-path waypoints) are rejected by validation, so
/// every distance between accepted points is exact in 128-bit arithmetic and
/// fits an `i64` of micrometres.
pub const MAX_COORD_MM: i64 = 10_000_000_000;

/// Whether `v_mm` is within +-[`MAX_COORD_MM`].
pub const fn coord_in_range(v_mm: i64) -> bool {
    v_mm >= -MAX_COORD_MM && v_mm <= MAX_COORD_MM
}

/// Planimetric distance between two points, in micrometres, rounded to the
/// nearest micrometre; `None` if the result does not fit an `i64`. Integer-only
/// and overflow-free for any `i64` coordinates, so identical on every platform.
pub fn checked_distance_um(a: PointMm, b: PointMm) -> Option<i64> {
    let dx = (i128::from(b.x_mm) - i128::from(a.x_mm)).checked_mul(1_000)?;
    let dy = (i128::from(b.y_mm) - i128::from(a.y_mm)).checked_mul(1_000)?;
    let sq = dx.checked_mul(dx)?.checked_add(dy.checked_mul(dy)?)?;
    i64::try_from(isqrt_round_u128(sq as u128)).ok()
}

/// Planimetric distance between two points, in micrometres, rounded to the
/// nearest micrometre. Integer-only, so identical on every platform.
///
/// Never panics: a distance beyond `i64` micrometres (only possible for
/// coordinates far outside +-[`MAX_COORD_MM`]) saturates to `i64::MAX`. Use
/// [`checked_distance_um`] to detect that.
pub fn distance_um(a: PointMm, b: PointMm) -> i64 {
    checked_distance_um(a, b).unwrap_or(i64::MAX)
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
    fn checked_distance_reports_overflow_instead_of_panicking() {
        let o = PointMm::new(0, 0);
        assert_eq!(checked_distance_um(o, PointMm::from_m(3, 4)), Some(5_000_000));
        // The largest distance between points within the documented bound fits comfortably.
        let far = PointMm::new(MAX_COORD_MM, MAX_COORD_MM);
        let near = PointMm::new(-MAX_COORD_MM, -MAX_COORD_MM);
        assert_eq!(checked_distance_um(near, far), Some(28_284_271_247_462));
        // 1e16 mm (1e19 um) and the i64 extremes do not fit: None, never a panic.
        assert_eq!(checked_distance_um(o, PointMm::new(10_000_000_000_000_000, 0)), None);
        assert_eq!(checked_distance_um(PointMm::new(i64::MIN, 0), PointMm::new(i64::MAX, 0)), None);
        assert_eq!(checked_distance_um(PointMm::new(i64::MIN, i64::MIN), PointMm::new(i64::MAX, i64::MAX)), None);
        // The old signature still never panics: it saturates.
        assert_eq!(distance_um(o, PointMm::new(i64::MAX, i64::MIN)), i64::MAX);
        assert_eq!(distance_um(PointMm::new(i64::MIN, 0), PointMm::new(i64::MAX, 0)), i64::MAX);
    }

    #[test]
    fn the_coordinate_bound_is_ten_thousand_kilometres() {
        assert_eq!(MAX_COORD_MM, 10_000 * 1_000 * 1_000);
        assert!(coord_in_range(MAX_COORD_MM) && coord_in_range(-MAX_COORD_MM) && coord_in_range(0));
        assert!(!coord_in_range(MAX_COORD_MM + 1) && !coord_in_range(-MAX_COORD_MM - 1));
        assert!(!coord_in_range(i64::MIN) && !coord_in_range(i64::MAX));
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
