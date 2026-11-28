//! The Ridge Road centreline: straights and circular arcs, discretised to a
//! polyline of whole-millimetre vertices with a vertex at every kilometre.
//!
//! ## How the polyline is built
//!
//! The design is a list of [`Element`]s dead-reckoned from the origin
//! `(0, 0)` heading east, followed by a final straight whose nominal length is
//! whatever brings the analytic total to exactly 80,000 m. The generator
//! walks the elements and places vertices at analytic positions `s` (metres
//! from the start): at every element boundary, at every whole kilometre, and
//! on arcs often enough that no chord exceeds [`CHORD_TARGET_M`] (the contract
//! is 25 m).
//!
//! **Chainage is kept equal to analytic length.** An inscribed chord is
//! always shorter than its arc, so vertices placed on the true circle would
//! make every curve a little short (about 20 mm over the 1.9 km Mast Hill
//! Turn). Instead each arc vertex sits on a concentric circle whose radius is
//! `R' = u / (2 sin(u / 2R))`, chosen so the chord between neighbours equals
//! the analytic step `u` exactly; the vertex is at most `u^2 / 24R` (14 mm at
//! the tightest curve) outside the true circle. Every vertex is then chosen
//! among the whole-millimetre points within [`SEARCH_MM`] of its ideal position
//! so that the polyline chainage (measured exactly as
//! `gor_core::route::Route` measures it) matches the analytic cumulative
//! length to well under a millimetre, whatever rounding did to earlier
//! vertices. The result: a vertex at every whole kilometre, each arc's
//! chainage equal to `R * sweep`, and a total of 80,000 m, all within 1 mm.

use gor_core::geom::{PointMm, distance_um};
use std::f64::consts::PI;

use super::rng::hypot;

/// Target chord length on arcs, metres. The contract is "no chord > 25 m".
pub(crate) const CHORD_TARGET_M: f64 = 20.0;
/// Half-width, in whole millimetres, of the lattice window searched for each
/// kilometre vertex.
const SEARCH_MM: i64 = 8;
/// Route length in kilometres.
pub(crate) const ROUTE_KM: usize = 80;

/// One piece of the analytic design.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Element {
    /// A straight of the given length.
    Straight { len_m: f64 },
    /// A circular arc. Positive sweep turns left (counter-clockwise).
    Arc { radius_m: f64, sweep_deg: f64 },
}

use Element::{Arc, Straight};

/// Everything before the final, tuned straight. Lengths are chosen so that the
/// eight named stops sit where the brief says (the Mast Hill Turn inside the
/// 36 km arc, River Bridge, Valley Yard and Millbrook on straights) and so that
/// the Valley Yard gate lies 48 m west of a terrain-chunk boundary.
pub(crate) const DESIGN: [Element; 16] = [
    Straight { len_m: 6_365.0 },
    Arc { radius_m: 3_000.0, sweep_deg: 25.0 },
    Straight { len_m: 4_740.0 },
    Arc { radius_m: 3_000.0, sweep_deg: -25.0 },
    Straight { len_m: 4_000.0 },
    Arc { radius_m: 2_500.0, sweep_deg: 70.0 },
    Straight { len_m: 6_000.0 },
    Arc { radius_m: 2_500.0, sweep_deg: -70.0 },
    Straight { len_m: 4_500.0 },
    Arc { radius_m: 1_200.0, sweep_deg: 90.0 },
    Straight { len_m: 11_500.0 },
    Arc { radius_m: 2_500.0, sweep_deg: -90.0 },
    Straight { len_m: 13_000.0 },
    Arc { radius_m: 3_000.0, sweep_deg: -40.0 },
    Straight { len_m: 8_000.0 },
    Arc { radius_m: 3_000.0, sweep_deg: 40.0 },
];

/// Pose in metres and radians.
#[derive(Clone, Copy, Debug)]
struct Pose {
    x: f64,
    y: f64,
    h: f64,
}

impl Element {
    fn length_m(self) -> f64 {
        match self {
            Straight { len_m } => len_m,
            Arc { radius_m, sweep_deg } => radius_m * libm::fabs(sweep_deg * PI / 180.0),
        }
    }

    /// Point `t` metres along the element that starts at `s`.
    fn point(self, s: Pose, t: f64) -> (f64, f64) {
        match self {
            Straight { .. } => (s.x + t * libm::cos(s.h), s.y + t * libm::sin(s.h)),
            Arc { radius_m, sweep_deg } => {
                let sgn = if sweep_deg > 0.0 { 1.0 } else { -1.0 };
                let a0 = s.h - sgn * PI / 2.0;
                let (cx, cy) = (s.x - radius_m * libm::cos(a0), s.y - radius_m * libm::sin(a0));
                let a = a0 + sgn * t / radius_m;
                (cx + radius_m * libm::cos(a), cy + radius_m * libm::sin(a))
            }
        }
    }

