//! The height samples of one scene, and exact integer arithmetic over them.
//!
//! MuJoCo splits every height-field cell into two triangles along the **south-west to north-east**
//! diagonal (measured on this build; the `triangulation_*` tests pin it). [`Grid::ground_mm`]
//! evaluates that same surface in exact integer arithmetic, so entities and route pieces placed
//! "on the ground" sit on exactly the surface a ray hits, and the XML text that places them is a
//! pure function of the input.

use gor_core::terrain::SampleIx;

/// One scene's height samples with the fixed normalisation they are written with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grid {
    /// South-west sample of the patch, in the exercise lattice.
    pub origin: SampleIx,
    pub cols: u32,
    pub rows: u32,
    pub cell_mm: i64,
    pub z_min_mm: i64,
    pub z_max_mm: i64,
    pub z_quantum_mm: i64,
    /// Row-major, south row first (the order MuJoCo stores).
    pub heights_q: Vec<i16>,
}

impl Grid {
    pub fn west_mm(&self) -> i64 {
        self.origin.i * self.cell_mm
    }
    pub fn south_mm(&self) -> i64 {
        self.origin.j * self.cell_mm
    }
    pub fn east_mm(&self) -> i64 {
        self.west_mm() + i64::from(self.cols - 1) * self.cell_mm
    }
    pub fn north_mm(&self) -> i64 {
        self.south_mm() + i64::from(self.rows - 1) * self.cell_mm
    }

    /// Whether the point lies on the patch (edges included).
    pub fn contains(&self, x_mm: i64, y_mm: i64) -> bool {
        (self.west_mm()..=self.east_mm()).contains(&x_mm)
            && (self.south_mm()..=self.north_mm()).contains(&y_mm)
    }

    /// Distance-squared from a point to the patch rectangle (0 inside), in mm^2.
    pub fn distance_sq_to_mm2(&self, x_mm: i64, y_mm: i64) -> i128 {
        rect_distance_sq_mm2(
            (
                self.west_mm(),
                self.south_mm(),
                self.east_mm(),
                self.north_mm(),
            ),
            x_mm,
            y_mm,
        )
    }

    /// Stored height of node (`col`, `row`), millimetres.
    pub fn node_mm(&self, col: u32, row: u32) -> i64 {
        i64::from(self.heights_q[row as usize * self.cols as usize + col as usize])
            * self.z_quantum_mm
    }

    /// Normalised value MuJoCo stores for a stored quantum: `(h - z_min) / (z_max - z_min)`.
    /// Fixed by the pack-wide range, so an edit never rescales any other sample.
    pub fn normalised(&self, q: i16) -> f32 {
        let h = i64::from(q) * self.z_quantum_mm;
        ((h - self.z_min_mm) as f64 / (self.z_max_mm - self.z_min_mm) as f64) as f32
    }

    /// Height of MuJoCo's triangulated surface at a point, millimetres, rounded to nearest (ties
    /// away from zero). Points outside the patch are clamped onto it first.
    pub fn ground_mm(&self, x_mm: i64, y_mm: i64) -> i64 {
        let cell = self.cell_mm;
        let fx = x_mm.clamp(self.west_mm(), self.east_mm()) - self.west_mm();
        let fy = y_mm.clamp(self.south_mm(), self.north_mm()) - self.south_mm();
        // The last row/column of nodes belongs to the last cell (u or v = cell there).
        let c = ((fx / cell) as u32).min(self.cols - 2);
        let r = ((fy / cell) as u32).min(self.rows - 2);
        let u = i128::from(fx - i64::from(c) * cell);
        let v = i128::from(fy - i64::from(r) * cell);
        let h = |dc: u32, dr: u32| i128::from(self.node_mm(c + dc, r + dr));
        let (h00, h10, h01, h11) = (h(0, 0), h(1, 0), h(0, 1), h(1, 1));
        let cell = i128::from(cell);
        // Lower-right triangle (SW, SE, NE) when v <= u, upper-left (SW, NE, NW) otherwise.
        let num = if v <= u {
            h00 * cell + u * (h10 - h00) + v * (h11 - h10)
        } else {
            h00 * cell + v * (h01 - h00) + u * (h11 - h01)
        };
        div_round(num, cell) as i64
    }
}

