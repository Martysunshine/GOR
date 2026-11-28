//! The committed Ridge Road pack: geometry, terrain, the Valley Yard
//! orientation fixture, objects, the air path and the loader's happy path.
//!
//! Run with `-- --nocapture` to see the measured values these tests print.

mod common;

use common::*;
use gor_core::canon::sha256_hex;
use gor_core::geom::{PointMm, distance_um};
use gor_core::ids::{AirPathId, EntityId, LandmarkId, StopId};
use gor_core::pack::{WORLD_ASSET_PATH, chunk_asset_path};
use gor_core::terrain::{ChunkIx, SampleIx};
use gor_exercise::ridge_road;
use std::collections::{BTreeMap, BTreeSet};

const KM_UM: i64 = 1_000_000_000;
const M_UM: i64 = 1_000_000;

fn entity_id(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}
fn landmark_id(s: &str) -> LandmarkId {
    LandmarkId::new(s).unwrap()
}
fn stop_id(s: &str) -> StopId {
    StopId::new(s).unwrap()
}

fn dist_mm(a: PointMm, b: PointMm) -> f64 {
    (((a.x_mm - b.x_mm) as f64).powi(2) + ((a.y_mm - b.y_mm) as f64).powi(2)).sqrt()
}

// ---------------------------------------------------------------------------
// The committed pack is exactly what the generator produces
// ---------------------------------------------------------------------------

#[test]
fn committed_pack_is_byte_identical_to_the_generator_output() {
    let out = ridge_road::generate_with_fixture();

    // Same set of files, no extras and none missing.
    let on_disk = hash_tree(&pack_dir());
    let generated: BTreeMap<String, String> =
        out.pack.files.iter().map(|(path, bytes)| (path.clone(), sha256_hex(bytes))).collect();
    let extra: Vec<_> = on_disk.keys().filter(|p| !generated.contains_key(*p)).collect();
    let missing: Vec<_> = generated.keys().filter(|p| !on_disk.contains_key(*p)).collect();
    assert!(extra.is_empty() && missing.is_empty(), "files only on disk: {extra:?}; only generated: {missing:?}");
    // Same bytes in every file.
    let differing: Vec<_> = generated.iter().filter(|(p, h)| on_disk[*p] != **h).map(|(p, _)| p).collect();
    assert!(differing.is_empty(), "files whose bytes differ from the generator: {differing:?}");

    // The manifest on disk parses to the manifest the generator built, and the
    // orientation fixture is byte-identical too.
    assert_eq!(pack().manifest(), &out.pack.manifest);
    let fixture = std::fs::read(fixture_path()).expect("fixture is committed");
    assert_eq!(fixture, out.orientation_fixture.as_bytes(), "fixtures/orientation/valley-yard.json differs");
    eprintln!(
        "pack: {} files, {} bytes of assets, content hash {}",
        generated.len(),
        out.pack.manifest.assets.iter().map(|a| a.bytes).sum::<u64>(),
        out.pack.manifest.content_hash
    );
}

#[test]
fn generated_json_is_pretty_with_two_space_indent_and_a_trailing_newline() {
    for file in ["manifest.json", WORLD_ASSET_PATH] {
        let bytes = std::fs::read(pack_dir().join(file)).unwrap();
        let text = String::from_utf8(bytes).expect("UTF-8");
        assert!(text.ends_with("}\n") && !text.ends_with("}\n\n"), "{file}: exactly one trailing newline");
        assert!(!text.contains('\r'), "{file}: LF line endings only");
        assert!(text.starts_with("{\n  \""), "{file}: two-space indent");
        // Re-serialising the typed record reproduces the file byte for byte (field order, indent, newline).
        let again = if file == "manifest.json" {
            serde_json::to_string_pretty(&serde_json::from_str::<gor_core::pack::ExerciseManifest>(&text).unwrap())
                .unwrap()
        } else {
            serde_json::to_string_pretty(&serde_json::from_str::<gor_core::world::WorldData>(&text).unwrap()).unwrap()
        };
        assert_eq!(again + "\n", text, "{file} is serde_json pretty output");
    }
}

#[test]
fn manifest_records_the_authored_exercise_exactly_as_specified() {
    let m = pack().manifest();
    assert_eq!(m.schema_version, gor_core::pack::EXERCISE_SCHEMA_VERSION);
    assert_eq!(m.pack_type, "exercise");
    assert_eq!(m.exercise_id.as_str(), ridge_road::EXERCISE_ID);
    assert_eq!(m.pack_version, "2026.11.28");
    assert_eq!(m.title, "Ridge Road");
    assert_eq!(m.kind, gor_core::world::ExerciseKind::Authored);
    assert_eq!(m.frame, "local metres: x east, y north, z up; no geographic transformation");
    assert_eq!(m.coordinate_precision_mm, 1);
    assert_eq!(m.route_length_tolerance_um, 1_000);
    assert_eq!(m.generator, "gor-exercise ridge-road generator v1");
    assert!(m.geo_source.is_none(), "an authored exercise has no geographic source");
    assert!(m.description.contains("fictional") && m.description.contains("no geographic"), "{}", m.description);
    assert!(!m.description.contains('\n'), "the description is one paragraph");
    let spec = &m.chunk_spec;
    assert_eq!(
        (spec.cells_per_side, spec.cell_mm, spec.z_quantum_mm, spec.z_min_mm, spec.z_max_mm),
        (64, 16_000, 100, -100_000, 1_000_000)
    );
    assert!(m.chunks.windows(2).all(|w| w[0] < w[1]), "chunks are ascending");
    let paths: Vec<&str> = m.assets.iter().map(|a| a.path.as_str()).collect();
    assert!(paths.windows(2).all(|w| w[0].as_bytes() < w[1].as_bytes()), "assets are sorted by path");
    assert!(paths.iter().all(|p| !p.contains('\\')), "asset paths use '/'");
    assert_eq!(paths.len(), m.chunks.len() + 1, "world.json plus one asset per chunk");
    assert!(m.assets.iter().any(|a| a.path == WORLD_ASSET_PATH));
    for ix in &m.chunks {
        assert!(paths.contains(&chunk_asset_path(*ix).as_str()));
    }
    assert_eq!(m.content_hash, gor_core::pack::content_hash(&m.assets));
}

// ---------------------------------------------------------------------------
// Route
// ---------------------------------------------------------------------------

