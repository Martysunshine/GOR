//! Bare-earth correction of the terrain lattice.
//!
//! Copernicus GLO-30 is a surface model: buildings and tree canopy are part of its heights. Before the lattice is
//! quantised, every sample under a usable building footprint (or within [`BUILDING_MARGIN_M`] of it, where the
//! 30 m model smears the roof) and every sample under a forest, park or orchard polygon (plus one neighbouring
//! sample, where the canopy smears) is replaced by ground interpolated from the open ground around it: a harmonic
//! (Laplace) fill whose boundary values are the unchanged samples just outside, solved by successive
//! over-relaxation. A harmonic fill has no interior minimum or maximum (no pit, no plateau) and meets the ring
//! continuously; the result is never above the surface model (`min(surface, fill)`). Samples outside the masks are
//! not touched. Roads, rail and water are already on the ground and are not masked.

use crate::geo::{self, Pt};
use std::collections::VecDeque;

/// Samples this close to a building footprint (metres) are masked: the bilinear surface of a 30 m model rises
/// from one post (about 30 m) away from a roof.
pub const BUILDING_MARGIN_M: f64 = 30.0;
/// The fill stops when no sample moves more than this between sweeps (metres).
pub const FILL_TOLERANCE_M: f64 = 0.001;
/// Upper bound on fill sweeps.
pub const MAX_SWEEPS: usize = 20_000;
/// Largest lowering under vegetation only (metres): the tallest canopy in the region. A fill across a large wood
/// on a hill would otherwise cut the hill away; below this the surface model keeps the real relief.
pub const MAX_CANOPY_DROP_M: f64 = 35.0;
/// Largest lowering under or beside a building footprint (metres).
pub const MAX_BUILDING_DROP_M: f64 = 80.0;

/// The text written to the summary.
pub const CORRECTION_RULE: &str = "bare-earth correction of the GLO-30 surface model before the lattice is \
quantised: samples inside or within 30 m of every usable building footprint, and samples inside every forest, park \
or orchard polygon of the map layers plus one neighbouring sample, are replaced by a harmonic (Laplace) fill from \
the unchanged samples just outside them (successive over-relaxation to 1 mm), never above the surface model and \
never more than 35 m below it under vegetation or 80 m under buildings (so a fill across a large wood cannot cut \
away a real hill); open \
ground, roads, rail and water are not changed. Military features are not used as masks. Building heights use the \
surface model minus this corrected ground.";

/// A polygon in metres: outer ring and holes, each without the closing point.
pub type Polygon = (Vec<Pt>, Vec<Vec<Pt>>);

/// A row-major lattice of heights in metres: sample `(i, j)` is at `((i0 + i) * cell_m, (j0 + j) * cell_m)`.
pub struct Lattice<'a> {
    pub h: &'a mut [f64],
    pub n_i: usize,
    pub n_j: usize,
    pub i0: i64,
    pub j0: i64,
    pub cell_m: f64,
}

/// What the correction did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Correction {
    /// Building footprints that masked at least one sample.
    pub footprints_flattened: usize,
    /// Forest, park and orchard polygons that masked at least one sample.
    pub polygons_flattened: usize,
    /// Samples lowered by the correction.
    pub samples_changed: usize,
    /// Largest lowering, metres.
    pub max_change_m: f64,
}

impl Lattice<'_> {
    fn x(&self, i: usize) -> f64 {
        (self.i0 + i as i64) as f64 * self.cell_m
    }
    fn y(&self, j: usize) -> f64 {
        (self.j0 + j as i64) as f64 * self.cell_m
    }
    /// Index range of samples with coordinate in `[lo, hi]` along one axis.
    fn range(o: i64, n: usize, cell: f64, lo: f64, hi: f64) -> std::ops::Range<usize> {
        let a = ((lo / cell).ceil() as i64 - o).clamp(0, n as i64) as usize;
        let b = ((hi / cell).floor() as i64 - o + 1).clamp(0, n as i64) as usize;
        a..b.max(a)
    }
}

fn bounds(pts: &[Pt]) -> (f64, f64, f64, f64) {
    pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
}

