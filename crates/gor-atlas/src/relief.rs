//! The relief overview grid: sampling and shaded-relief rendering.

use crate::projection::{EARTH_RADIUS_KM, LonLat};

/// Mask bit: the source tile for this cell exists and its elevation is finite.
pub const MASK_SOURCE_PRESENT: u8 = 1;
/// Mask bit: the cell centre is inside Natural Earth land.
pub const MASK_LAND: u8 = 2;

/// Colour of no-data and sea cells in [`Relief::shaded_rgba`]: a muted
/// blue-grey. A cell is drawn as sea when it has no elevation or when it is
/// outside land ([`MASK_LAND`] clear), whatever its elevation: the source
/// stores sea inside existing tiles as 0 m (or small coastal values).
pub const SEA_RGBA: [u8; 4] = [170, 182, 194, 255];

/// What the grid says about one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReliefSample {
    /// Metres; `None` for no-data or outside the grid.
    pub elevation_m: Option<i16>,
    /// [`MASK_SOURCE_PRESENT`] is set.
    pub source_present: bool,
    /// [`MASK_LAND`] is set.
    pub land: bool,
}

impl ReliefSample {
    /// Outside the grid.
    pub const OUTSIDE: ReliefSample = ReliefSample { elevation_m: None, source_present: false, land: false };
}

/// Light and height settings for [`Relief::shaded_rgba`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadeStyle {
    /// Clockwise from north, degrees (315 = north-west).
    pub sun_azimuth_deg: f64,
    /// Above the horizon, degrees.
    pub sun_altitude_deg: f64,
    /// Multiplies elevation differences before shading.
    pub vertical_exaggeration: f64,
}

impl Default for ShadeStyle {
    fn default() -> Self {
        ShadeStyle { sun_azimuth_deg: 315.0, sun_altitude_deg: 45.0, vertical_exaggeration: 8.0 }
    }
}

/// Where the grid sits: cell `(c, r)` has its centre at
/// `lon = west + (c + 0.5) · cell`, `lat = north − (r + 0.5) · cell`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReliefGeoref {
    pub west_deg: f64,
    pub north_deg: f64,
    pub cell_deg: f64,
}

/// `cols × rows` elevation samples (metres, int16), row 0 = north, column 0 =
/// west, with a per-cell mask.
#[derive(Clone, Debug, PartialEq)]
pub struct Relief {
    pub cols: u32,
    pub rows: u32,
    pub georef: ReliefGeoref,
    nodata: i16,
    samples: Vec<i16>,
    mask: Vec<u8>,
    label: String,
}

impl Relief {
    /// Build a grid from its parts. `None` when the sample or mask count is
    /// not `cols × rows`, or the cell size is not positive.
    pub fn from_parts(
        cols: u32,
        rows: u32,
        georef: ReliefGeoref,
        nodata: i16,
        samples: Vec<i16>,
        mask: Vec<u8>,
        label: impl Into<String>,
    ) -> Option<Relief> {
        let n = (cols as usize).checked_mul(rows as usize)?;
        if samples.len() != n || mask.len() != n || georef.cell_deg.is_nan() || georef.cell_deg <= 0.0 {
            return None;
        }
        Some(Relief { cols, rows, georef, nodata, samples, mask, label: label.into() })
    }

    /// The acquisition/version label to show with the relief.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The no-data value.
    pub fn nodata(&self) -> i16 {
        self.nodata
    }

    /// All samples, row-major, row 0 = north.
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    /// All mask bytes, same layout as [`Relief::samples`].
    pub fn mask(&self) -> &[u8] {
        &self.mask
    }

    /// (south-west, north-east) corners of the grid.
    pub fn bounds(&self) -> (LonLat, LonLat) {
        let g = &self.georef;
        (
            LonLat::new(g.west_deg, g.north_deg - self.rows as f64 * g.cell_deg),
            LonLat::new(g.west_deg + self.cols as f64 * g.cell_deg, g.north_deg),
        )
    }

    /// The cell containing `p` (whose centre is nearest), as `(col, row)`.
    pub fn cell_of(&self, p: LonLat) -> Option<(u32, u32)> {
        let g = &self.georef;
        // A point written exactly on a cell edge (13 + 44/60 degrees) divides to a hair below the
        // integer; snap values within 1e-9 of a cell to it so the edge belongs to the cell
        // east / south of it, as the half-open cells promise.
        let snap_floor = |v: f64| {
            let r = v.round();
            if (v - r).abs() < 1e-9 { r } else { v.floor() }
        };
        let fc = snap_floor((p.lon - g.west_deg) / g.cell_deg);
        let fr = snap_floor((g.north_deg - p.lat) / g.cell_deg);
        if !(fc >= 0.0 && fr >= 0.0 && fc < self.cols as f64 && fr < self.rows as f64) {
            return None;
        }
        Some((fc as u32, fr as u32))
    }

    /// Centre of cell `(col, row)`.
    pub fn cell_center(&self, col: u32, row: u32) -> LonLat {
        let g = &self.georef;
        LonLat::new(g.west_deg + (col as f64 + 0.5) * g.cell_deg, g.north_deg - (row as f64 + 0.5) * g.cell_deg)
    }

    fn index(&self, col: u32, row: u32) -> usize {
        row as usize * self.cols as usize + col as usize
    }

