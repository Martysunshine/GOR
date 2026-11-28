//! The Ridge Road height field.
//!
//! A terrain height is a **pure function of the global sample `(i, j)`**, so
//! two chunks that share an edge sample compute the identical value and seams
//! agree by construction. The field is built from, in order:
//!
//! 1. a regional surface: a broad base (about 120-220 m), three octaves of
//!    rolling hills (wavelengths about 6 km, 3.6 km and 2.2 km, amplitudes
//!    38 m, 26 m and 15 m), a ridge hump at the Ridge Pumping Station and a
//!    river valley at River Bridge;
//! 2. a flattened built-up area around Millbrook (59-64 km);
//! 3. the Valley Yard orientation fixture: the surrounding hills are damped, a
//!    shallow trough follows the road, **Mast Hill** (an asymmetric hill:
//!    steep west face, gentle east back slope) rises to the north-east of the
//!    stop and **Low Ford** (a basin) lies to the south-west;
//! 4. the road: within 25 m of the centreline the height is a smoothed,
//!    slope-limited profile of the road (never steeper than 6.5 %), blending
//!    back to the surrounding terrain by 160 m.

use gor_core::geom::{PointMm, div_floor};
use gor_core::route::Route;
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, SampleIx};
use std::collections::BTreeSet;

use super::rng::{bump, fall_off, hypot, ramp, value_noise};

const SEED_BASE: u64 = 0x5249_4447_4520_0001;
const SEED_H1: u64 = 0x5249_4447_4520_0002;
const SEED_H2: u64 = 0x5249_4447_4520_0003;
const SEED_H3: u64 = 0x5249_4447_4520_0004;

/// Road surface is flat across this distance from the centreline, metres.
pub(crate) const BLEND_FLAT_M: f64 = 25.0;
/// Terrain is untouched by the road beyond this distance, metres.
pub(crate) const BLEND_END_M: f64 = 160.0;
const PROFILE_STEP_M: f64 = 8.0;
const PROFILE_HALF_WINDOW: usize = 15;
const PROFILE_MAX_SLOPE: f64 = 0.065;

const BRIDGE_UM: i64 = 24_600_000_000;
const MILLBROOK_UM: i64 = 61_500_000_000;
const YARD_UM: i64 = 41_500_000_000;
const RIDGE_UM: i64 = 46_800_000_000;

const RIDGE_AMP_M: f64 = 45.0;
const RIDGE_RADIUS_M: f64 = 1_800.0;

const HILL_OFFSET_M: (f64, f64) = (780.0, 800.0);
const HILL_WEST_M: f64 = 520.0;
const HILL_EAST_M: f64 = 1_250.0;
const HILL_NORTH_SOUTH_M: f64 = 800.0;
/// Summit height above the gate (the valley floor), metres.
pub(crate) const HILL_RELIEF_M: f64 = 190.0;
const HILL_SEARCH_M: f64 = 900.0;
/// A small cairn on the summit and a narrow pool at the ford. Both sit exactly on a sample node and
/// give the extremes enough curvature to be a single sample, not a tie between neighbours.
const HILL_KNOB_M: f64 = 3.0;
const HILL_KNOB_RADIUS_M: f64 = 45.0;
const FORD_POOL_M: f64 = 4.0;
const FORD_POOL_RADIUS_M: f64 = 40.0;

const FORD_OFFSET_M: (f64, f64) = (-650.0, -600.0);
const FORD_RX_M: f64 = 600.0;
const FORD_RY_M: f64 = 420.0;
const FORD_DEPTH_M: f64 = 48.0;
const FORD_SEARCH_M: f64 = 1_500.0;

const TROUGH_AMP_M: f64 = 25.0;
const TROUGH_SCALE_M: f64 = 500.0;
const YARD_DAMP: f64 = 0.88;
const YARD_FULL_M: f64 = 2_000.0;
const YARD_NONE_M: f64 = 3_600.0;

/// One route edge in metres, with the chainage of its start.
#[derive(Clone, Copy, Debug)]
struct Edge {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    chain_m: f64,
    len_m: f64,
}