/// Distance-squared from a point to the closed rectangle `(west, south, east, north)`
/// (0 inside), in mm^2.
pub(crate) fn rect_distance_sq_mm2(rect: (i64, i64, i64, i64), x_mm: i64, y_mm: i64) -> i128 {
    let (west, south, east, north) = rect;
    let (x, y) = (i128::from(x_mm), i128::from(y_mm));
    let dx = (i128::from(west) - x).max(x - i128::from(east)).max(0);
    let dy = (i128::from(south) - y).max(y - i128::from(north)).max(0);
    dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
}

/// `n / d` rounded to nearest, ties away from zero; `d` positive.
pub(crate) fn div_round(n: i128, d: i128) -> i128 {
    debug_assert!(d > 0);
    if n >= 0 {
        (n + d / 2) / d
    } else {
        -((-n + d / 2) / d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: u32, rows: u32, f: impl Fn(u32, u32) -> i16) -> Grid {
        let mut heights_q = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                heights_q.push(f(c, r));
            }
        }
        Grid {
            origin: SampleIx::new(10, -4),
            cols,
            rows,
            cell_mm: 16_000,
            z_min_mm: -100_000,
            z_max_mm: 900_000,
            z_quantum_mm: 100,
            heights_q,
        }
    }

    #[test]
    fn nodes_are_exact_and_the_surface_is_two_triangles_per_cell() {
        // Only the south-west node of the first cell is raised (10 m).
        let g = grid(3, 3, |c, r| if (c, r) == (0, 0) { 100 } else { 0 });
        let (x0, y0) = (g.west_mm(), g.south_mm());
        assert_eq!(g.ground_mm(x0, y0), 10_000);
        // u = 1/4, v = 3/4 -> upper triangle: h = h00 * (1 - v) = 2.5 m (a bilinear surface gives 1.875 m).
        assert_eq!(g.ground_mm(x0 + 4_000, y0 + 12_000), 2_500);
        // u = 3/4, v = 1/4 -> lower triangle: h = h00 * (1 - u) = 2.5 m.
        assert_eq!(g.ground_mm(x0 + 12_000, y0 + 4_000), 2_500);
        // On the diagonal both triangles agree: 1 - u.
        assert_eq!(g.ground_mm(x0 + 8_000, y0 + 8_000), 5_000);
        // Far corner node.
        assert_eq!(g.ground_mm(g.east_mm(), g.north_mm()), 0);
    }

    #[test]
    fn points_outside_are_clamped_and_distance_is_zero_inside() {
        let g = grid(3, 3, |c, r| (c + 10 * r) as i16);
        assert!(g.contains(g.west_mm(), g.north_mm()));
        assert!(!g.contains(g.east_mm() + 1, g.south_mm()));
        assert_eq!(
            g.ground_mm(g.west_mm() - 99_999, g.south_mm() - 5),
            g.node_mm(0, 0)
        );
        assert_eq!(g.distance_sq_to_mm2(g.west_mm() + 1, g.south_mm() + 1), 0);
        assert_eq!(g.distance_sq_to_mm2(g.east_mm() + 3, g.south_mm() - 4), 25);
    }

    #[test]
    fn normalisation_is_fixed_by_the_pack_range() {
        let g = grid(2, 2, |_, _| 0);
        assert_eq!(g.normalised(-1000), 0.0); // z_min
        assert_eq!(g.normalised(9000), 1.0); // z_max
        assert!((g.normalised(0) - 0.1).abs() < 1e-7);
    }

    #[test]
    fn rounding_is_to_nearest_away_from_zero() {
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(-5, 2), -3);
        assert_eq!(div_round(4, 3), 1);
        assert_eq!(div_round(-4, 3), -1);
    }
}
