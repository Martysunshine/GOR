//! The terrain's colour map: hypsometric tint, slope-dependent rock, a fine grass grain and a
//! baked hill-shade, written into the compiled model's `terrain_tex` texture.
//!
//! MuJoCo cannot colour a height field per vertex and an MJCF string cannot carry pixels, so the
//! texture is declared empty (`builtin="none"`) and filled after compile, exactly like the height
//! samples. It is a **pure function of the grid** (integer hashing, `+ - * /` and `sqrt` only, no
//! transcendental functions), so equal terrain gives byte-identical texels; an edit re-bakes it.
//! Fine detail lives at one to three texels (the 30 m cells of a surface model are 5 m per texel
//! here), field-sized tints on flat ground break up the large blobs. The colours use the pack-wide fixed height range, so an edit never recolours distant ground.
//! The texture covers the whole height field once: texel (0, 0) is its south-west corner.
//!
//! A scene with map layers uses [`bake_layered`] instead: the painted land cover of
//! [`crate::maplayers`], shaded by the same sun (Ridge Road and other packs without layers keep
//! [`bake`], byte for byte).

use crate::grid::Grid;

/// Texels per grid cell along each axis (the texture is capped at [`MAX_SIDE`]).
const TEXELS_PER_CELL: u32 = 6;
const MAX_SIDE: u32 = 1024;
const MIN_SIDE: u32 = 16;

/// Direction *towards* the sun (the same as the light in the scene, mirrored), unit length.
/// Light travels along (-0.62, -0.42, -0.66); |v| = 1.0 within 2e-3, normalised below.
const SUN: [f64; 3] = [0.62, 0.42, 0.66];

/// Side length in texels for a grid dimension of `samples` nodes.
fn side(samples: u32) -> u32 {
    (samples.saturating_sub(1).max(1) * TEXELS_PER_CELL).clamp(MIN_SIDE, MAX_SIDE)
}

/// `(width, height)` of the texture of a grid.
pub(crate) fn size_of(g: &Grid) -> (u32, u32) {
    (side(g.cols), side(g.rows))
}

pub(crate) fn hash(x: i64, y: i64, seed: u64) -> f64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h & 0xFFFF) as f64 / 65535.0
}

/// Value noise in `[0, 1]` at a lattice of `cell` texels.
pub(crate) fn value_noise(x: f64, y: f64, cell: f64, seed: u64) -> f64 {
    let (fx, fy) = (x / cell, y / cell);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let (sx, sy) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
    let (ix, iy) = (ix as i64, iy as i64);
    let a = hash(ix, iy, seed);
    let b = hash(ix + 1, iy, seed);
    let c = hash(ix, iy + 1, seed);
    let d = hash(ix + 1, iy + 1, seed);
    (a + (b - a) * sx) + ((c + (d - c) * sx) - (a + (b - a) * sx)) * sy
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn smooth(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Hypsometric ramp: lowland green, meadow, dry olive, brown, pale rock.
fn ramp(t: f64) -> [f64; 3] {
    const STOPS: [(f64, [f64; 3]); 5] = [
        (0.00, [0.27, 0.42, 0.20]),
        (0.30, [0.40, 0.52, 0.26]),
        (0.55, [0.52, 0.52, 0.30]),
        (0.78, [0.50, 0.42, 0.32]),
        (1.00, [0.74, 0.72, 0.68]),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        if t <= w[1].0 {
            return mix(w[0].1, w[1].1, (t - w[0].0) / (w[1].0 - w[0].0));
        }
    }
    STOPS[4].1
}

/// Metres of height at a (fractional) node position, bilinear, clamped to the grid.
struct Heights<'a> {
    g: &'a Grid,
}

impl Heights<'_> {
    fn node(&self, c: i64, r: i64) -> f64 {
        let c = c.clamp(0, i64::from(self.g.cols) - 1) as u32;
        let r = r.clamp(0, i64::from(self.g.rows) - 1) as u32;
        self.g.node_mm(c, r) as f64 / 1000.0
    }
    /// Central-difference gradient (dz/dx, dz/dy) at a node, m per m.
    fn gradient(&self, c: i64, r: i64) -> (f64, f64) {
        let span = 2.0 * self.g.cell_mm as f64 / 1000.0;
        (
            (self.node(c + 1, r) - self.node(c - 1, r)) / span,
            (self.node(c, r + 1) - self.node(c, r - 1)) / span,
        )
    }
    fn bilinear<F: Fn(i64, i64) -> f64>(f: F, x: f64, y: f64) -> f64 {
        let (c, r) = (x.floor(), y.floor());
        let (tx, ty) = (x - c, y - r);
        let (c, r) = (c as i64, r as i64);
        let a = f(c, r);
        let b = f(c + 1, r);
        let cc = f(c, r + 1);
        let d = f(c + 1, r + 1);
        (a + (b - a) * tx) + ((cc + (d - cc) * tx) - (a + (b - a) * tx)) * ty
    }
}