#[test]
fn route_length_is_80_km_within_one_millimetre() {
    let r = route();
    let diff = r.length_um() - 80_000 * M_UM;
    eprintln!(
        "route length {} um; difference from 80,000 m: {diff} um; {} vertices",
        r.length_um(),
        r.vertices().len()
    );
    assert!(diff.abs() <= pack().manifest().route_length_tolerance_um, "off by {diff} um");
    assert_eq!(r.id().as_str(), "ridge-road");
    assert_eq!(r.name(), "Ridge Road");
    // The analytic design totals exactly 80,000 m (arcs and straights, the final straight included).
    let analytic = ridge_road::analytic_design_length_m() + ridge_road::final_straight_nominal_m();
    assert!((analytic - 80_000.0).abs() < 1e-6, "analytic total is {analytic} m");
}

#[test]
fn route_starts_at_the_origin_and_has_no_closed_segments() {
    assert_eq!(route().vertices()[0], PointMm::new(0, 0));
    assert!(world().closed_segments.is_empty(), "the baseline has no closures");
}

#[test]
fn route_has_80_segments_seg_000_to_seg_079_each_a_kilometre_long() {
    let r = route();
    assert_eq!(r.segments().len(), 80);
    for (k, seg) in r.segments().iter().enumerate() {
        assert_eq!(seg.id.as_str(), format!("seg-{k:03}"));
        let (start, end) = r.segment_range_um(k);
        assert!((start - k as i64 * KM_UM).abs() <= 1_000, "seg-{k:03} starts at {start} um");
        assert!((end - (k as i64 + 1) * KM_UM).abs() <= 1_000, "seg-{k:03} ends at {end} um");
    }
}

#[test]
fn route_has_a_vertex_at_every_kilometre_within_a_millimetre() {
    let r = route();
    let mut worst = 0;
    for k in 0..=80i64 {
        let err = (0..r.vertices().len()).map(|i| (r.vertex_chainage_um(i) - k * KM_UM).abs()).min().unwrap();
        worst = worst.max(err);
        assert!(err <= 1_000, "no vertex within 1 mm of {k} km (closest is {err} um away)");
    }
    eprintln!("kilometre vertices: worst chainage error {worst} um");
}

#[test]
fn seg_041_contains_the_valley_yard_stop_at_41_5_km() {
    let r = route();
    let stop = &world().stops[&stop_id(ridge_road::VALLEY_YARD_STOP)];
    assert_eq!(stop.chainage_um, 41_500_000_000);
    assert_eq!(ridge_road::VALLEY_YARD_SEGMENT, "seg-041");
    let idx = r.segment_index(&gor_core::ids::SegmentId::new(ridge_road::VALLEY_YARD_SEGMENT).unwrap()).unwrap();
    let (start, end) = r.segment_range_um(idx);
    assert!(start <= stop.chainage_um && stop.chainage_um < end, "41.5 km is outside [{start}, {end})");
    assert_eq!(r.segment_at(stop.chainage_um).id.as_str(), "seg-041");
}

#[test]
fn eight_named_stops_sit_where_the_brief_puts_them() {
    let expect = [
        ("west-depot", "West Depot", 3_200),
        ("pine-cut", "Pine Cut", 12_000),
        ("river-bridge", "River Bridge", 24_600),
        ("mast-hill", "Mast Hill Turn", 36_000),
        ("valley-yard", "Valley Yard", 41_500),
        ("ridge-pumping", "Ridge Pumping Station", 46_800),
        ("millbrook", "Millbrook", 61_000),
        ("east-terminal", "East Terminal", 78_500),
    ];
    assert_eq!(world().stops.len(), 8);
    for (id, name, metres) in expect {
        let s = &world().stops[&stop_id(id)];
        assert_eq!((s.name.as_str(), s.chainage_um, s.route_id.as_str()), (name, metres * M_UM, "ridge-road"));
        assert!((3..=8).contains(&s.dwell_ticks), "{id}: dwell {} ticks", s.dwell_ticks);
        assert!(world().stop_pos(&s.id).is_some(), "{id} is on terrain");
    }
}

#[test]
fn point_at_zero_forty_and_eighty_km_lie_on_the_road() {
    let r = route();
    let v = r.vertices();
    assert_eq!(r.point_at(0), PointMm::new(0, 0));
    for km in [40i64, 80] {
        let p = r.point_at(km * KM_UM);
        // The vertex at that kilometre is at most a millimetre from the exact chainage.
        let vertex = (0..v.len()).min_by_key(|&i| (r.vertex_chainage_um(i) - km * KM_UM).abs()).unwrap();
        assert!(dist_mm(p, v[vertex]) <= 1.5, "{km} km: point_at is {} mm from the km vertex", dist_mm(p, v[vertex]));
        assert!(distance_to_route_mm(r, p) < 0.5, "{km} km is on the polyline");
        assert!((r.nearest_chainage_um(p) - km * KM_UM).abs() <= 3_000, "chainage round-trips to within 3 mm");
    }
    assert_eq!(r.point_at(80 * KM_UM), *v.last().unwrap(), "the 80 km point is the route end");
    eprintln!(
        "point_at: 0 km {:?}, 40 km {:?}, 80 km {:?}",
        r.point_at(0),
        r.point_at(40 * KM_UM),
        r.point_at(80 * KM_UM)
    );
}