/// Samples within `margin` of a footprint ring (no closing point) or inside it.
fn footprint_cells(l: &Lattice, ring: &[Pt], margin: f64) -> Vec<usize> {
    if ring.len() < 3 {
        return Vec::new();
    }
    let (x0, y0, x1, y1) = bounds(ring);
    let mut closed = ring.to_vec();
    closed.push(ring[0]);
    let mut out = Vec::new();
    for j in Lattice::range(l.j0, l.n_j, l.cell_m, y0 - margin, y1 + margin) {
        for i in Lattice::range(l.i0, l.n_i, l.cell_m, x0 - margin, x1 + margin) {
            let p = (l.x(i), l.y(j));
            if geo::point_in_ring(p, ring) || geo::point_polyline(p, &closed) <= margin {
                out.push(j * l.n_i + i);
            }
        }
    }
    out
}

/// Samples inside a polygon with holes (even-odd scanlines), grown by one sample (4-neighbourhood).
fn polygon_cells(l: &Lattice, outer: &[Pt], holes: &[Vec<Pt>]) -> Vec<usize> {
    if outer.len() < 3 {
        return Vec::new();
    }
    let (_, y0, _, y1) = bounds(outer);
    let mut inside = std::collections::BTreeSet::new();
    let rings: Vec<&[Pt]> = std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)).collect();
    for j in Lattice::range(l.j0, l.n_j, l.cell_m, y0, y1) {
        let y = l.y(j);
        let mut xs: Vec<f64> = Vec::new();
        for r in &rings {
            for k in 0..r.len() {
                let (a, b) = (r[k], r[(k + 1) % r.len()]);
                if (a.1 > y) != (b.1 > y) {
                    xs.push(a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            for i in Lattice::range(l.i0, l.n_i, l.cell_m, pair[0], pair[1]) {
                inside.insert(j * l.n_i + i);
            }
        }
    }
    let mut grown = inside.clone();
    for &c in &inside {
        let (i, j) = (c % l.n_i, c / l.n_i);
        if i > 0 {
            grown.insert(c - 1);
        }
        if i + 1 < l.n_i {
            grown.insert(c + 1);
        }
        if j > 0 {
            grown.insert(c - l.n_i);
        }
        if j + 1 < l.n_j {
            grown.insert(c + l.n_i);
        }
    }
    grown.into_iter().collect()
}

fn neighbours(c: usize, n_i: usize, n_j: usize) -> impl Iterator<Item = usize> {
    let (i, j) = (c % n_i, c / n_i);
    [(i > 0).then(|| c - 1), (i + 1 < n_i).then(|| c + 1), (j > 0).then(|| c - n_i), (j + 1 < n_j).then(|| c + n_i)].into_iter().flatten()
}

/// Correct the lattice in place: mask the footprints (open rings, metres) and the vegetation polygons (outer ring
/// and holes, open rings, metres), then fill the masked samples with ground from the open ground around them.
pub fn correct_ground(l: &mut Lattice, footprints: &[Vec<Pt>], polygons: &[Polygon]) -> Correction {
    let n = l.n_i * l.n_j;
    let mut masked = vec![false; n];
    let foot_cells: Vec<Vec<usize>> = footprints.iter().map(|r| footprint_cells(l, r, BUILDING_MARGIN_M)).collect();
    let poly_cells: Vec<Vec<usize>> = polygons.iter().map(|(o, h)| polygon_cells(l, o, h)).collect();
    // Per-sample cap on the lowering: buildings may be tall, canopy is not.
    let mut cap = vec![0.0f64; n];
    for c in poly_cells.iter().flatten() {
        masked[*c] = true;
        cap[*c] = MAX_CANOPY_DROP_M;
    }
    for c in foot_cells.iter().flatten() {
        masked[*c] = true;
        cap[*c] = MAX_BUILDING_DROP_M;
    }
    // A masked region with no open sample beside it (the whole lattice) keeps the surface model.
    let mut seen = vec![false; n];
    let mut max_extent = 1usize;
    for start in 0..n {
        if !masked[start] || seen[start] {
            continue;
        }
        let mut comp = vec![start];
        seen[start] = true;
        let mut queue = VecDeque::from([start]);
        let mut touches_open = false;
        while let Some(c) = queue.pop_front() {
            for nb in neighbours(c, l.n_i, l.n_j) {
                if !masked[nb] {
                    touches_open = true;
                } else if !seen[nb] {
                    seen[nb] = true;
                    comp.push(nb);
                    queue.push_back(nb);
                }
            }
        }
        if touches_open {
            let (mut i0, mut i1, mut j0, mut j1) = (usize::MAX, 0, usize::MAX, 0);
            for &c in &comp {
                let (i, j) = (c % l.n_i, c / l.n_i);
                (i0, i1, j0, j1) = (i0.min(i), i1.max(i), j0.min(j), j1.max(j));
            }
            max_extent = max_extent.max(i1 - i0 + 1).max(j1 - j0 + 1);
        } else {
            for c in comp {
                masked[c] = false;
            }
        }
    }
    let cells: Vec<usize> = (0..n).filter(|c| masked[*c]).collect();
    let surface: Vec<f64> = l.h.to_vec();
    // Start from the inverse-distance mean of the nearest open samples along the row and the column.
    for &c in &cells {
        let (i, j) = (c % l.n_i, c / l.n_i);
        let (mut sum, mut wsum) = (0.0, 0.0);
        let steps: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        for (di, dj) in steps {
            let (mut ii, mut jj, mut d) = (i as i64 + di, j as i64 + dj, 1.0);
            while ii >= 0 && jj >= 0 && (ii as usize) < l.n_i && (jj as usize) < l.n_j {
                let k = jj as usize * l.n_i + ii as usize;
                if !masked[k] {
                    sum += surface[k] / d;
                    wsum += 1.0 / d;
                    break;
                }
                (ii, jj, d) = (ii + di, jj + dj, d + 1.0);
            }
        }
        if wsum > 0.0 {
            l.h[c] = sum / wsum;
        }
    }
    // Successive over-relaxation of the Laplace equation (zero-gradient at the lattice edge).
    let omega = 2.0 / (1.0 + (std::f64::consts::PI / (max_extent as f64 + 1.0)).sin());
    for _ in 0..MAX_SWEEPS {
        let mut worst = 0.0f64;
        for &c in &cells {
            let (mut s, mut k) = (0.0, 0.0);
            for nb in neighbours(c, l.n_i, l.n_j) {
                s += l.h[nb];
                k += 1.0;
            }
            let d = omega * (s / k - l.h[c]);
            l.h[c] += d;
            worst = worst.max(d.abs());
        }
        if worst < FILL_TOLERANCE_M {
            break;
        }
    }
    let mut out = Correction::default();
    for &c in &cells {
        l.h[c] = l.h[c].min(surface[c]).max(surface[c] - cap[c]);
        let change = surface[c] - l.h[c];
        if change > 0.0 {
            out.samples_changed += 1;
            out.max_change_m = out.max_change_m.max(change);
        }
    }
    out.footprints_flattened = foot_cells.iter().filter(|v| v.iter().any(|c| masked[*c])).count();
    out.polygons_flattened = poly_cells.iter().filter(|v| v.iter().any(|c| masked[*c])).count();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f64, y0: f64, side: f64) -> Vec<Pt> {
        vec![(x0, y0), (x0 + side, y0), (x0 + side, y0 + side), (x0, y0 + side)]
    }

    /// A 3 km lattice (101 x 101 samples at 30 m) of a tilted, gently curved true ground; the surface model adds a
    /// 20 m building and 18 m of canopy over a 300 m wood (with a clearing).
    fn scene() -> (Vec<f64>, Vec<f64>, Vec<Vec<Pt>>, Vec<Polygon>) {
        let ground = |x: f64, y: f64| 120.0 + 0.02 * x - 0.01 * y + 3.0 * ((x / 900.0).sin() * (y / 1300.0).cos());
        let building = square(1000.0, 1000.0, 60.0);
        let wood = (square(1800.0, 600.0, 300.0), vec![square(1900.0, 700.0, 60.0)]);
        let (mut g, mut s) = (Vec::new(), Vec::new());
        for j in 0..101 {
            for i in 0..101 {
                let (x, y) = (f64::from(i) * 30.0, f64::from(j) * 30.0);
                let gr = ground(x, y);
                let in_b = (995.0..=1065.0).contains(&x) && (995.0..=1065.0).contains(&y);
                let in_w = geo::point_in_ring((x, y), &wood.0) && !geo::point_in_ring((x, y), &wood.1[0]);
                g.push(gr);
                s.push(gr + if in_b { 20.0 } else if in_w { 18.0 } else { 0.0 });
            }
        }
        (g, s, vec![building], vec![wood])
    }

    fn run(surface: &[f64], f: &[Vec<Pt>], p: &[Polygon]) -> (Vec<f64>, Correction) {
        let mut h = surface.to_vec();
        let c = correct_ground(&mut Lattice { h: &mut h, n_i: 101, n_j: 101, i0: 0, j0: 0, cell_m: 30.0 }, f, p);
        (h, c)
    }

    #[test]
    fn a_building_and_a_wood_are_brought_down_to_the_true_ground_and_open_ground_is_unchanged() {
        let (truth, surface, f, p) = scene();
        let (h, c) = run(&surface, &f, &p);
        let mut worst_masked: f64 = 0.0;
        for k in 0..h.len() {
            if surface[k] > truth[k] {
                worst_masked = worst_masked.max((h[k] - truth[k]).abs());
            }
        }
        assert!(worst_masked < 1.0, "corrected ground is {worst_masked:.2} m from the true ground at worst");
        // Open ground outside every mask is untouched, bit for bit; nothing ends up above the surface model.
        let near = |k: usize| {
            let (x, y) = ((k % 101) as f64 * 30.0, (k / 101) as f64 * 30.0);
            (940.0..=1120.0).contains(&x) && (940.0..=1120.0).contains(&y) || (1760.0..=2140.0).contains(&x) && (560.0..=940.0).contains(&y)
        };
        assert!((0..h.len()).filter(|k| !near(*k)).all(|k| h[k] == surface[k]));
        assert!(h.iter().zip(&surface).all(|(a, b)| a <= b));
        assert_eq!((c.footprints_flattened, c.polygons_flattened), (1, 1));
        assert!((17.0..=20.5).contains(&c.max_change_m), "{c:?}");
        assert!(c.samples_changed >= 100, "{c:?}");
    }

    #[test]
    fn the_correction_is_deterministic_on_the_integer_lattice() {
        let (_, surface, f, p) = scene();
        let q = |h: &[f64]| h.iter().map(|v| (v * 10.0).round_ties_even() as i64).collect::<Vec<i64>>();
        let (a, ca) = run(&surface, &f, &p);
        let (b, cb) = run(&surface, &f, &p);
        assert_eq!(q(&a), q(&b));
        assert_eq!(ca, cb);
        // No masks: nothing changes.
        let (c, cc) = run(&surface, &[], &[]);
        assert_eq!(c, surface);
        assert_eq!(cc, Correction::default());
    }

    #[test]
    fn a_wood_over_a_hill_keeps_the_hill_lowering_at_most_the_canopy_cap() {
        // A 60 m hill entirely under a 1.5 km wood with 20 m canopy: a fill from the wood's edge alone would cut
        // the hill away; the cap keeps it.
        let n = 101usize;
        let hill = |x: f64, y: f64| 100.0 + 60.0 * (-((x - 1500.0).powi(2) + (y - 1500.0).powi(2)) / (2.0 * 400.0f64.powi(2))).exp();
        let wood: Polygon = (square(750.0, 750.0, 1500.0), Vec::new());
        let (mut truth, mut surface) = (Vec::new(), Vec::new());
        for j in 0..n {
            for i in 0..n {
                let (x, y) = (i as f64 * 30.0, j as f64 * 30.0);
                truth.push(hill(x, y));
                surface.push(hill(x, y) + if geo::point_in_ring((x, y), &wood.0) { 20.0 } else { 0.0 });
            }
        }
        let mut h = surface.clone();
        let c = correct_ground(&mut Lattice { h: &mut h, n_i: n, n_j: n, i0: 0, j0: 0, cell_m: 30.0 }, &[], &[wood]);
        assert!(c.max_change_m <= MAX_CANOPY_DROP_M + 1e-9, "{c:?}");
        let top = 50 * n + 50;
        assert!(h[top] >= truth[top] - 20.0, "the hilltop survives: {} vs true {}", h[top], truth[top]);
        assert!(h.iter().zip(&surface).all(|(a, b)| *a <= *b && *a >= *b - MAX_CANOPY_DROP_M - 1e-9));
    }

    #[test]
    fn a_mask_covering_the_whole_lattice_keeps_the_surface() {
        let surface = vec![5.0; 9];
        let mut h = surface.clone();
        let all = vec![vec![(-100.0, -100.0), (200.0, -100.0), (200.0, 200.0), (-100.0, 200.0)]];
        let c = correct_ground(&mut Lattice { h: &mut h, n_i: 3, n_j: 3, i0: 0, j0: 0, cell_m: 30.0 }, &all, &[]);
        assert_eq!(h, surface);
        assert_eq!(c.footprints_flattened, 0);
    }
}