impl Edge {
    /// Squared distance from `(x, y)` to the edge and the chainage of the nearest point.
    fn nearest(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (self.bx - self.ax, self.by - self.ay);
        let l2 = dx * dx + dy * dy;
        let t = (((x - self.ax) * dx + (y - self.ay) * dy) / l2).clamp(0.0, 1.0);
        let (px, py) = (self.ax + t * dx, self.ay + t * dy);
        let (ex, ey) = (x - px, y - py);
        (ex * ex + ey * ey, self.chain_m + t * self.len_m)
    }
}

fn route_edges(route: &Route) -> Vec<Edge> {
    let v = route.vertices();
    (0..v.len() - 1)
        .map(|e| Edge {
            ax: v[e].x_mm as f64 / 1e3,
            ay: v[e].y_mm as f64 / 1e3,
            bx: v[e + 1].x_mm as f64 / 1e3,
            by: v[e + 1].y_mm as f64 / 1e3,
            chain_m: route.vertex_chainage_um(e) as f64 / 1e6,
            len_m: (route.vertex_chainage_um(e + 1) - route.vertex_chainage_um(e)) as f64 / 1e6,
        })
        .collect()
}

/// A uniform grid over the route edges for nearest-edge queries within a fixed reach.
struct EdgeIndex {
    edges: Vec<Edge>,
    cell_m: f64,
    ox: f64,
    oy: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl EdgeIndex {
    fn new(edges: Vec<Edge>, reach_m: f64, cell_m: f64) -> Self {
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for e in &edges {
            min_x = min_x.min(e.ax.min(e.bx));
            max_x = max_x.max(e.ax.max(e.bx));
            min_y = min_y.min(e.ay.min(e.by));
            max_y = max_y.max(e.ay.max(e.by));
        }
        let (ox, oy) = (min_x - reach_m - cell_m, min_y - reach_m - cell_m);
        let nx = ((max_x + reach_m + cell_m - ox) / cell_m) as usize + 2;
        let ny = ((max_y + reach_m + cell_m - oy) / cell_m) as usize + 2;
        let mut cells = vec![Vec::new(); nx * ny];
        for (n, e) in edges.iter().enumerate() {
            let cx0 = ((e.ax.min(e.bx) - reach_m - ox) / cell_m) as usize;
            let cx1 = ((e.ax.max(e.bx) + reach_m - ox) / cell_m) as usize;
            let cy0 = ((e.ay.min(e.by) - reach_m - oy) / cell_m) as usize;
            let cy1 = ((e.ay.max(e.by) + reach_m - oy) / cell_m) as usize;
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    cells[cy * nx + cx].push(n as u32);
                }
            }
        }
        Self { edges, cell_m, ox, oy, nx, ny, cells }
    }

    /// Distance to the nearest edge and the chainage of that point, if any
    /// edge lies within reach of `(x, y)`.
    fn nearest(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (fx, fy) = ((x - self.ox) / self.cell_m, (y - self.oy) / self.cell_m);
        if fx < 0.0 || fy < 0.0 {
            return None;
        }
        let (cx, cy) = (fx as usize, fy as usize);
        if cx >= self.nx || cy >= self.ny {
            return None;
        }
        let mut best: Option<(f64, f64)> = None;
        for &n in &self.cells[cy * self.nx + cx] {
            let (d2, chain) = self.edges[n as usize].nearest(x, y);
            if best.is_none_or(|(b, _)| d2 < b) {
                best = Some((d2, chain));
            }
        }
        best.map(|(d2, chain)| (libm::sqrt(d2), chain))
    }
}

/// A small set of edges scanned linearly, for features that follow one stretch of road.
struct EdgeSet {
    edges: Vec<Edge>,
    min: (f64, f64),
    max: (f64, f64),
}

impl EdgeSet {
    fn from_chainage(all: &[Edge], lo_m: f64, hi_m: f64) -> Self {
        let edges: Vec<Edge> =
            all.iter().copied().filter(|e| e.chain_m + e.len_m >= lo_m && e.chain_m <= hi_m).collect();
        let (mut min, mut max) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
        for e in &edges {
            min = (min.0.min(e.ax.min(e.bx)), min.1.min(e.ay.min(e.by)));
            max = (max.0.max(e.ax.max(e.bx)), max.1.max(e.ay.max(e.by)));
        }
        Self { edges, min, max }
    }