#[test]
fn curved_sections_follow_the_analytic_arcs_and_match_their_length_within_the_recorded_tolerance() {
    let r = route();
    let v = r.vertices();
    let tol = pack().manifest().route_length_tolerance_um;
    let nearest =
        |p: PointMm| (0..v.len()).min_by_key(|&i| (v[i].x_mm - p.x_mm).pow(2) + (v[i].y_mm - p.y_mm).pow(2)).unwrap();
    let arcs = ridge_road::analytic_arcs();
    assert_eq!(arcs.len(), 8);

    let (mut worst_len, mut worst_radial, mut worst_chord) = (0i64, 0.0f64, 0i64);
    let mut last_arc_end = 0;
    for arc in &arcs {
        assert!(arc.radius_mm >= 400_000, "arc {} has radius {} mm", arc.index, arc.radius_mm);
        let (i0, i1) = (nearest(arc.start), nearest(arc.end));
        last_arc_end = i1;
        // Chainage along the discretised arc against the analytic arc length R * sweep.
        let polyline_um = r.vertex_chainage_um(i1) - r.vertex_chainage_um(i0);
        let diff = polyline_um - arc.analytic_length_um;
        worst_len = worst_len.max(diff.abs());
        eprintln!(
            "arc {}: R {} m, sweep {} deg, analytic {} um, polyline {} um, difference {diff} um over {} vertices",
            arc.index,
            arc.radius_mm / 1_000,
            arc.sweep_mdeg / 1_000,
            arc.analytic_length_um,
            polyline_um,
            i1 - i0 + 1
        );
        assert!(
            diff.abs() <= tol,
            "arc {}: chainage differs from the analytic length by {diff} um (> {tol})",
            arc.index
        );
        // Every vertex lies within a few centimetres of the analytic circle: up to u^2/24R (14 mm at the
        // tightest curve) outside it from the concentric-circle discretisation, and a few millimetres either
        // way from choosing whole-millimetre positions that keep the chainage exact.
        for (k, p) in v[i0..=i1].iter().enumerate() {
            let radial = dist_mm(*p, arc.centre) - arc.radius_mm as f64;
            worst_radial = worst_radial.max(radial.abs());
            assert!(
                (-12.0..=40.0).contains(&radial),
                "arc {}: vertex {} is {radial} mm off the circle",
                arc.index,
                i0 + k
            );
        }
        for i in i0..i1 {
            let chord = distance_um(v[i], v[i + 1]);
            worst_chord = worst_chord.max(chord);
            assert!(chord <= ridge_road::ARC_CHORD_MAX_MM * 1_000, "arc {}: chord {chord} um", arc.index);
        }
    }
    eprintln!(
        "arcs: worst length difference {worst_len} um (tolerance {tol} um), worst radial offset {worst_radial:.1} mm, longest chord {worst_chord} um"
    );

    // The final straight is tuned to land the total on 80,000 m: its length against its nominal.
    let last = v.len() - 1;
    let tuned = r.vertex_chainage_um(last) - r.vertex_chainage_um(last_arc_end);
    let nominal = (ridge_road::final_straight_nominal_m() * 1e6).round() as i64;
    eprintln!("final straight: built {tuned} um, nominal {nominal} um, tuning {} um", tuned - nominal);
    assert!((tuned - nominal).abs() <= tol);
}

#[test]
fn only_the_straights_have_edges_longer_than_the_chord_limit() {
    let r = route();
    let v = r.vertices();
    let near =
        |p: PointMm| (0..v.len()).min_by_key(|&i| (v[i].x_mm - p.x_mm).pow(2) + (v[i].y_mm - p.y_mm).pow(2)).unwrap();
    let spans: Vec<(usize, usize)> = ridge_road::analytic_arcs().iter().map(|a| (near(a.start), near(a.end))).collect();
    let mut long_edges = 0;
    for i in 0..v.len() - 1 {
        let len = distance_um(v[i], v[i + 1]);
        assert!(len > 0);
        let on_arc = spans.iter().any(|&(a, b)| i >= a && i < b);
        if on_arc {
            assert!(len <= ridge_road::ARC_CHORD_MAX_MM * 1_000, "edge {i} on an arc is {len} um");
        } else if len > ridge_road::ARC_CHORD_MAX_MM * 1_000 {
            long_edges += 1;
            assert!(len <= 1_000 * M_UM + 1_000, "straight edge {i} is {len} um");
        }
    }
    assert!(long_edges > 40, "straights are single long edges ({long_edges})");
}

#[test]
fn route_fits_70_by_40_km_and_distant_parts_stay_at_least_4_km_apart() {
    let r = route();
    let v = r.vertices();
    let (min_x, max_x) = (v.iter().map(|p| p.x_mm).min().unwrap(), v.iter().map(|p| p.x_mm).max().unwrap());
    let (min_y, max_y) = (v.iter().map(|p| p.y_mm).min().unwrap(), v.iter().map(|p| p.y_mm).max().unwrap());
    eprintln!("route extent {} m x {} m", (max_x - min_x) / 1_000, (max_y - min_y) / 1_000);
    assert!(max_x - min_x <= 70_000_000 && max_y - min_y <= 40_000_000);

    // "Non-adjacent" parts: at least 6 km apart along the road.
    let pts: Vec<(i64, PointMm)> = (0..=800).map(|k| (k * 100 * M_UM, r.point_at(k * 100 * M_UM))).collect();
    let mut closest = f64::MAX;
    for (i, (ci, pi)) in pts.iter().enumerate() {
        for (cj, pj) in &pts[i + 1..] {
            if cj - ci >= 6_000 * M_UM {
                closest = closest.min(dist_mm(*pi, *pj));
            }
        }
    }
    eprintln!("closest approach of parts 6 km or more apart along the road: {:.0} m", closest / 1_000.0);
    assert!(closest >= 4_000_000.0, "parts of the road come within {:.0} m of each other", closest / 1_000.0);
}

// ---------------------------------------------------------------------------
// Terrain
// ---------------------------------------------------------------------------

#[test]
fn every_route_vertex_has_terrain_under_it() {
    for (i, p) in route().vertices().iter().enumerate() {
        assert!(world().terrain.height_mm_at(*p).is_some(), "vertex {i} at {p:?} has no terrain");
    }
}

#[test]
fn chunk_seams_agree_and_stored_heights_stay_in_the_pack_range() {
    let t = &world().terrain;
    t.verify_seams().expect("shared edge samples agree");
    let spec = t.spec();
    let (mut lo, mut hi) = (i16::MAX, i16::MIN);
    for ix in t.chunk_ids() {
        let chunk = t.chunk(ix).unwrap();
        assert_eq!(chunk.heights_q.len(), 65 * 65);
        lo = lo.min(*chunk.heights_q.iter().min().unwrap());
        hi = hi.max(*chunk.heights_q.iter().max().unwrap());
    }
    eprintln!(
        "stored heights {} .. {} m in {} chunks",
        spec.q_to_mm(lo) as f64 / 1e3,
        spec.q_to_mm(hi) as f64 / 1e3,
        t.chunk_count()
    );
    assert!(spec.q_to_mm(lo) >= spec.z_min_mm && spec.q_to_mm(hi) <= spec.z_max_mm);
    // The base is roughly 80-260 m; only Mast Hill rises above that.
    assert!(spec.q_to_mm(lo) >= 80_000, "lowest ground is {} mm", spec.q_to_mm(lo));
    assert!(spec.q_to_mm(hi) <= 400_000);
}