    fn end_pose(self, s: Pose) -> Pose {
        let (x, y) = self.point(s, self.length_m());
        let h = match self {
            Straight { .. } => s.h,
            Arc { sweep_deg, .. } => s.h + sweep_deg * PI / 180.0,
        };
        Pose { x, y, h }
    }

    /// Where a vertex at `t` metres goes. On a straight, the true point. On an
    /// arc, the point on the concentric circle of radius `u / (2 sin(u / 2R))`
    /// (`u` = arc length since the previous vertex), so that the chord from
    /// the previous vertex has the analytic length `u`.
    fn ideal_point(self, s: Pose, t: f64, step_m: f64) -> (f64, f64) {
        match self {
            Straight { .. } => self.point(s, t),
            Arc { radius_m, sweep_deg } => {
                let sgn = if sweep_deg > 0.0 { 1.0 } else { -1.0 };
                let a0 = s.h - sgn * PI / 2.0;
                let (cx, cy) = (s.x - radius_m * libm::cos(a0), s.y - radius_m * libm::sin(a0));
                let a = a0 + sgn * t / radius_m;
                let r = if step_m > 0.0 { step_m / (2.0 * libm::sin(step_m / (2.0 * radius_m))) } else { radius_m };
                (cx + r * libm::cos(a), cy + r * libm::sin(a))
            }
        }
    }
}

fn to_mm(m: f64) -> i64 {
    libm::round(m * 1_000.0) as i64
}

fn round_point((x, y): (f64, f64)) -> PointMm {
    PointMm::new(to_mm(x), to_mm(y))
}

/// The polyline and where its kilometre vertices are.
pub(crate) struct Built {
    pub(crate) vertices: Vec<PointMm>,
    /// Index of the vertex at kilometre `k`, for `k` in `0..=80`.
    pub(crate) km_vertices: Vec<usize>,
}

/// Among the whole-millimetre points near `ideal_m`, the one whose distance
/// from `prev` best matches `want_um`. A point's deviation from the ideal
/// costs 5 um of distance error per millimetre, so the vertex stays within a
/// few millimetres of its ideal position.
fn best_lattice_point(prev: PointMm, ideal_m: (f64, f64), want_um: i64) -> PointMm {
    let (ix, iy) = (ideal_m.0 * 1_000.0, ideal_m.1 * 1_000.0);
    let centre = round_point(ideal_m);
    let mut best: Option<(f64, PointMm)> = None;
    for dx in -SEARCH_MM..=SEARCH_MM {
        for dy in -SEARCH_MM..=SEARCH_MM {
            let q = PointMm::new(centre.x_mm + dx, centre.y_mm + dy);
            if q == prev {
                continue;
            }
            let err = (distance_um(prev, q) - want_um).abs() as f64;
            let dev = hypot(q.x_mm as f64 - ix, q.y_mm as f64 - iy);
            let score = err + 5.0 * dev;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, q));
            }
        }
    }
    best.expect("the search window is never empty").1
}

/// Vertices placed so far.
struct Walker {
    vertices: Vec<PointMm>,
    km_vertices: Vec<usize>,
    chain_um: i64,
}

impl Walker {
    /// Add the vertex nearest `ideal_m` whose chainage matches `target_um`.
    /// A vertex within a millimetre of the previous one is not added; if it is
    /// a kilometre vertex, the previous vertex serves.
    fn place(&mut self, ideal_m: (f64, f64), target_um: i64, is_km: bool) {
        let prev = *self.vertices.last().expect("the polyline has a start");
        let want_um = target_um - self.chain_um;
        if want_um >= 1_000 {
            let q = best_lattice_point(prev, ideal_m, want_um);
            self.chain_um += distance_um(prev, q);
            self.vertices.push(q);
        }
        if is_km {
            self.km_vertices.push(self.vertices.len() - 1);
        }
    }
}

/// Where vertices go within an element: `(t, is_km)` with `t` metres from the element start.
fn events(s_start: f64, len_m: f64) -> Vec<(f64, bool)> {
    let end_s = s_start + len_m;
    let mut out = Vec::new();
    let mut k = libm::floor(s_start / 1_000.0) as i64 + 1;
    while k as f64 * 1_000.0 < end_s - 0.001 {
        let t = k as f64 * 1_000.0 - s_start;
        if t > 0.001 {
            out.push((t, true));
        }
        k += 1;
    }
    let nearest_km = libm::round(end_s / 1_000.0) * 1_000.0;
    out.push((len_m, libm::fabs(end_s - nearest_km) < 0.001));
    out
}