/// RGB8 texels (row-major, row 0 = south) of the whole height field.
pub(crate) fn bake(g: &Grid) -> (u32, u32, Vec<u8>) {
    let (w, h) = size_of(g);
    let hs = Heights { g };
    let len = (SUN[0] * SUN[0] + SUN[1] * SUN[1] + SUN[2] * SUN[2]).sqrt();
    let sun = [SUN[0] / len, SUN[1] / len, SUN[2] / len];
    let flat = sun[2];
    let range = ((g.z_max_mm - g.z_min_mm).max(1)) as f64 / 1000.0;
    let z0 = g.z_min_mm as f64 / 1000.0;
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for ty in 0..h {
        for tx in 0..w {
            // Grid coordinates of the texel centre-line: texel 0 is node 0, texel w-1 the last node.
            let gx = tx as f64 / (w - 1) as f64 * f64::from(g.cols - 1);
            let gy = ty as f64 / (h - 1) as f64 * f64::from(g.rows - 1);
            let z = Heights::bilinear(|c, r| hs.node(c, r), gx, gy);
            let dx = Heights::bilinear(|c, r| hs.gradient(c, r).0, gx, gy);
            let dy = Heights::bilinear(|c, r| hs.gradient(c, r).1, gx, gy);
            let slope = (dx * dx + dy * dy).sqrt();

            // Terrain-scale variation (patches of drier / lusher ground) and a fine grain.
            let (fx, fy) = (tx as f64, ty as f64);
            let patch = value_noise(fx, fy, 23.0, 1) * 0.6 + value_noise(fx, fy, 7.0, 2) * 0.4;
            let grain = hash(tx as i64, ty as i64, 3) - 0.5;

            let t = ((z - z0) / range + (patch - 0.5) * 0.18).clamp(0.0, 1.0);
            let mut rgb = ramp(t);
            // Steep ground is bare rock.
            rgb = mix(rgb, [0.47, 0.44, 0.40], smooth(0.35, 0.80, slope));
            // Fine-scale detail at 1-3 texels, and a field pattern on flat lowland: brick-offset
            // rectangles of a slightly different crop colour with a dark hedge line between them.
            let detail = (value_noise(fx, fy, 2.0, 4) - 0.5) * 0.16
                + (value_noise(fx, fy, 3.0, 5) - 0.5) * 0.12;
            let flat_ground = 1.0 - smooth(0.03, 0.12, slope);
            let lowland = 1.0 - smooth(0.55, 0.80, t);
            let mut hedge = 1.0;
            if flat_ground * lowland > 0.0 {
                let (row_h, col_w) = (26i64, 44i64);
                let r = ty as i64 / row_h;
                let shift = (hash(r, 0, 11) * 60.0) as i64;
                let c = (tx as i64 + shift) / col_w;
                let id = hash(c, r, 12);
                let crop = if id < 0.28 {
                    [0.30, 0.46, 0.19] // lush crop
                } else if id > 0.72 {
                    [0.66, 0.58, 0.33] // stubble / dry grass
                } else if id > 0.60 {
                    [0.40, 0.33, 0.24] // ploughed
                } else {
                    rgb
                };
                let w = flat_ground * lowland * 0.45;
                rgb = mix(rgb, crop, w);
                rgb = [rgb[0] * (1.0 + (id - 0.5) * 0.12 * w), rgb[1] * (1.0 + (id - 0.5) * 0.12 * w), rgb[2]];
                if (tx as i64 + shift) % col_w == 0 || ty as i64 % row_h == 0 {
                    hedge = 1.0 - 0.14 * flat_ground * lowland;
                }
            }
            let tone = (1.0 + (patch - 0.5) * 0.34 + grain * 0.12 + detail) * hedge;

            // Baked Lambert shading against the scene's own sun, exaggerated a little.
            let inv = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
            let lambert = (-dx * sun[0] - dy * sun[1] + sun[2]) * inv;
            let shade = (0.95 + 2.6 * (lambert - flat)).clamp(0.50, 1.25);
            for c in rgb {
                px.push(((c * tone * shade).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
    }
    (w, h, px)
}

/// The terrain texture of a scene with map layers: the painted land cover (see
/// [`crate::maplayers`]) shaded by the relief of `g` against the scene's sun. Same size as the
/// cover; cover texel `(tx, ty)` is the area `[tx, tx + 1) x [ty, ty + 1)` of the height field in
/// texel units, `ty` counted from the south. Only the shading depends on the heights, so a terrain
/// edit re-shades the cached cover and never re-paints it.
///
/// **Rows are written north first.** MuJoCo shows row 0 of a height field's texture along its
/// **north** edge: the worker's frames of a layered scene put a lake painted in row order "south
/// first" under the trees of the park south of it, mirrored north-south, while the trees (placed
/// as geoms) stood where the map says. [`bake`] writes south first and so is mirrored the same
/// way; it is left as it is so that packs without layers (Ridge Road) keep their exact texture.
pub(crate) fn bake_layered(g: &Grid, cover: &crate::maplayers::LandCover) -> Vec<u8> {
    let (w, h) = (cover.w as usize, cover.h as usize);
    if !cover.shaded {
        // The photograph carries its own light: its rows, north first, unchanged.
        let mut px = Vec::with_capacity(w * h * 3);
        for ty in (0..h).rev() {
            px.extend_from_slice(&cover.rgb[ty * w * 3..(ty + 1) * w * 3]);
        }
        return px;
    }
    let hs = Heights { g };
    let (cols, rows) = (g.cols as usize, g.rows as usize);
    // The gradient at every node once, then bilinear per texel.
    let mut grad = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            grad.push(hs.gradient(c as i64, r as i64));
        }
    }
    let at = |c: usize, r: usize| grad[r.min(rows - 1) * cols + c.min(cols - 1)];
    let len = (SUN[0] * SUN[0] + SUN[1] * SUN[1] + SUN[2] * SUN[2]).sqrt();
    let sun = [SUN[0] / len, SUN[1] / len, SUN[2] / len];
    let flat = sun[2];
    let mut px = vec![0u8; w * h * 3];
    for ty in 0..h {
        let gy = (ty as f64 + 0.5) / h as f64 * (rows - 1) as f64;
        let (r0, fy) = (gy.floor() as usize, gy - gy.floor());
        for tx in 0..w {
            let gx = (tx as f64 + 0.5) / w as f64 * (cols - 1) as f64;
            let (c0, fx) = (gx.floor() as usize, gx - gx.floor());
            let (a, b, c, d) = (at(c0, r0), at(c0 + 1, r0), at(c0, r0 + 1), at(c0 + 1, r0 + 1));
            let lerp = |a: f64, b: f64, c: f64, d: f64| {
                let lo = a + (b - a) * fx;
                lo + ((c + (d - c) * fx) - lo) * fy
            };
            let dx = lerp(a.0, b.0, c.0, d.0);
            let dy = lerp(a.1, b.1, c.1, d.1);
            let inv = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
            let lambert = (-dx * sun[0] - dy * sun[1] + sun[2]) * inv;
            // Gentler than the plain bake: the painted cover carries the picture.
            let shade = (0.97 + 2.0 * (lambert - flat)).clamp(0.55, 1.2);
            let i = (ty * w + tx) * 3;
            let o = ((h - 1 - ty) * w + tx) * 3;
            for (out, c) in px[o..o + 3].iter_mut().zip(&cover.rgb[i..i + 3]) {
                *out = ((f64::from(*c) * shade).clamp(0.0, 255.0) + 0.5) as u8;
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::terrain::SampleIx;

    fn grid(cols: u32, rows: u32) -> Grid {
        let heights_q = (0..rows * cols)
            .map(|i| ((i % cols) * 3 + (i / cols) * 2) as i16)
            .collect();
        Grid {
            origin: SampleIx { i: 0, j: 0 },
            cols,
            rows,
            cell_mm: 16_000,
            z_min_mm: 0,
            z_max_mm: 1_000_000,
            z_quantum_mm: 1000,
            heights_q,
        }
    }

    #[test]
    fn the_bake_is_deterministic_and_sized_from_the_grid() {
        let g = grid(17, 9);
        let (w, h, a) = bake(&g);
        assert_eq!((w, h), (96, 48));
        assert_eq!(a.len(), (w * h * 3) as usize);
        assert_eq!(a, bake(&g).2);
        assert_eq!(size_of(&grid(2000, 2)), (MAX_SIDE, MIN_SIDE));
    }

    #[test]
    fn different_heights_give_different_texels() {
        let a = bake(&grid(17, 17)).2;
        let mut g = grid(17, 17);
        g.heights_q[17 * 8 + 8] += 400;
        assert_ne!(a, bake(&g).2);
    }
}