#[test]
fn terrain_is_rolling_hills_with_a_flat_built_up_area_at_millbrook() {
    let r = route();
    let t = &world().terrain;
    // Relief (highest minus lowest stored sample) within 300 m of a stretch of road.
    let relief = |from_km: i64, to_km: i64| {
        let (mut lo, mut hi) = (i64::MAX, i64::MIN);
        let mut c = from_km * 1_000;
        while c <= to_km * 1_000 {
            let p = r.point_at(c * M_UM);
            let s = t.spec().sample_nearest(p);
            for dj in -19..=19 {
                for di in -19..=19 {
                    if let Some(h) = t.height_mm(SampleIx::new(s.i + di, s.j + dj)) {
                        lo = lo.min(h);
                        hi = hi.max(h);
                    }
                }
            }
            c += 250;
        }
        (hi - lo) as f64 / 1e3
    };
    let millbrook = relief(60, 63);
    let elsewhere: Vec<f64> =
        [(5, 8), (15, 18), (20, 23), (30, 33), (50, 53), (66, 69)].iter().map(|&(a, b)| relief(a, b)).collect();
    eprintln!("relief within 300 m of the road: Millbrook 60-63 km {millbrook:.1} m; elsewhere {elsewhere:?}");
    assert!(millbrook <= 8.0, "Millbrook is flat: {millbrook} m of relief");
    assert!(elsewhere.iter().all(|&e| e >= 25.0 && e >= 3.0 * millbrook), "rolling hills elsewhere: {elsewhere:?}");
}

#[test]
fn the_road_descends_into_a_river_valley_at_river_bridge() {
    let r = route();
    let ground = |km: f64| world().ground_z_mm(r.point_at((km * 1e3) as i64 * M_UM)).unwrap() as f64 / 1e3;
    let bridge = ground(24.6);
    let before = ground(23.6);
    let after = ground(25.6);
    eprintln!("road height: 23.6 km {before:.1} m, River Bridge {bridge:.1} m, 25.6 km {after:.1} m");
    assert!(before - bridge >= 8.0 && after - bridge >= 8.0, "the bridge lies in a valley");
}

#[test]
fn chunks_exist_exactly_where_the_road_is_within_1_6_km() {
    let r = route();
    let t = &world().terrain;
    let size = t.spec().chunk_size_mm();
    let radius = ridge_road::TERRAIN_RADIUS_MM as f64;

    // Exact distance from a closed rectangle to a segment.
    fn point_rect(px: f64, py: f64, rect: (f64, f64, f64, f64)) -> f64 {
        let dx = (rect.0 - px).max(0.0).max(px - rect.2);
        let dy = (rect.1 - py).max(0.0).max(py - rect.3);
        dx.hypot(dy)
    }
    fn point_segment(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let tt = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - a.0 - tt * dx).hypot(py - a.1 - tt * dy)
    }
    fn crosses(a: (f64, f64), b: (f64, f64), rect: (f64, f64, f64, f64)) -> bool {
        // Liang-Barsky clipping.
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (p, q) in [
            (-(b.0 - a.0), a.0 - rect.0),
            (b.0 - a.0, rect.2 - a.0),
            (-(b.1 - a.1), a.1 - rect.1),
            (b.1 - a.1, rect.3 - a.1),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return false;
                }
            } else {
                let u = q / p;
                if p < 0.0 {
                    t0 = t0.max(u);
                } else {
                    t1 = t1.min(u);
                }
            }
        }
        t0 <= t1
    }
    let distance_to_route = |rect: (f64, f64, f64, f64)| {
        let mut best = f64::MAX;
        for w in r.vertices().windows(2) {
            let (a, b) = ((w[0].x_mm as f64, w[0].y_mm as f64), (w[1].x_mm as f64, w[1].y_mm as f64));
            // Skip edges whose bounding box is clearly too far away.
            if a.0.min(b.0) - radius - 2.0 > rect.2 || a.0.max(b.0) + radius + 2.0 < rect.0 {
                continue;
            }
            if a.1.min(b.1) - radius - 2.0 > rect.3 || a.1.max(b.1) + radius + 2.0 < rect.1 {
                continue;
            }
            let d = if crosses(a, b, rect) {
                0.0
            } else {
                [point_rect(a.0, a.1, rect), point_rect(b.0, b.1, rect)]
                    .into_iter()
                    .chain(
                        [(rect.0, rect.1), (rect.2, rect.1), (rect.0, rect.3), (rect.2, rect.3)]
                            .map(|(x, y)| point_segment(x, y, a, b)),
                    )
                    .fold(f64::MAX, f64::min)
            };
            best = best.min(d);
        }
        best
    };

    let (mut wanted, mut present) = (0, 0);
    for cy in -3..=30i32 {
        for cx in -3..=60i32 {
            let ix = ChunkIx::new(cx, cy);
            let rect_i = t.spec().chunk_rect(ix);
            let rect = (rect_i.min.x_mm as f64, rect_i.min.y_mm as f64, rect_i.max.x_mm as f64, rect_i.max.y_mm as f64);
            let d = distance_to_route(rect);
            let should_exist = d <= radius;
            wanted += usize::from(should_exist);
            present += usize::from(t.has_chunk(ix));
            assert_eq!(
                t.has_chunk(ix),
                should_exist,
                "chunk {} is {d:.0} mm from the road (limit {radius})",
                ix.file_stem()
            );
        }
    }
    assert_eq!(wanted, present);
    assert_eq!(present, t.chunk_count(), "no chunk lies outside the searched index range");
    assert_eq!(size, 1_024_000);
    eprintln!("{present} chunks of 1.024 km cover everything within 1.6 km of the road");
}