/// Walk the design and place every vertex.
pub(crate) fn build() -> Built {
    let mut walker = Walker { vertices: vec![PointMm::new(0, 0)], km_vertices: vec![0], chain_um: 0 };
    let mut pose = Pose { x: 0.0, y: 0.0, h: 0.0 };
    let mut s_start = 0.0f64;
    let elements = DESIGN.iter().copied().chain(std::iter::once(Straight { len_m: final_straight_nominal_m() }));
    for elem in elements {
        let len_m = elem.length_m();
        let mut prev_t = 0.0f64;
        for (t_event, is_km) in events(s_start, len_m) {
            let gap = t_event - prev_t;
            let pieces =
                if matches!(elem, Arc { .. }) { libm::ceil(gap / CHORD_TARGET_M).max(1.0) as usize } else { 1 };
            let mut piece_start = prev_t;
            for piece in 1..=pieces {
                let t = if piece == pieces { t_event } else { prev_t + gap * piece as f64 / pieces as f64 };
                let target_um = libm::round((s_start + t) * 1e6) as i64;
                walker.place(elem.ideal_point(pose, t, t - piece_start), target_um, is_km && piece == pieces);
                piece_start = t;
            }
            prev_t = t_event;
        }
        pose = elem.end_pose(pose);
        s_start += len_m;
    }
    Built { vertices: walker.vertices, km_vertices: walker.km_vertices }
}

/// Analytic description of one arc, for tests and tooling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArcSpec {
    /// Position of the arc in the design (0-based, arcs only).
    pub index: usize,
    /// Circle centre, rounded to a millimetre.
    pub centre: PointMm,
    pub radius_mm: i64,
    /// Signed sweep in millidegrees (positive turns left).
    pub sweep_mdeg: i64,
    /// Analytic start and end of the arc, rounded to a millimetre.
    pub start: PointMm,
    pub end: PointMm,
    /// Analytic arc length `R * sweep`, rounded to a micrometre.
    pub analytic_length_um: i64,
}

/// The analytic arcs of the design (no discretisation involved).
pub fn analytic_arcs() -> Vec<ArcSpec> {
    let mut out = Vec::new();
    let mut pose = Pose { x: 0.0, y: 0.0, h: 0.0 };
    for elem in DESIGN {
        let end = elem.end_pose(pose);
        if let Arc { radius_m, sweep_deg } = elem {
            let sgn = if sweep_deg > 0.0 { 1.0 } else { -1.0 };
            let a0 = pose.h - sgn * PI / 2.0;
            let centre = (pose.x - radius_m * libm::cos(a0), pose.y - radius_m * libm::sin(a0));
            out.push(ArcSpec {
                index: out.len(),
                centre: round_point(centre),
                radius_mm: to_mm(radius_m),
                sweep_mdeg: libm::round(sweep_deg * 1_000.0) as i64,
                start: round_point((pose.x, pose.y)),
                end: round_point((end.x, end.y)),
                analytic_length_um: libm::round(elem.length_m() * 1e6) as i64,
            });
        }
        pose = end;
    }
    out
}

/// Sum of the analytic lengths of the design elements, metres (everything
/// before the final straight).
pub fn analytic_design_length_m() -> f64 {
    DESIGN.iter().map(|e| e.length_m()).sum()
}

/// Nominal length of the final, tuned straight: whatever makes the analytic
/// total exactly 80,000 m.
pub fn final_straight_nominal_m() -> f64 {
    ROUTE_KM as f64 * 1_000.0 - analytic_design_length_m()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KM_UM: i64 = 1_000_000_000;

    #[test]
    fn the_design_leaves_room_for_the_tuned_final_straight() {
        let nominal = final_straight_nominal_m();
        assert!((2_500.0..4_500.0).contains(&nominal), "nominal final straight is {nominal} m");
    }

    #[test]
    fn built_polyline_has_a_vertex_at_each_kilometre_and_short_chords() {
        let built = build();
        assert_eq!(built.km_vertices.len(), ROUTE_KM + 1);
        let mut chain = 0i64;
        let mut at = vec![0i64];
        for w in built.vertices.windows(2) {
            let d = distance_um(w[0], w[1]);
            assert!(d > 0, "zero-length edge");
            chain += d;
            at.push(chain);
        }
        for (km, &vi) in built.km_vertices.iter().enumerate() {
            let err = (at[vi] - km as i64 * KM_UM).abs();
            assert!(err <= 500, "km {km}: chainage error {err} um");
        }
        let total_err = (chain - ROUTE_KM as i64 * KM_UM).abs();
        assert!(total_err <= 1_000, "total chainage error {total_err} um");
        // Nothing but the straights has an edge longer than the arc chord target.
        let long_edges = built.vertices.windows(2).filter(|w| distance_um(w[0], w[1]) > 25_000_000).count();
        assert!(long_edges > 0 && long_edges < 200, "{long_edges} straight edges");
        assert_eq!(analytic_arcs().len(), 8);
    }
}
