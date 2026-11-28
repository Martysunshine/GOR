//! Planning a terrain brush into exact sample changes.
//!
//! [`plan_brush`] is the only place a brush is ever evaluated. It turns a
//! circle, a delta and a falloff into a [`EditCommand::TerrainPatch`] that
//! stores every sample's old and new value. Reopening a revision applies those
//! stored samples; it never calls this module again, so a later change to the
//! falloff maths cannot alter an already-saved scenario.
//!
//! All arithmetic is integer. Weights are fixed point with `WEIGHT_ONE` as
//! 1.0; the distance ratio comes from an exact integer square root.
//!
//! The change applied to a sample is `delta_mm * weight`, **snapped to whole
//! stored quanta** (round to nearest, ties away from zero) and added to the
//! stored value, then clamped to the pack's height range. Samples whose value
//! would not change are left out of the patch.

use crate::command::{EditCommand, Falloff, SampleChange, TerrainFootprint};
use crate::error::FieldError;
use crate::ops::MAX_PATCH_SAMPLES;
use gor_core::geom::{PointMm, div_floor, isqrt_u128};
use gor_core::ids::CommandId;
use gor_core::terrain::SampleIx;
use gor_core::units::mm_as_m;
use gor_core::world::World;
use serde::{Deserialize, Serialize};

/// Smallest brush radius (16 m).
pub const MIN_RADIUS_MM: i64 = 16_000;
/// Largest brush radius (400 m).
pub const MAX_RADIUS_MM: i64 = 400_000;
/// Smallest brush delta magnitude (0.1 m).
pub const MIN_ABS_DELTA_MM: i64 = 100;
/// Largest brush delta magnitude (100 m).
pub const MAX_ABS_DELTA_MM: i64 = 100_000;

/// Fixed-point 1.0 for falloff weights.
const WEIGHT_ONE: i64 = 1 << 20;
/// `log2(WEIGHT_ONE)`, twice: the shift that lets one integer square root
/// return a distance ratio in `WEIGHT_ONE` units.
const WEIGHT_SHIFT_SQ: u32 = 40;
/// A brush this fine-grained would visit more lattice points than any patch may hold.
const MAX_LATTICE_POINTS: i128 = 4_000_000;

/// A raise or lower of a bounded circular patch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brush {
    /// ID the resulting command will carry.
    pub command_id: CommandId,
    pub center: PointMm,
    /// 16 m ..= 400 m.
    pub radius_mm: i64,
    /// Signed height change at the centre, 0.1 m ..= 100 m in magnitude.
    pub delta_mm: i64,
    pub falloff: Falloff,
}