#[test]
fn centreline_never_steps_more_than_2_m_between_adjacent_samples() {
    let r = route();
    let t = &world().terrain;
    let mut prev = t.height_mm_at(r.point_at(0)).unwrap();
    let (mut worst, mut at) = (0i64, 0i64);
    let mut c = 16 * M_UM;
    while c <= r.length_um() {
        let h = t.height_mm_at(r.point_at(c)).expect("the road is on terrain");
        if (h - prev).abs() > worst {
            worst = (h - prev).abs();
            at = c;
        }
        prev = h;
        c += 16 * M_UM;
    }
    eprintln!("largest height step between centreline points 16 m apart: {worst} mm at {} m", at / M_UM);
    assert!(worst <= 2_000, "a {worst} mm step at {} m", at / M_UM);
    // The same holds at every vertex.
    let v = r.vertices();
    for w in v.windows(2) {
        let (a, b) = (t.height_mm_at(w[0]).unwrap(), t.height_mm_at(w[1]).unwrap());
        let len = dist_mm(w[0], w[1]);
        assert!(
            (a - b).abs() as f64 <= 2_000.0 * (len / 16_000.0).max(1.0),
            "vertex step {} mm over {len} mm",
            (a - b).abs()
        );
    }
}

// ---------------------------------------------------------------------------
// Valley Yard orientation fixture (checked before any visual detail)
// ---------------------------------------------------------------------------

struct Landmark {
    id: &'static str,
    sample: SampleIx,
    x_mm: i64,
    y_mm: i64,
    height_q: i16,
    height_mm: i64,
}

