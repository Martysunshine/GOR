//! Small planar geometry helpers in local metres (no GEOS/shapely dependency).

pub type Pt = (f64, f64);

pub fn dist(a: Pt, b: Pt) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Absolute area of a ring (closing point optional).
pub fn ring_area(ring: &[Pt]) -> f64 {
    signed_area2(ring).abs() / 2.0
}

fn signed_area2(ring: &[Pt]) -> f64 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        s += a.0 * b.1 - b.0 * a.1;
    }
    s
}

/// Area centroid of a ring; falls back to the vertex mean for a degenerate ring.
pub fn ring_centroid(ring: &[Pt]) -> Pt {
    let n = ring.len();
    let a2 = signed_area2(ring);
    if n < 3 || a2.abs() < 1e-9 {
        let k = n.max(1) as f64;
        return (ring.iter().map(|p| p.0).sum::<f64>() / k, ring.iter().map(|p| p.1).sum::<f64>() / k);
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        let w = a.0 * b.1 - b.0 * a.1;
        cx += (a.0 + b.0) * w;
        cy += (a.1 + b.1) * w;
    }
    (cx / (3.0 * a2), cy / (3.0 * a2))
}

/// Convex hull (Andrew's monotone chain), counter-clockwise, no repeated first point.
pub fn convex_hull(points: &[Pt]) -> Vec<Pt> {
    let mut p: Vec<Pt> = points.to_vec();
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: Pt, a: Pt, b: Pt| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<Pt> = Vec::new();
    for &q in &p {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }
    let mut upper: Vec<Pt> = Vec::new();
    for &q in p.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// The minimum-area oriented rectangle around a ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientedRect {
    pub centre: Pt,
    pub long: f64,
    pub short: f64,
    /// Direction of the long side, degrees in `[0, 180)`, counter-clockwise from +x.
    pub yaw_deg: f64,
}

/// Minimum-area rotated rectangle (one side flush with a convex-hull edge), as shapely's
/// `minimum_rotated_rectangle`. `None` for fewer than three non-collinear points.
pub fn min_rotated_rect(points: &[Pt]) -> Option<OrientedRect> {
    let hull = convex_hull(points);
    if hull.len() < 3 {
        return None;
    }
    let mut best: Option<(f64, Pt, Pt, f64, f64, f64, f64)> = None; // area, u, v, minu, maxu, minv, maxv
    for i in 0..hull.len() {
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        let len = dist(a, b);
        if len < 1e-12 {
            continue;
        }
        let u = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let v = (-u.1, u.0);
        let (mut min_u, mut max_u, mut min_v, mut max_v) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for p in &hull {
            let pu = p.0 * u.0 + p.1 * u.1;
            let pv = p.0 * v.0 + p.1 * v.1;
            min_u = min_u.min(pu);
            max_u = max_u.max(pu);
            min_v = min_v.min(pv);
            max_v = max_v.max(pv);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        if best.as_ref().is_none_or(|b| area < b.0 - 1e-9) {
            best = Some((area, u, v, min_u, max_u, min_v, max_v));
        }
    }
    let (_, u, v, min_u, max_u, min_v, max_v) = best?;
    let (lu, lv) = (max_u - min_u, max_v - min_v);
    let cu = (min_u + max_u) / 2.0;
    let cv = (min_v + max_v) / 2.0;
    let centre = (u.0 * cu + v.0 * cv, u.1 * cu + v.1 * cv);
    let long_dir = if lu >= lv { u } else { v };
    let mut yaw = long_dir.1.atan2(long_dir.0).to_degrees().rem_euclid(180.0);
    if yaw >= 180.0 {
        yaw = 0.0;
    }
    Some(OrientedRect { centre, long: lu.max(lv), short: lu.min(lv), yaw_deg: yaw })
}

/// Distance from `p` to segment `a`-`b`, with the parameter of the nearest point in `[0, 1]`.
pub fn point_segment(p: Pt, a: Pt, b: Pt) -> (f64, f64) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 <= 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
    (dist(p, (a.0 + dx * t, a.1 + dy * t)), t)
}