/// Round `num / den` to nearest, ties away from zero. `den` must be positive.
fn round_div(num: i128, den: i128) -> i128 {
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

/// Weight in `0..=WEIGHT_ONE` of a sample at squared distance `d2_mm2` from the
/// centre of a brush of radius `r_mm` (`d2_mm2 <= r_mm^2`).
pub(crate) fn weight(falloff: Falloff, d2_mm2: u128, r_mm: i64) -> i64 {
    if falloff == Falloff::Flat {
        return WEIGHT_ONE;
    }
    let r2 = (r_mm as u128) * (r_mm as u128);
    // d / r in WEIGHT_ONE units, rounded down: sqrt((d2 << 40) / r2).
    let ratio = isqrt_u128((d2_mm2 << WEIGHT_SHIFT_SQ) / r2) as i64;
    let t = (WEIGHT_ONE - ratio).clamp(0, WEIGHT_ONE);
    match falloff {
        Falloff::Flat => WEIGHT_ONE,
        Falloff::Linear => t,
        Falloff::Smooth => {
            // 3t^2 - 2t^3 = t^2 (3 - 2t), in WEIGHT_ONE units.
            let t = i128::from(t);
            let one = i128::from(WEIGHT_ONE);
            round_div(t * t * (3 * one - 2 * t), one * one) as i64
        }
    }
}

/// Plan `brush` against `world`'s current terrain.
///
/// Errors name the field: `radius_mm`, `delta_mm` or `center`. A brush whose
/// circle reaches samples that are not loaded fails on `radius_mm` (or on
/// `center` when the centre itself is off the loaded terrain).
pub fn plan_brush(world: &World, brush: &Brush) -> Result<EditCommand, Vec<FieldError>> {
    let mut errs = Vec::new();
    if !(MIN_RADIUS_MM..=MAX_RADIUS_MM).contains(&brush.radius_mm) {
        errs.push(FieldError::new(
            "radius_mm",
            format!(
                "must be between {} m and {} m (got {} m)",
                mm_as_m(MIN_RADIUS_MM),
                mm_as_m(MAX_RADIUS_MM),
                mm_as_m(brush.radius_mm)
            ),
        ));
    }
    if !(MIN_ABS_DELTA_MM.unsigned_abs()..=MAX_ABS_DELTA_MM.unsigned_abs())
        .contains(&brush.delta_mm.unsigned_abs())
    {
        errs.push(FieldError::new(
            "delta_mm",
            format!(
                "must be between {} m and {} m in size, raising or lowering (got {} m)",
                mm_as_m(MIN_ABS_DELTA_MM),
                mm_as_m(MAX_ABS_DELTA_MM),
                mm_as_m(brush.delta_mm)
            ),
        ));
    }
    if !errs.is_empty() {
        return Err(errs);
    }

    let terrain = &world.terrain;
    let spec = *terrain.spec();
    if terrain.height_mm_at(brush.center).is_none() {
        return Err(vec![FieldError::new(
            "center",
            format!(
                "({}, {}) m is outside the loaded terrain",
                mm_as_m(brush.center.x_mm),
                mm_as_m(brush.center.y_mm)
            ),
        )]);
    }

    let (cx, cy, r, cell) = (
        brush.center.x_mm,
        brush.center.y_mm,
        brush.radius_mm,
        spec.cell_mm,
    );
    let (i_lo, i_hi) = (div_floor(cx - r, cell), div_floor(cx + r, cell) + 1);
    let (j_lo, j_hi) = (div_floor(cy - r, cell), div_floor(cy + r, cell) + 1);
    let lattice_points = i128::from(i_hi - i_lo + 1) * i128::from(j_hi - j_lo + 1);
    if lattice_points > MAX_LATTICE_POINTS {
        return Err(vec![FieldError::new(
            "radius_mm",
            "covers too many samples for this terrain resolution; use a smaller radius",
        )]);
    }

    let z_min_q = spec.z_min_mm / spec.z_quantum_mm;
    let z_max_q = spec.z_max_mm / spec.z_quantum_mm;
    let r2 = i128::from(r) * i128::from(r);
    let mut changes = Vec::new();
    let mut unloaded = 0usize;
    let mut first_unloaded = None;
    for i in i_lo..=i_hi {
        for j in j_lo..=j_hi {
            let dx = i128::from(i) * i128::from(cell) - i128::from(cx);
            let dy = i128::from(j) * i128::from(cell) - i128::from(cy);
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let ix = SampleIx::new(i, j);
            let Some(old_q) = terrain.height_q(ix) else {
                unloaded += 1;
                first_unloaded.get_or_insert(ix);
                continue;
            };
            let w = weight(brush.falloff, d2 as u128, r);
            // delta * weight / (WEIGHT_ONE * quantum), in whole quanta, rounded once.
            let dq = round_div(
                i128::from(brush.delta_mm) * i128::from(w),
                i128::from(WEIGHT_ONE) * i128::from(spec.z_quantum_mm),
            );
            let new_q =
                (i128::from(old_q) + dq).clamp(i128::from(z_min_q), i128::from(z_max_q)) as i16;
            if new_q != old_q {
                changes.push(SampleChange { ix, old_q, new_q });
            }
        }
    }

    if unloaded > 0 {
        let first = first_unloaded.unwrap_or_default();
        return Err(vec![FieldError::new(
            "radius_mm",
            format!(
                "the brush reaches {unloaded} sample(s) outside the loaded terrain (first at sample ({}, {}))",
                first.i, first.j
            ),
        )]);
    }
    if changes.is_empty() {
        return Err(vec![FieldError::new(
            "delta_mm",
            "no sample would change (the terrain under the brush is already at the height limit)",
        )]);
    }
    if changes.len() > MAX_PATCH_SAMPLES {
        return Err(vec![FieldError::new(
            "radius_mm",
            format!(
                "the brush would change {} samples; a patch may change at most {MAX_PATCH_SAMPLES}",
                changes.len()
            ),
        )]);
    }

    Ok(EditCommand::TerrainPatch {
        command_id: brush.command_id.clone(),
        footprint: TerrainFootprint {
            center: brush.center,
            radius_mm: brush.radius_mm,
            delta_mm: brush.delta_mm,
            falloff: brush.falloff,
        },
        changes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: i64 = 32_000;

    #[test]
    fn weights_hit_their_end_points() {
        for falloff in [Falloff::Flat, Falloff::Linear, Falloff::Smooth] {
            assert_eq!(weight(falloff, 0, R), WEIGHT_ONE, "{falloff:?} centre");
        }
        let edge = (R as u128) * (R as u128);
        assert_eq!(weight(Falloff::Flat, edge, R), WEIGHT_ONE);
        assert_eq!(weight(Falloff::Linear, edge, R), 0);
        assert_eq!(weight(Falloff::Smooth, edge, R), 0);
    }

    #[test]
    fn half_radius_is_exactly_half_for_linear_and_smooth() {
        let half = (R as u128 / 2) * (R as u128 / 2);
        assert_eq!(weight(Falloff::Linear, half, R), WEIGHT_ONE / 2);
        assert_eq!(weight(Falloff::Smooth, half, R), WEIGHT_ONE / 2);
    }

    #[test]
    fn weights_never_increase_with_distance() {
        for falloff in [Falloff::Flat, Falloff::Linear, Falloff::Smooth] {
            let mut last = i64::MAX;
            for d in (0..=R).step_by(250) {
                let w = weight(falloff, (d as u128) * (d as u128), R);
                assert!(w <= last, "{falloff:?} at {d}: {w} > {last}");
                assert!((0..=WEIGHT_ONE).contains(&w));
                last = w;
            }
        }
    }

    #[test]
    fn smooth_is_below_linear_in_the_outer_half_and_above_in_the_inner() {
        let outer = (R as u128 * 3 / 4) * (R as u128 * 3 / 4);
        let inner = (R as u128 / 4) * (R as u128 / 4);
        assert!(weight(Falloff::Smooth, outer, R) < weight(Falloff::Linear, outer, R));
        assert!(weight(Falloff::Smooth, inner, R) > weight(Falloff::Linear, inner, R));
    }

    #[test]
    fn rounding_is_to_nearest_with_ties_away_from_zero() {
        assert_eq!(round_div(15, 10), 2);
        assert_eq!(round_div(-15, 10), -2);
        assert_eq!(round_div(14, 10), 1);
        assert_eq!(round_div(-14, 10), -1);
        assert_eq!(round_div(5, 10), 1);
        assert_eq!(round_div(-5, 10), -1);
        assert_eq!(round_div(4, 10), 0);
        assert_eq!(round_div(0, 10), 0);
    }
}