fn fixture_landmark(id: &'static str) -> Landmark {
    let f = fixture();
    let rec = f["landmarks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == id)
        .unwrap_or_else(|| panic!("fixture lacks {id}"));
    Landmark {
        id,
        sample: SampleIx::new(rec["sample"]["i"].as_i64().unwrap(), rec["sample"]["j"].as_i64().unwrap()),
        x_mm: rec["x_mm"].as_i64().unwrap(),
        y_mm: rec["y_mm"].as_i64().unwrap(),
        height_q: i16::try_from(rec["height_q"].as_i64().unwrap()).unwrap(),
        height_mm: rec["height_mm"].as_i64().unwrap(),
    }
}

#[test]
fn landmark_elevations_equal_the_fixture_and_the_stored_terrain_exactly() {
    let w = world();
    let f = fixture();
    assert_eq!(f["z_quantum_mm"], w.terrain.spec().z_quantum_mm);
    assert_eq!(f["cell_mm"], w.terrain.spec().cell_mm);
    assert_eq!(f["exercise_id"], ridge_road::EXERCISE_ID);
    assert_eq!(f["landmarks"].as_array().unwrap().len(), 3);
    for id in [ridge_road::MAST_HILL_SUMMIT, ridge_road::LOW_FORD, ridge_road::YARD_GATE] {
        let lm = fixture_landmark(id);
        let world_lm = &w.landmarks[&landmark_id(id)];
        assert_eq!(world_lm.sample, lm.sample, "{id}: fixture and pack disagree on the sample node");
        let pos = w.terrain.spec().sample_pos(lm.sample);
        assert_eq!((pos.x_mm, pos.y_mm), (lm.x_mm, lm.y_mm), "{id}: position");
        // Equal, not merely close: a landmark sits on a sample node, so its elevation is a stored value.
        assert_eq!(w.terrain.height_q(lm.sample), Some(lm.height_q), "{id}: stored quanta");
        assert_eq!(w.terrain.height_mm(lm.sample), Some(lm.height_mm), "{id}: Terrain::height_mm");
        assert_eq!(lm.height_mm, lm.height_q as i64 * 100);
        assert_eq!(w.landmark_pos(&landmark_id(id)).unwrap().z_mm, lm.height_mm, "{id}: World::landmark_pos");
        assert_eq!(w.terrain.height_mm_at(pos), Some(lm.height_mm), "{id}: interpolation on a node is exact");
        eprintln!(
            "{id}: sample ({}, {}) at ({}, {}) mm, {} quanta = {} mm",
            lm.sample.i, lm.sample.j, lm.x_mm, lm.y_mm, lm.height_q, lm.height_mm
        );
    }
    assert_eq!(world().landmarks[&landmark_id("yard-gate")].name, "Valley Yard gate");
    assert_eq!(world().landmarks[&landmark_id("mast-hill-summit")].name, "Mast Hill summit");
    assert_eq!(world().landmarks[&landmark_id("low-ford")].name, "Low Ford");
}

#[test]
fn the_yard_gate_is_the_sample_nearest_the_valley_yard_stop() {
    let w = world();
    let stop = w.stop_pos(&stop_id(ridge_road::VALLEY_YARD_STOP)).unwrap();
    let gate = &w.landmarks[&landmark_id(ridge_road::YARD_GATE)];
    assert_eq!(gate.sample, w.terrain.spec().sample_nearest(stop.xy()));
    let f = fixture();
    assert_eq!(f["valley_yard_stop"]["x_mm"], stop.x_mm);
    assert_eq!(f["valley_yard_stop"]["y_mm"], stop.y_mm);
    assert_eq!(f["valley_yard_stop"]["ground_z_mm"], stop.z_mm);
    assert_eq!(f["valley_yard_stop"]["chainage_um"], 41_500_000_000i64);
}

#[test]
fn mast_hill_summit_is_north_east_of_the_gate_and_low_ford_south_west() {
    let (summit, ford, gate) =
        (fixture_landmark("mast-hill-summit"), fixture_landmark("low-ford"), fixture_landmark("yard-gate"));
    assert!(summit.x_mm > gate.x_mm && summit.y_mm > gate.y_mm, "the summit is north-east of the gate");
    assert!(ford.x_mm < gate.x_mm && ford.y_mm < gate.y_mm, "the ford is south-west of the gate");
    assert!(summit.height_mm > gate.height_mm && gate.height_mm > ford.height_mm, "summit > gate > ford in height");
    // The fixture states the same relations explicitly.
    let f = fixture();
    let by_id = |id: &str| [&summit, &ford, &gate].into_iter().find(|l| l.id == id).unwrap();
    let cmp = |s: &str, a: i64, b: i64| match s {
        "greater" => a > b,
        "less" => a < b,
        other => panic!("unknown relation {other}"),
    };
    let relations = f["expected_relations"].as_array().unwrap();
    assert_eq!(relations.len(), 2);
    for rel in relations {
        let (a, b) = (by_id(rel["a"].as_str().unwrap()), by_id(rel["b"].as_str().unwrap()));
        assert!(cmp(rel["x"].as_str().unwrap(), a.x_mm, b.x_mm), "{rel}");
        assert!(cmp(rel["y"].as_str().unwrap(), a.y_mm, b.y_mm), "{rel}");
        assert!(cmp(rel["height"].as_str().unwrap(), a.height_mm, b.height_mm), "{rel}");
    }
}

#[test]
fn the_summit_is_the_highest_sample_within_600_m_and_the_ford_the_lowest_within_1_5_km() {
    let t = &world().terrain;
    let cell = t.spec().cell_mm;
    let (summit, ford, gate) =
        (fixture_landmark("mast-hill-summit"), fixture_landmark("low-ford"), fixture_landmark("yard-gate"));
    let disc = |centre: SampleIx, radius_mm: i64| {
        let reach = radius_mm / cell + 1;
        let mut out = Vec::new();
        for dj in -reach..=reach {
            for di in -reach..=reach {
                if (di * di + dj * dj) * cell * cell <= radius_mm * radius_mm {
                    out.push(
                        t.height_q(SampleIx::new(centre.i + di, centre.j + dj)).expect("the disc is on loaded terrain"),
                    );
                }
            }
        }
        out
    };
    let around_summit = disc(summit.sample, 600_000);
    assert_eq!(around_summit.iter().max(), Some(&summit.height_q), "the summit is the highest sample within 600 m");
    let ties = around_summit.iter().filter(|&&q| q == summit.height_q).count();
    let around_gate = disc(gate.sample, 1_500_000);
    assert_eq!(
        around_gate.iter().min(),
        Some(&ford.height_q),
        "the ford is the lowest sample within 1.5 km of the gate"
    );
    let ford_ties = around_gate.iter().filter(|&&q| q == ford.height_q).count();
    // The ford is also within 1.5 km of the gate, in the south-west.
    let (dx, dy) = (ford.x_mm - gate.x_mm, ford.y_mm - gate.y_mm);
    assert!(((dx * dx + dy * dy) as f64).sqrt() <= 1_500_000.0);
    eprintln!("summit: {ties} sample(s) at the maximum within 600 m; ford: {ford_ties} at the minimum within 1.5 km");
    assert_eq!((ties, ford_ties), (1, 1), "unique extremes");
}

#[test]
fn the_summit_stands_about_190_m_above_the_valley_floor_at_the_gate() {
    let (summit, ford, gate) =
        (fixture_landmark("mast-hill-summit"), fixture_landmark("low-ford"), fixture_landmark("yard-gate"));
    let relief = summit.height_mm - gate.height_mm;
    eprintln!(
        "summit {} m, gate {} m, ford {} m: relief above the gate {} m, ford {} m below it",
        summit.height_mm as f64 / 1e3,
        gate.height_mm as f64 / 1e3,
        ford.height_mm as f64 / 1e3,
        relief as f64 / 1e3,
        (gate.height_mm - ford.height_mm) as f64 / 1e3
    );
    assert!((180_000..=200_000).contains(&relief), "summit is {relief} mm above the gate");
    assert!(gate.height_mm - ford.height_mm >= 10_000, "the ford is a clearly lower valley");
}

#[test]
fn mast_hill_is_asymmetric_steep_to_the_west_and_gentle_to_the_east() {
    // Measured along the terrain row through the summit: the horizontal distance from the summit to the first
    // sample 100 m lower, walking west and walking east.
    let t = &world().terrain;
    let summit = fixture_landmark("mast-hill-summit");
    let walk = |dir: i64| {
        let mut s = summit.sample;
        loop {
            s = SampleIx::new(s.i + dir, s.j);
            let h = t.height_mm(s).expect("the walk stays on loaded terrain");
            if h <= summit.height_mm - 100_000 {
                return (s.i - summit.sample.i).abs() * t.spec().cell_mm;
            }
        }
    };
    let (west, east) = (walk(-1), walk(1));
    eprintln!(
        "Mast Hill: a 100 m drop takes {west} mm west of the summit and {east} mm east of it (ratio {:.2})",
        east as f64 / west as f64
    );
    assert!(
        east * 10 >= west * 18,
        "the east back slope ({east} mm) is not clearly gentler than the west face ({west} mm)"
    );
    // The fixture records the same measurement.
    let f = fixture();
    assert_eq!(f["mast_hill_asymmetry"]["drop_mm"], 100_000);
    assert_eq!(f["mast_hill_asymmetry"]["west_distance_mm"], west);
    assert_eq!(f["mast_hill_asymmetry"]["east_distance_mm"], east);
}

#[test]
fn the_valley_yard_area_straddles_two_chunks_so_one_brush_edit_touches_both() {
    let w = world();
    let spec = *w.terrain.spec();
    let stop = w.stop_pos(&stop_id(ridge_road::VALLEY_YARD_STOP)).unwrap();
    let mut chunks = BTreeSet::new();
    chunks.insert(spec.chunk_of_point(stop.xy()));
    for id in [ridge_road::VY_TOWER, ridge_road::VY_VACANT_HOUSE, ridge_road::VY_DEPOT, ridge_road::VY_BARRIER] {
        chunks.insert(spec.chunk_of_point(w.entities[&entity_id(id)].pos));
    }
    let pair: Vec<ChunkIx> = chunks.into_iter().collect();
    assert_eq!(pair.len(), 2, "the Valley Yard area spans exactly two chunks: {pair:?}");
    assert_eq!((pair[0].cy, pair[1].cx - pair[0].cx), (pair[1].cy, 1), "they are east-west neighbours");

    let f = fixture();
    let listed: Vec<ChunkIx> = f["straddled_chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| ChunkIx::new(c["cx"].as_i64().unwrap() as i32, c["cy"].as_i64().unwrap() as i32))
        .collect();
    assert_eq!(listed, pair, "the fixture names the same two chunks");
    assert_eq!(f["chunk_boundary"]["position_mm"], spec.chunk_rect(pair[1]).min.x_mm);
    eprintln!("Valley Yard straddles chunks {} and {}", pair[0].file_stem(), pair[1].file_stem());

    // Perform the brush: raise every sample within the fixture's radius of the gate by 1 m.
    let radius = f["brush_example"]["radius_mm"].as_i64().unwrap();
    let gate = fixture_landmark("yard-gate").sample;
    let mut edited = w.terrain.clone();
    let before: BTreeMap<ChunkIx, String> = edited.chunk_ids().map(|c| (c, edited.chunk_hash(c).unwrap())).collect();
    let reach = radius / spec.cell_mm + 1;
    let mut touched = 0;
    for dj in -reach..=reach {
        for di in -reach..=reach {
            if (di * di + dj * dj) * spec.cell_mm * spec.cell_mm <= radius * radius {
                let s = SampleIx::new(gate.i + di, gate.j + dj);
                let q = edited.height_q(s).unwrap();
                edited.set_height_q(s, q + 10).unwrap();
                touched += 1;
            }
        }
    }
    edited.verify_seams().expect("a brush edit keeps shared edge samples equal");
    let changed: Vec<ChunkIx> = edited.chunk_ids().filter(|c| edited.chunk_hash(*c).unwrap() != before[c]).collect();
    eprintln!("a {} m brush at the gate edits {touched} samples and changes chunks {changed:?}", radius / 1_000);
    assert_eq!(changed, pair, "exactly the two straddled chunks change");
}

#[test]
fn the_orientation_fixture_documents_every_field() {
    let f = fixture();
    let doc = f["_doc"].as_str().expect("a top-level _doc string");
    assert!(doc.len() > 500);
    let object = f.as_object().unwrap();
    assert_eq!(object.keys().next().map(String::as_str), Some("_doc"), "_doc comes first");
    for key in object.keys().filter(|k| *k != "_doc") {
        assert!(doc.contains(key.as_str()), "_doc does not mention '{key}'");
    }
    for key in
        ["sample", "x_mm", "y_mm", "height_q", "height_mm", "chainage_um", "ground_z_mm", "east_over_west_permille"]
    {
        assert!(doc.contains(key), "_doc does not explain '{key}'");
    }
    let text = std::fs::read_to_string(fixture_path()).unwrap();
    assert!(text.ends_with("}\n") && text.starts_with("{\n  \"_doc\""), "pretty JSON, two-space indent");
}

// ---------------------------------------------------------------------------
// Objects
// ---------------------------------------------------------------------------

#[test]
fn every_object_is_valid_on_generated_terrain_and_at_least_8_m_from_the_road() {
    let w = world();
    let r = route();
    let (mut closest, mut closest_id) = (f64::MAX, String::new());
    for e in w.entities.values() {
        e.validate().unwrap_or_else(|err| panic!("{}: {err}", e.id));
        assert!(w.terrain.height_mm_at(e.pos).is_some(), "{} is not on generated terrain", e.id);
        let d = distance_to_route_mm(r, e.pos);
        assert!(d >= 8_000.0, "{} is only {d:.0} mm from the road", e.id);
        let clear = d - e.bounding_radius_mm() as f64;
        assert!(clear >= 8_000.0, "{}: its footprint comes within {clear:.0} mm of the road", e.id);
        if clear < closest {
            closest = clear;
            closest_id = e.id.to_string();
        }
    }
    eprintln!(
        "{} objects; the closest footprint to the road is {closest_id} at {:.1} m",
        w.entities.len(),
        closest / 1e3
    );
}

#[test]
fn valley_yard_has_the_tower_vacant_house_depot_and_barrier_the_brief_names() {
    use gor_core::entity::{EntityKind, EntityStatus, Shape};
    let w = world();
    let stop = w.stop_pos(&stop_id("valley-yard")).unwrap().xy();
    let get = |id: &str| w.entities.get(&entity_id(id)).unwrap_or_else(|| panic!("missing {id}"));

    let tower = get("vy-tower");
    assert_eq!((tower.kind, tower.status), (EntityKind::UtilityTower, EntityStatus::Standing));
    assert!(matches!(tower.shape, Shape::Mast { height_mm: 30_000, .. }), "a 30 m mast");

    let house = get("vy-vacant-house");
    assert_eq!(
        (house.kind, house.status, house.name.as_str()),
        (EntityKind::Building, EntityStatus::Intact, "Vacant house")
    );
    assert!(matches!(house.shape, Shape::Box { length_mm: 10_000, width_mm: 8_000, height_mm: 6_000 }));

    assert_eq!(get("vy-depot").kind, EntityKind::Depot);
    let barrier = get("vy-barrier");
    assert_eq!((barrier.kind, barrier.status), (EntityKind::Barrier, EntityStatus::Intact));

    for id in ["vy-tower", "vy-vacant-house", "vy-depot", "vy-barrier"] {
        let d = dist_mm(get(id).pos, stop);
        assert!(d <= 120_000.0, "{id} is {d:.0} mm from the stop");
    }
    // The fixture records where the tower and the house (the objects the "After storm" revision edits) stand.
    let f = fixture();
    let records = f["entities"].as_array().unwrap();
    for (id, e) in [("vy-tower", tower), ("vy-vacant-house", house)] {
        let rec = records.iter().find(|r| r["id"] == id).unwrap_or_else(|| panic!("fixture lacks {id}"));
        assert_eq!((rec["x_mm"].as_i64(), rec["y_mm"].as_i64()), (Some(e.pos.x_mm), Some(e.pos.y_mm)), "{id}");
    }
}

#[test]
fn power_line_towers_stand_every_400_m_along_30_to_50_km() {
    use gor_core::entity::{EntityKind, EntityStatus, Shape};
    let r = route();
    let towers: Vec<_> = world().entities.values().filter(|e| e.id.as_str().starts_with("pl-tower-")).collect();
    assert_eq!(towers.len(), 51);
    for (k, e) in towers.iter().enumerate() {
        assert_eq!(e.id.as_str(), format!("pl-tower-{:03}", k + 1));
        assert_eq!((e.kind, e.status), (EntityKind::UtilityTower, EntityStatus::Standing));
        assert!(matches!(e.shape, Shape::Mast { .. }));
        let chainage = r.nearest_chainage_um(e.pos);
        let want = (30_000 + 400 * k as i64) * M_UM;
        assert!(
            (chainage - want).abs() <= 1_000 * 1_000,
            "{}: abreast of {} m, expected {} m",
            e.id,
            chainage / M_UM,
            want / M_UM
        );
    }
}

#[test]
fn millbrook_west_depot_and_east_terminal_have_their_buildings() {
    use gor_core::entity::EntityKind;
    let r = route();
    let w = world();
    let mb: Vec<_> = w.entities.values().filter(|e| e.id.as_str().starts_with("mb-bldg-")).collect();
    assert_eq!(mb.len(), 25, "about 25 Millbrook buildings");
    for e in &mb {
        assert_eq!(e.kind, EntityKind::Building);
        let c = r.nearest_chainage_um(e.pos) / M_UM;
        assert!((59_000..=64_000).contains(&c), "{} is abreast of {c} m", e.id);
    }
    for (prefix, km) in [("wd", 3_200), ("et", 78_500)] {
        let group: Vec<_> = w.entities.values().filter(|e| e.id.as_str().starts_with(&format!("{prefix}-"))).collect();
        assert!(group.iter().any(|e| e.kind == EntityKind::Depot), "{prefix}: a depot");
        assert!(group.iter().filter(|e| e.kind == EntityKind::Building).count() >= 2, "{prefix}: buildings");
        for e in group {
            let c = r.nearest_chainage_um(e.pos) / M_UM;
            assert!((c - km).abs() <= 400, "{} is abreast of {c} m, expected near {km} m", e.id);
        }
    }
}

// ---------------------------------------------------------------------------
// Air path
// ---------------------------------------------------------------------------

#[test]
fn the_valley_yard_loop_is_a_closed_3_to_4_km_circuit_over_the_stop_and_near_the_summit() {
    let w = world();
    let path = &w.air_paths[&AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH).unwrap()];
    assert_eq!(path.name(), "Valley Yard inspection loop");
    assert!(path.is_closed());
    let wps = path.waypoints();
    assert!((5..=7).contains(&wps.len()), "{} waypoints", wps.len());

    // A loop of 3-4 km: the horizontal length of one lap.
    let n = wps.len();
    let lap_mm: f64 = (0..n).map(|k| dist_mm(wps[k].pos.xy(), wps[(k + 1) % n].pos.xy())).sum();
    eprintln!(
        "loop: {n} waypoints, horizontal lap {:.2} km, 3D lap {:.2} km",
        lap_mm / 1e6,
        path.length_um() as f64 / 1e9
    );
    assert!((3_000_000.0..=4_000_000.0).contains(&lap_mm));

    // Exactly one waypoint inspects Valley Yard: over the stop, three ticks.
    let stop = w.stop_pos(&stop_id("valley-yard")).unwrap();
    let with_stop: Vec<_> = wps.iter().filter(|wp| wp.stop_id.is_some()).collect();
    assert_eq!(with_stop.len(), 1);
    assert_eq!(with_stop[0].stop_id.as_ref().unwrap().as_str(), "valley-yard");
    assert_eq!(with_stop[0].dwell_ticks, 3);
    assert!(dist_mm(with_stop[0].pos.xy(), stop.xy()) <= 1.0, "the waypoint is over the stop");

    // One waypoint is near the summit and has no stop.
    let summit = w.landmark_pos(&landmark_id("mast-hill-summit")).unwrap();
    let near_summit: Vec<_> = wps.iter().filter(|wp| dist_mm(wp.pos.xy(), summit.xy()) <= 250_000.0).collect();
    assert_eq!(near_summit.len(), 1);
    assert!(near_summit[0].stop_id.is_none() && near_summit[0].dwell_ticks == 0);
    // Absolute heights: flown above both the stop and the summit.
    assert!(near_summit[0].pos.z_mm > summit.z_mm && with_stop[0].pos.z_mm > stop.z_mm);
    // The loop goes around Valley Yard: every waypoint is within 1.5 km of the stop.
    assert!(wps.iter().all(|wp| dist_mm(wp.pos.xy(), stop.xy()) <= 1_500_000.0));
}

#[test]
fn the_valley_yard_loop_clears_the_terrain_by_at_least_40_m_on_every_leg() {
    let w = world();
    let path = &w.air_paths[&AirPathId::new(ridge_road::VALLEY_YARD_AIR_PATH).unwrap()];
    let mut worst = i64::MAX;
    let mut progress = 0;
    let mut samples = 0;
    while progress <= path.length_um() {
        let p = path.point_at(progress);
        let ground = w.terrain.height_mm_at(p.xy()).expect("the loop lies on generated terrain");
        worst = worst.min(p.z_mm - ground);
        samples += 1;
        progress += 16 * M_UM;
    }
    for wp in path.waypoints() {
        worst = worst.min(wp.pos.z_mm - w.terrain.height_mm_at(wp.pos.xy()).unwrap());
    }
    eprintln!("air path clearance over {samples} samples (every 16 m): minimum {} m", worst as f64 / 1e3);
    assert!(worst >= 40_000, "the loop comes within {worst} mm of the ground");
}

// ---------------------------------------------------------------------------
// Loader happy path and pinned hashes
// ---------------------------------------------------------------------------

/// Content hash of the committed pack (the manifest's asset list).
const CONTENT_HASH: &str = "48dc48ff35f561aae151bfbbd48e19f09f9ecf21558c62fce870964862c39fe1";
/// `World::state_hash` of the baseline.
const STATE_HASH: &str = "a4bf6fe1a4d334ada79f77bc84a06775e0eb0846965f538f3ac1a29fbd2cfeaf";

#[test]
fn open_and_load_world_succeed_and_the_baseline_state_hash_is_pinned() {
    let p = pack();
    p.verify().expect("the committed pack verifies");
    let w = p.load_world().expect("the committed pack loads");
    assert_eq!(w.exercise.exercise_id.as_str(), "ridge-road");
    assert_eq!(w.exercise.revision_id, None, "a freshly opened pack is the baseline");
    assert_eq!(w.exercise.base_hash, p.manifest().content_hash);
    assert_eq!(w.title, "Ridge Road");
    assert_eq!(w.kind, gor_core::world::ExerciseKind::Authored);
    assert_eq!(w.terrain.chunk_count(), p.manifest().chunks.len());
    assert_eq!((w.routes.len(), w.air_paths.len(), w.stops.len(), w.landmarks.len()), (1, 1, 8, 3));
    w.validate().unwrap();

    let hash = w.state_hash();
    eprintln!("content hash {}\nstate hash   {hash}", p.manifest().content_hash);
    assert_eq!(hash, world().state_hash(), "loading twice gives the same state");
    assert_eq!(p.manifest().content_hash, CONTENT_HASH, "the pack's content hash changed");
    assert_eq!(hash, STATE_HASH, "the baseline state hash changed");
}

#[test]
fn opening_verifying_and_loading_never_modify_the_installed_pack() {
    let before = hash_tree(&pack_dir());
    let p = gor_exercise::ExercisePack::open(&pack_dir()).unwrap();
    p.verify().unwrap();
    p.load_world().unwrap();
    let _ = gor_exercise::list_exercises(&exercises_dir());
    assert_eq!(hash_tree(&pack_dir()), before);
}