pub fn polyline_length(line: &[Pt]) -> f64 {
    line.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Distance from `p` to a polyline (to the point for a one-vertex line).
pub fn point_polyline(p: Pt, line: &[Pt]) -> f64 {
    match line.len() {
        0 => f64::INFINITY,
        1 => dist(p, line[0]),
        _ => line.windows(2).map(|w| point_segment(p, w[0], w[1]).0).fold(f64::INFINITY, f64::min),
    }
}

/// Nearest point of a polyline to `p`: `(chainage along the line, distance)`.
pub fn project_on_polyline(p: Pt, line: &[Pt]) -> (f64, f64) {
    let mut best = (0.0, f64::INFINITY);
    let mut acc = 0.0;
    for w in line.windows(2) {
        let (d, t) = point_segment(p, w[0], w[1]);
        let seg = dist(w[0], w[1]);
        if d < best.1 {
            best = (acc + t * seg, d);
        }
        acc += seg;
    }
    best
}

/// Point at `chainage` along the polyline (clamped).
pub fn interpolate(line: &[Pt], chainage: f64) -> Pt {
    let mut acc = 0.0;
    for w in line.windows(2) {
        let seg = dist(w[0], w[1]);
        if chainage <= acc + seg && seg > 0.0 {
            let t = ((chainage - acc) / seg).clamp(0.0, 1.0);
            return (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
        }
        acc += seg;
    }
    *line.last().unwrap_or(&(0.0, 0.0))
}

/// The part of a polyline between two chainages, endpoints interpolated.
pub fn substring(line: &[Pt], from: f64, to: f64) -> Vec<Pt> {
    let mut out = vec![interpolate(line, from)];
    let mut acc = 0.0;
    for w in line.windows(2) {
        acc += dist(w[0], w[1]);
        if acc > from && acc < to {
            out.push(w[1]);
        }
    }
    out.push(interpolate(line, to));
    out
}

/// Douglas–Peucker: which vertices to keep (end points always).
pub fn simplify_keep(line: &[Pt], tol: f64) -> Vec<bool> {
    let n = line.len();
    let mut keep = vec![n < 3; n];
    if n == 0 {
        return keep;
    }
    keep[0] = true;
    keep[n - 1] = true;
    if n < 3 {
        return keep;
    }
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        let mut worst = (0.0, a);
        for i in a + 1..b {
            let d = point_segment(line[i], line[a], line[b]).0;
            if d > worst.0 {
                worst = (d, i);
            }
        }
        if worst.0 > tol {
            keep[worst.1] = true;
            stack.push((a, worst.1));
            stack.push((worst.1, b));
        }
    }
    keep
}

/// Douglas–Peucker simplification keeping the end points (no topology preservation).
pub fn simplify(line: &[Pt], tol: f64) -> Vec<Pt> {
    let keep = simplify_keep(line, tol);
    line.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

/// Whether `p` lies inside the ring (even-odd rule).
pub fn point_in_ring(p: Pt, ring: &[Pt]) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n.saturating_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// A feature to keep clear of: a point, a polyline, or a filled area.
#[derive(Clone, Debug)]
pub enum Shape {
    Point(Pt),
    Line(Vec<Pt>),
    Area(Vec<Pt>),
}

impl Shape {
    fn bounds(&self) -> (f64, f64, f64, f64) {
        let pts: &[Pt] = match self {
            Shape::Point(p) => std::slice::from_ref(p),
            Shape::Line(l) | Shape::Area(l) => l,
        };
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in pts {
            b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
        }
        b
    }

    fn within(&self, p: Pt, buffer: f64) -> bool {
        match self {
            Shape::Point(q) => dist(p, *q) <= buffer,
            Shape::Line(l) => point_polyline(p, l) <= buffer,
            Shape::Area(r) => point_in_ring(p, r) || point_polyline(p, r) <= buffer,
        }
    }
}

/// A set of shapes with a buffer; answers "is this point within the buffer of any of them".
#[derive(Clone, Debug, Default)]
pub struct BufferedSet {
    buffer: f64,
    items: Vec<((f64, f64, f64, f64), Shape)>,
}

impl BufferedSet {
    pub fn new(buffer: f64) -> Self {
        BufferedSet { buffer, items: Vec::new() }
    }
    pub fn push(&mut self, s: Shape) {
        let b = s.bounds();
        if b.0 <= b.2 {
            self.items.push((b, s));
        }
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn contains(&self, p: Pt) -> bool {
        let m = self.buffer;
        self.items.iter().any(|(b, s)| p.0 >= b.0 - m && p.0 <= b.2 + m && p.1 >= b.1 - m && p.1 <= b.3 + m && s.within(p, m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_rectangle_has_exact_yaw_and_size() {
        // A 20 x 8 m rectangle rotated by 35 degrees about (100, 200).
        let a = 35.0_f64.to_radians();
        let (u, v) = ((a.cos(), a.sin()), (-a.sin(), a.cos()));
        let c = (100.0, 200.0);
        let corner = |s1: f64, s2: f64| (c.0 + u.0 * s1 * 10.0 + v.0 * s2 * 4.0, c.1 + u.1 * s1 * 10.0 + v.1 * s2 * 4.0);
        let ring = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
        let r = min_rotated_rect(&ring).unwrap();
        assert!((r.long - 20.0).abs() < 1e-9 && (r.short - 8.0).abs() < 1e-9, "{r:?}");
        assert!((r.yaw_deg - 35.0).abs() < 1e-9, "{r:?}");
        assert!((r.centre.0 - 100.0).abs() < 1e-9 && (r.centre.1 - 200.0).abs() < 1e-9);
        // Same box, long side across: 125 degrees.
        let ring2 = [corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0)];
        assert!((min_rotated_rect(&ring2).unwrap().yaw_deg - 35.0).abs() < 1e-9);
        let tall: Vec<Pt> = ring.iter().map(|p| (p.0 - c.0, p.1 - c.1)).map(|(x, y)| (-y + c.0, x + c.1)).collect();
        assert!((min_rotated_rect(&tall).unwrap().yaw_deg - 125.0).abs() < 1e-9);
    }

    #[test]
    fn l_shaped_footprint_gets_the_bounding_rectangle() {
        let l = [(0.0, 0.0), (10.0, 0.0), (10.0, 4.0), (4.0, 4.0), (4.0, 10.0), (0.0, 10.0)];
        let r = min_rotated_rect(&l).unwrap();
        assert!((r.long - 10.0).abs() < 1e-9 && (r.short - 10.0).abs() < 1e-9);
        assert!((ring_area(&l) - 64.0).abs() < 1e-9);
        let c = ring_centroid(&l);
        assert!(c.0 < 5.0 && c.1 < 5.0);
    }

    #[test]
    fn substring_simplify_and_projection() {
        let line = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)];
        assert!((polyline_length(&line) - 200.0).abs() < 1e-9);
        let s = substring(&line, 50.0, 150.0);
        assert_eq!(s, vec![(50.0, 0.0), (100.0, 0.0), (100.0, 50.0)]);
        let (ch, d) = project_on_polyline((120.0, 30.0), &line);
        assert!((ch - 130.0).abs() < 1e-9 && (d - 20.0).abs() < 1e-9);
        let wiggle = [(0.0, 0.0), (50.0, 0.4), (100.0, 0.0)];
        assert_eq!(simplify(&wiggle, 1.0), vec![(0.0, 0.0), (100.0, 0.0)]);
        assert_eq!(simplify(&wiggle, 0.1).len(), 3);
    }

    #[test]
    fn buffered_set_covers_points_lines_and_areas() {
        let mut s = BufferedSet::new(150.0);
        s.push(Shape::Point((0.0, 0.0)));
        s.push(Shape::Area(vec![(1000.0, 1000.0), (1100.0, 1000.0), (1100.0, 1100.0), (1000.0, 1100.0)]));
        s.push(Shape::Line(vec![(-1000.0, 500.0), (-500.0, 500.0)]));
        assert!(s.contains((100.0, 100.0)) && !s.contains((200.0, 200.0)));
        assert!(s.contains((1050.0, 1050.0)) && s.contains((1240.0, 1050.0)) && !s.contains((1260.0, 1050.0)));
        assert!(s.contains((-700.0, 640.0)) && !s.contains((-700.0, 660.0)));
    }
}