    /// Nearest distance and chainage, `None` if `(x, y)` is farther than `reach_m` from the set's bounds.
    fn nearest(&self, x: f64, y: f64, reach_m: f64) -> Option<(f64, f64)> {
        if x < self.min.0 - reach_m || x > self.max.0 + reach_m || y < self.min.1 - reach_m || y > self.max.1 + reach_m
        {
            return None;
        }
        let mut best: Option<(f64, f64)> = None;
        for e in &self.edges {
            let (d2, chain) = e.nearest(x, y);
            if best.is_none_or(|(b, _)| d2 < b) {
                best = Some((d2, chain));
            }
        }
        best.map(|(d2, chain)| (libm::sqrt(d2), chain))
    }
}

/// A local frame at the bridge: `u` along the road, `v` across it.
struct BridgeFrame {
    ox: f64,
    oy: f64,
    tx: f64,
    ty: f64,
}

/// The three orientation landmarks as sample nodes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct YardLandmarks {
    pub(crate) gate: SampleIx,
    pub(crate) summit: SampleIx,
    pub(crate) ford: SampleIx,
}

/// The pure height function and everything it needs.
pub(crate) struct Field {
    spec: ChunkSpec,
    index: EdgeIndex,
    millbrook: EdgeSet,
    yard_road: EdgeSet,
    profile: Vec<f64>,
    bridge: BridgeFrame,
    ridge: (f64, f64),
    millbrook_level: f64,
    yard: (f64, f64),
    yard_level: f64,
    hill_centre: (f64, f64),
    hill_amp: f64,
    ford_centre: (f64, f64),
}

fn point_m(p: PointMm) -> (f64, f64) {
    (p.x_mm as f64 / 1e3, p.y_mm as f64 / 1e3)
}

/// The sample node nearest `p` (metres), so a feature centred there peaks exactly on a sample.
fn snap_to_node(spec: &ChunkSpec, p: (f64, f64)) -> (f64, f64) {
    let cell = spec.cell_mm as f64 / 1e3;
    (libm::round(p.0 / cell) * cell, libm::round(p.1 / cell) * cell)
}

impl Field {
    /// Build the field for a route and calibrate Mast Hill so its summit is
    /// [`HILL_RELIEF_M`] above the gate.
    pub(crate) fn new(route: &Route, spec: ChunkSpec) -> Self {
        let edges = route_edges(route);
        let index = EdgeIndex::new(edges.clone(), BLEND_END_M + 2.0, 256.0);
        let millbrook = EdgeSet::from_chainage(&edges, 58_000.0, 66_000.0);
        let yard_road = EdgeSet::from_chainage(&edges, 37_000.0, 47_000.0);

        let bridge_pt = point_m(route.point_at(BRIDGE_UM));
        let (dx, dy) = route.direction_at(BRIDGE_UM);
        let len = hypot(dx as f64, dy as f64);
        let bridge = BridgeFrame { ox: bridge_pt.0, oy: bridge_pt.1, tx: dx as f64 / len, ty: dy as f64 / len };
        let ridge = point_m(route.point_at(RIDGE_UM));
        let yard = point_m(route.point_at(YARD_UM));

        let mut field = Field {
            spec,
            index,
            millbrook,
            yard_road,
            profile: Vec::new(),
            bridge,
            ridge,
            millbrook_level: 0.0,
            yard,
            yard_level: 0.0,
            hill_centre: snap_to_node(&spec, (yard.0 + HILL_OFFSET_M.0, yard.1 + HILL_OFFSET_M.1)),
            hill_amp: 0.0,
            ford_centre: snap_to_node(&spec, (yard.0 + FORD_OFFSET_M.0, yard.1 + FORD_OFFSET_M.1)),
        };
        let mb = point_m(route.point_at(MILLBROOK_UM));
        field.millbrook_level = field.regional(mb.0, mb.1);
        field.yard_level = field.regional(yard.0, yard.1);
        field.profile = field.build_profile(route);
        field.calibrate_hill();
        field
    }