    /// Elevation of a cell in metres; `None` for no-data or out of range.
    pub fn elevation(&self, col: u32, row: u32) -> Option<i16> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let v = self.samples[self.index(col, row)];
        (v != self.nodata).then_some(v)
    }

    /// The cell at `p` (nearest cell centre). Outside the grid:
    /// [`ReliefSample::OUTSIDE`].
    pub fn sample(&self, p: LonLat) -> ReliefSample {
        let Some((c, r)) = self.cell_of(p) else {
            return ReliefSample::OUTSIDE;
        };
        let m = self.mask[self.index(c, r)];
        ReliefSample {
            elevation_m: self.elevation(c, r),
            source_present: m & MASK_SOURCE_PRESENT != 0,
            land: m & MASK_LAND != 0,
        }
    }

    /// RGBA8 shaded relief, `cols × rows` pixels, row 0 = north.
    ///
    /// Each land pixel is a hypsometric tint ([`hypsometric_tint`]) multiplied
    /// by `0.35 + 0.65 · shade / shade_flat`, where `shade` is the Lambert term
    /// of the surface normal (central differences on the true cell spacing,
    /// one-sided at edges and next to no-data, heights scaled by
    /// `vertical_exaggeration`) against the sun direction, and `shade_flat` is
    /// the same term for level ground. Level ground keeps its tint exactly.
    /// Sea and no-data pixels are [`SEA_RGBA`]. Deterministic.
    pub fn shaded_rgba(&self, style: &ShadeStyle) -> Vec<u8> {
        let (cols, rows) = (self.cols as usize, self.rows as usize);
        let mut out = Vec::with_capacity(cols * rows * 4);
        let (az, alt) = (style.sun_azimuth_deg.to_radians(), style.sun_altitude_deg.to_radians());
        // x east, y north, z up.
        let sun = [az.sin() * alt.cos(), az.cos() * alt.cos(), alt.sin()];
        let flat = sun[2].max(1e-6);
        let cell_m = self.georef.cell_deg.to_radians() * EARTH_RADIUS_KM * 1000.0;
        let ve = style.vertical_exaggeration;
        let at = |c: usize, r: usize| -> Option<f64> {
            let v = self.samples[r * cols + c];
            (v != self.nodata).then_some(f64::from(v))
        };
        for r in 0..rows {
            let lat = self.georef.north_deg - (r as f64 + 0.5) * self.georef.cell_deg;
            let dx_m = cell_m * lat.to_radians().cos().max(0.01);
            for c in 0..cols {
                let i = r * cols + c;
                let v = self.samples[i];
                if v == self.nodata || self.mask[i] & MASK_LAND == 0 {
                    out.extend_from_slice(&SEA_RGBA);
                    continue;
                }
                let z = f64::from(v);
                let west = if c > 0 { at(c - 1, r) } else { None };
                let east = if c + 1 < cols { at(c + 1, r) } else { None };
                let north = if r > 0 { at(c, r - 1) } else { None };
                let south = if r + 1 < rows { at(c, r + 1) } else { None };
                let dzdx = gradient(west, z, east, dx_m) * ve;
                let dzdy = gradient(south, z, north, cell_m) * ve;
                let len = (dzdx * dzdx + dzdy * dzdy + 1.0).sqrt();
                let shade = ((-dzdx * sun[0] - dzdy * sun[1] + sun[2]) / len).max(0.0);
                let k = 0.35 + 0.65 * shade / flat;
                let tint = hypsometric_tint(z);
                for ch in tint {
                    out.push((ch * k).round().clamp(0.0, 255.0) as u8);
                }
                out.push(255);
            }
        }
        out
    }
}

/// d z / d s from the neighbours `lo` (at −step) and `hi` (at +step) of a
/// centre value `z`; one-sided when a neighbour is missing, 0 when both are.
fn gradient(lo: Option<f64>, z: f64, hi: Option<f64>, step: f64) -> f64 {
    match (lo, hi) {
        (Some(a), Some(b)) => (b - a) / (2.0 * step),
        (Some(a), None) => (z - a) / step,
        (None, Some(b)) => (b - z) / step,
        (None, None) => 0.0,
    }
}

/// Elevation (metres) to colour stops of the hypsometric tint.
const TINT_STOPS: [(f64, [f64; 3]); 10] = [
    (-100.0, [104.0, 146.0, 106.0]),
    (0.0, [120.0, 160.0, 108.0]),
    (100.0, [146.0, 176.0, 116.0]),
    (250.0, [182.0, 192.0, 130.0]),
    (500.0, [214.0, 202.0, 148.0]),
    (1000.0, [202.0, 170.0, 122.0]),
    (1500.0, [180.0, 142.0, 106.0]),
    (2000.0, [162.0, 132.0, 116.0]),
    (3000.0, [212.0, 208.0, 206.0]),
    (4500.0, [246.0, 246.0, 246.0]),
];

/// Hypsometric tint for an elevation in metres, RGB in 0–255 (piecewise
/// linear between fixed stops, clamped at both ends).
pub fn hypsometric_tint(elevation_m: f64) -> [f64; 3] {
    let first = TINT_STOPS[0];
    if elevation_m.is_nan() || elevation_m <= first.0 {
        return first.1;
    }
    for w in TINT_STOPS.windows(2) {
        let ((e0, c0), (e1, c1)) = (w[0], w[1]);
        if elevation_m <= e1 {
            let t = (elevation_m - e0) / (e1 - e0);
            return [c0[0] + (c1[0] - c0[0]) * t, c0[1] + (c1[1] - c0[1]) * t, c0[2] + (c1[2] - c0[2]) * t];
        }
    }
    TINT_STOPS[TINT_STOPS.len() - 1].1
}
