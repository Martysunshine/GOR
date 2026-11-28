//! Deterministic synthetic terrain used by the spike.
//!
//! Deliberately asymmetric so that a flipped or transposed height field is obvious: a hill about
//! 120 m high in the north-east quadrant and a valley about 40 m deep in the south-west quadrant
//! on a gently rolling base. x = east, y = north, z = up, metres.

/// Edge length of the square terrain tile, metres. The tile is centred on the origin.
pub const TILE_M: f64 = 3072.0;
pub const HALF_TILE_M: f64 = TILE_M / 2.0;

/// The fixed height range the normalised MuJoCo height field maps onto. Chosen up front and wider
/// than the terrain so that edits never force a renormalisation of every sample:
/// `normalised = (h - Z_MIN_M) / (Z_MAX_M - Z_MIN_M)`.
pub const Z_MIN_M: f64 = -100.0;
pub const Z_MAX_M: f64 = 300.0;
pub const Z_RANGE_M: f64 = Z_MAX_M - Z_MIN_M;

pub const HILL_CENTRE: [f64; 2] = [768.0, 768.0];
pub const HILL_HEIGHT_M: f64 = 120.0;
pub const HILL_SIGMA_M: f64 = 300.0;
pub const VALLEY_CENTRE: [f64; 2] = [-768.0, -768.0];
pub const VALLEY_DEPTH_M: f64 = 40.0;
pub const VALLEY_SIGMA_M: f64 = 350.0;

pub const BUILDING_XY: [f64; 2] = [208.0, -144.0];
pub const BUILDING_HALF: [f64; 3] = [5.0, 4.0, 3.0];
pub const TOWER_XY: [f64; 2] = [-304.0, 304.0];
pub const TOWER_HEIGHT_M: f64 = 30.0;
pub const TOWER_RADIUS_M: f64 = 1.5;

/// Terrain height in metres at a world position.
pub fn height(x: f64, y: f64) -> f64 {
    let base = 8.0 * (x / 400.0).sin() * (y / 300.0).cos() + 5.0 * ((x + y) / 250.0).sin();
    let gauss = |c: [f64; 2], sigma: f64| {
        let (dx, dy) = (x - c[0], y - c[1]);
        (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp()
    };
    base + HILL_HEIGHT_M * gauss(HILL_CENTRE, HILL_SIGMA_M) - VALLEY_DEPTH_M * gauss(VALLEY_CENTRE, VALLEY_SIGMA_M)
}

/// World position of sample node (`row`, `col`) of an `n` x `n` grid over the tile.
///
/// MuJoCo stores height-field rows south to north: row 0 is y = -HALF_TILE (south edge), column 0
/// is x = -HALF_TILE (west edge), and `hfield_data[row * ncol + col]`.
pub fn node_xy(n: usize, row: usize, col: usize) -> [f64; 2] {
    let step = TILE_M / (n - 1) as f64;
    [-HALF_TILE_M + col as f64 * step, -HALF_TILE_M + row as f64 * step]
}

/// Height in metres -> the normalised `f32` MuJoCo stores.
pub fn normalise(h: f64) -> f32 {
    ((h - Z_MIN_M) / Z_RANGE_M) as f32
}

/// The normalised `f32` MuJoCo stores -> height in metres, the way MuJoCo evaluates it.
pub fn denormalise(v: f32) -> f64 {
    Z_MIN_M + v as f64 * Z_RANGE_M
}

/// Row-major, south-to-north normalised samples for an `n` x `n` grid.
pub fn normalised_grid(n: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(n * n);
    for row in 0..n {
        for col in 0..n {
            let [x, y] = node_xy(n, row, col);
            out.push(normalise(height(x, y)));
        }
    }
    out
}

/// Bilinear-free reference: the height MuJoCo should report inside a cell, given that it splits
/// each cell into two triangles. `diagonal_sw_ne` selects the split along the SW-NE diagonal.
pub fn triangulated_height(n: usize, x: f64, y: f64, diagonal_sw_ne: bool) -> f64 {
    let step = TILE_M / (n - 1) as f64;
    let fx = ((x + HALF_TILE_M) / step).clamp(0.0, (n - 1) as f64);
    let fy = ((y + HALF_TILE_M) / step).clamp(0.0, (n - 1) as f64);
    let c0 = (fx.floor() as usize).min(n - 2);
    let r0 = (fy.floor() as usize).min(n - 2);
    let (u, v) = (fx - c0 as f64, fy - r0 as f64);
    let h = |r: usize, c: usize| {
        let [nx, ny] = node_xy(n, r, c);
        denormalise(normalise(height(nx, ny)))
    };
    let (h00, h10, h01, h11) = (h(r0, c0), h(r0, c0 + 1), h(r0 + 1, c0), h(r0 + 1, c0 + 1));
    if diagonal_sw_ne {
        // Triangles (00, 10, 11) below the diagonal and (00, 11, 01) above it.
        if u >= v { h00 + u * (h10 - h00) + v * (h11 - h10) } else { h00 + u * (h11 - h01) + v * (h01 - h00) }
    } else {
        // Triangles (00, 10, 01) and (10, 11, 01), split along the NW-SE diagonal.
        if u + v <= 1.0 {
            h00 + u * (h10 - h00) + v * (h01 - h00)
        } else {
            h11 + (1.0 - u) * (h01 - h11) + (1.0 - v) * (h10 - h11)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hill_is_north_east_and_valley_south_west() {
        let hill = height(HILL_CENTRE[0], HILL_CENTRE[1]);
        let valley = height(VALLEY_CENTRE[0], VALLEY_CENTRE[1]);
        assert!(hill > 100.0 && hill < 140.0, "{hill}");
        assert!(valley < -25.0 && valley > -60.0, "{valley}");
        assert!(height(768.0, -768.0).abs() < 20.0);
        assert!(height(-768.0, 768.0).abs() < 20.0);
    }

    #[test]
    fn peaks_fall_on_sample_nodes() {
        for n in [129usize, 193, 257] {
            let step = TILE_M / (n - 1) as f64;
            let col = (HILL_CENTRE[0] + HALF_TILE_M) / step;
            assert_eq!(col.fract(), 0.0, "n={n}");
            assert_eq!(node_xy(n, col as usize, col as usize), HILL_CENTRE);
        }
    }

    #[test]
    fn range_has_headroom() {
        let g = normalised_grid(193);
        let (lo, hi) = g.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        assert!(lo > 0.05 && hi < 0.7, "{lo} {hi}");
    }
}