    fn build_profile(&self, route: &Route) -> Vec<f64> {
        let n = (route.length_um() as f64 / 1e6 / PROFILE_STEP_M) as usize + 2;
        let raw: Vec<f64> = (0..n)
            .map(|k| {
                let p = route.point_at((k as f64 * PROFILE_STEP_M * 1e6) as i64);
                let (x, y) = point_m(p);
                self.smooth_field(x, y)
            })
            .collect();
        let mut h: Vec<f64> = (0..n)
            .map(|k| {
                let lo = k.saturating_sub(PROFILE_HALF_WINDOW);
                let hi = (k + PROFILE_HALF_WINDOW).min(n - 1);
                raw[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
            })
            .collect();
        let step = PROFILE_MAX_SLOPE * PROFILE_STEP_M;
        for k in 1..n {
            h[k] = h[k].clamp(h[k - 1] - step, h[k - 1] + step);
        }
        for k in (0..n - 1).rev() {
            h[k] = h[k].clamp(h[k + 1] - step, h[k + 1] + step);
        }
        h
    }

    fn profile_at(&self, chain_m: f64) -> f64 {
        let f = (chain_m / PROFILE_STEP_M).max(0.0);
        let k = (libm::floor(f) as usize).min(self.profile.len() - 2);
        let t = (f - k as f64).clamp(0.0, 1.0);
        self.profile[k] + (self.profile[k + 1] - self.profile[k]) * t
    }

    /// Rolling terrain, ridge hump and river valley (without the river channel).
    fn regional(&self, x: f64, y: f64) -> f64 {
        let base = 170.0 + 50.0 * value_noise(SEED_BASE, x / 22_000.0, y / 22_000.0);
        let hills = 38.0 * value_noise(SEED_H1, x / 3_000.0, y / 3_000.0)
            + 26.0 * value_noise(SEED_H2, x / 1_800.0, y / 1_800.0)
            + 15.0 * value_noise(SEED_H3, x / 1_100.0, y / 1_100.0);
        let rd = hypot(x - self.ridge.0, y - self.ridge.1) / RIDGE_RADIUS_M;
        let ridge = RIDGE_AMP_M * bump(rd * rd);
        let (n, fv) = self.river_coordinates(x, y);
        let valley = -16.0 * libm::exp(-(n / 420.0) * (n / 420.0)) * fv;
        base + hills + ridge + valley
    }

    /// Signed distance across the (meandering) river, and its fade along its length.
    fn river_coordinates(&self, x: f64, y: f64) -> (f64, f64) {
        let b = &self.bridge;
        let (px, py) = (x - b.ox, y - b.oy);
        let u = px * b.tx + py * b.ty;
        let v = -px * b.ty + py * b.tx;
        let meander = 300.0 * libm::sin(2.0 * std::f64::consts::PI * v / 6_000.0);
        (u - meander, fall_off(libm::fabs(v), 3_000.0, 6_500.0))
    }

    fn channel(&self, x: f64, y: f64) -> f64 {
        let (n, fv) = self.river_coordinates(x, y);
        -3.5 * libm::exp(-(n / 26.0) * (n / 26.0)) * fv
    }

    fn hill_height(&self, x: f64, y: f64, amp: f64) -> f64 {
        let (u, v) = (x - self.hill_centre.0, y - self.hill_centre.1);
        let rx = if u < 0.0 { HILL_WEST_M } else { HILL_EAST_M };
        let body = amp * bump((u / rx) * (u / rx) + (v / HILL_NORTH_SOUTH_M) * (v / HILL_NORTH_SOUTH_M));
        body + HILL_KNOB_M * libm::exp(-(u * u + v * v) / (HILL_KNOB_RADIUS_M * HILL_KNOB_RADIUS_M))
    }

    fn ford_depth(&self, x: f64, y: f64) -> f64 {
        let (u, v) = (x - self.ford_centre.0, y - self.ford_centre.1);
        let basin = FORD_DEPTH_M * bump((u / FORD_RX_M) * (u / FORD_RX_M) + (v / FORD_RY_M) * (v / FORD_RY_M));
        basin + FORD_POOL_M * libm::exp(-(u * u + v * v) / (FORD_POOL_RADIUS_M * FORD_POOL_RADIUS_M))
    }

    /// Everything except the road and the river channel.
    fn smooth_field_with(&self, x: f64, y: f64, hill_amp: f64) -> f64 {
        let mut h = self.regional(x, y);
        if let Some((d, s)) = self.millbrook.nearest(x, y, 1_700.0) {
            let w = fall_off(d, 600.0, 1_600.0) * ramp(s, 58_000.0, 59_500.0) * (1.0 - ramp(s, 63_500.0, 65_000.0));
            h -= 0.85 * w * (h - self.millbrook_level);
        }
        let wy = fall_off(hypot(x - self.yard.0, y - self.yard.1), YARD_FULL_M, YARD_NONE_M);
        if wy > 0.0 {
            h -= YARD_DAMP * wy * (h - self.yard_level);
            if let Some((d, _)) = self.yard_road.nearest(x, y, 4_000.0) {
                h += wy * TROUGH_AMP_M * (1.0 - libm::exp(-(d / TROUGH_SCALE_M) * (d / TROUGH_SCALE_M)));
            }
        }
        h + self.hill_height(x, y, hill_amp) - self.ford_depth(x, y)
    }

    fn smooth_field(&self, x: f64, y: f64) -> f64 {
        self.smooth_field_with(x, y, self.hill_amp)
    }

    /// Height in metres at global sample `(i, j)`.
    fn height_m(&self, i: i64, j: i64) -> f64 {
        let cell = self.spec.cell_mm as f64 / 1e3;
        let (x, y) = (i as f64 * cell, j as f64 * cell);
        let h = self.smooth_field(x, y) + self.channel(x, y);
        match self.index.nearest(x, y) {
            Some((d, chain)) if d < BLEND_END_M => {
                let w = fall_off(d, BLEND_FLAT_M, BLEND_END_M);
                h + w * (self.profile_at(chain) - h)
            }
            _ => h,
        }
    }

    /// Stored height of sample `(i, j)` in quanta.
    pub(crate) fn height_q(&self, i: i64, j: i64) -> i16 {
        let mm = libm::floor(self.height_m(i, j) * 1_000.0 + 0.5) as i64;
        self.spec.mm_to_q_round(mm).expect("generated heights stay within the pack's z range")
    }

    /// Visit every sample within `radius_m` of `(cx, cy)` in row-major order
    /// (south row first, west to east).
    fn scan(&self, cx: f64, cy: f64, radius_m: f64, mut visit: impl FnMut(SampleIx, i16)) {
        let cell = self.spec.cell_mm as f64 / 1e3;
        let (i0, i1) = (libm::floor((cx - radius_m) / cell) as i64, libm::ceil((cx + radius_m) / cell) as i64);
        let (j0, j1) = (libm::floor((cy - radius_m) / cell) as i64, libm::ceil((cy + radius_m) / cell) as i64);
        for j in j0..=j1 {
            for i in i0..=i1 {
                if hypot(i as f64 * cell - cx, j as f64 * cell - cy) <= radius_m {
                    visit(SampleIx::new(i, j), self.height_q(i, j));
                }
            }
        }
    }

    fn gate_sample(&self) -> SampleIx {
        self.spec.sample_nearest(PointMm::new(to_mm(self.yard.0), to_mm(self.yard.1)))
    }

    fn summit_sample(&self) -> (SampleIx, i16) {
        let mut best: Option<(SampleIx, i16)> = None;
        self.scan(self.hill_centre.0, self.hill_centre.1, HILL_SEARCH_M, |s, q| {
            if best.is_none_or(|(_, b)| q > b) {
                best = Some((s, q));
            }
        });
        best.expect("the search disc contains samples")
    }

    /// Choose the hill amplitude so that `summit - gate` is [`HILL_RELIEF_M`].
    fn calibrate_hill(&mut self) {
        // The hill must not reach the road's blend zone, or it would lift the road profile.
        let nearest_foot = self.hill_centre.0 - HILL_WEST_M - self.yard.0;
        assert!(nearest_foot > BLEND_END_M + 50.0, "Mast Hill overlaps the road");
        self.hill_amp = 150.0;
        for _ in 0..3 {
            let gate = self.gate_sample();
            let gate_m = f64::from(self.height_q(gate.i, gate.j)) * self.spec.z_quantum_mm as f64 / 1e3;
            let (_, q) = self.summit_sample();
            let summit_m = f64::from(q) * self.spec.z_quantum_mm as f64 / 1e3;
            self.hill_amp += HILL_RELIEF_M - (summit_m - gate_m);
        }
        self.hill_amp = libm::round(self.hill_amp * 10.0) / 10.0;
    }

    /// The three landmark sample nodes. The summit and the ford are each the
    /// single highest / lowest sample of their neighbourhood (this panics if
    /// two samples tie, so a tie can never be committed).
    pub(crate) fn landmarks(&self) -> YardLandmarks {
        let gate = self.gate_sample();
        let (summit, summit_q) = self.summit_sample();
        let mut summit_ties = 0;
        self.scan(self.hill_centre.0, self.hill_centre.1, HILL_SEARCH_M, |_, q| {
            summit_ties += usize::from(q == summit_q)
        });
        let gate_pos = self.spec.sample_pos(gate);
        let mut ford: Option<(SampleIx, i16)> = None;
        self.scan(gate_pos.x_mm as f64 / 1e3, gate_pos.y_mm as f64 / 1e3, FORD_SEARCH_M, |s, q| {
            if ford.is_none_or(|(_, b)| q < b) {
                ford = Some((s, q));
            }
        });
        let (ford, ford_q) = ford.expect("the search disc contains samples");
        let mut ford_ties = 0;
        self.scan(gate_pos.x_mm as f64 / 1e3, gate_pos.y_mm as f64 / 1e3, FORD_SEARCH_M, |_, q| {
            ford_ties += usize::from(q == ford_q)
        });
        assert_eq!((summit_ties, ford_ties), (1, 1), "the landmark extremes must be single samples");
        YardLandmarks { gate, summit, ford }
    }

    /// One chunk of samples, south row first.
    pub(crate) fn chunk(&self, ix: ChunkIx) -> Chunk {
        let o = self.spec.chunk_origin_sample(ix);
        let n = i64::from(self.spec.cells_per_side);
        let mut heights_q = Vec::with_capacity(self.spec.samples_per_chunk());
        for lj in 0..=n {
            for li in 0..=n {
                heights_q.push(self.height_q(o.i + li, o.j + lj));
            }
        }
        Chunk { heights_q }
    }
}

fn to_mm(m: f64) -> i64 {
    libm::round(m * 1_000.0) as i64
}

/// Smallest distance from a segment to a closed rectangle, mm. The distance
/// from a point of the segment to the rectangle is convex along the segment,
/// so a ternary search finds the minimum.
fn segment_rect_distance(a: (f64, f64), b: (f64, f64), rect: (f64, f64, f64, f64)) -> f64 {
    let point = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    let dist = |t: f64| {
        let (px, py) = point(t);
        let dx = (rect.0 - px).max(0.0).max(px - rect.2);
        let dy = (rect.1 - py).max(0.0).max(py - rect.3);
        hypot(dx, dy)
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let m1 = lo + (hi - lo) / 3.0;
        let m2 = hi - (hi - lo) / 3.0;
        if dist(m1) < dist(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    dist(0.5 * (lo + hi)).min(dist(0.0)).min(dist(1.0))
}

/// Every chunk whose area comes within `radius_mm` of the route polyline.
pub(crate) fn chunks_near_route(route: &Route, spec: &ChunkSpec, radius_mm: i64) -> BTreeSet<ChunkIx> {
    let size = spec.chunk_size_mm();
    let mut out = BTreeSet::new();
    for w in route.vertices().windows(2) {
        let (a, b) = ((w[0].x_mm as f64, w[0].y_mm as f64), (w[1].x_mm as f64, w[1].y_mm as f64));
        let (x0, x1) = (w[0].x_mm.min(w[1].x_mm) - radius_mm, w[0].x_mm.max(w[1].x_mm) + radius_mm);
        let (y0, y1) = (w[0].y_mm.min(w[1].y_mm) - radius_mm, w[0].y_mm.max(w[1].y_mm) + radius_mm);
        for cy in div_floor(y0, size)..=div_floor(y1, size) {
            for cx in div_floor(x0, size)..=div_floor(x1, size) {
                let ix = ChunkIx::new(cx as i32, cy as i32);
                if out.contains(&ix) {
                    continue;
                }
                let r = spec.chunk_rect(ix);
                let rect = (r.min.x_mm as f64, r.min.y_mm as f64, r.max.x_mm as f64, r.max.y_mm as f64);
                if segment_rect_distance(a, b, rect) <= radius_mm as f64 {
                    out.insert(ix);
                }
            }
        }
    }
    out
}
