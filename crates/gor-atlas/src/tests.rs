//! Tests against the synthetic fixture pack (see [`crate::fixture`]).

use crate::fixture::{self, FIXTURE_DEM_NOTICE, FIXTURE_NE_CREDIT};
use crate::*;
use gor_core::canon::sha256_hex;
use gor_core::pack::{PackError, reinstall_remedy};
use std::collections::BTreeMap;
use std::path::Path;

fn fixture_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fixture::write_fixture_pack(dir.path()).unwrap();
    dir
}

/// SHA-256 of every file in a flat directory.
fn snapshot(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), sha256_hex(&std::fs::read(e.path()).unwrap()))
        })
        .collect()
}

/// A copy of the fixture, altered by `edit`, and the original's snapshot.
fn altered_copy(edit: impl FnOnce(&Path)) -> (tempfile::TempDir, tempfile::TempDir, BTreeMap<String, String>) {
    let original = fixture_dir();
    let before = snapshot(original.path());
    let copy = tempfile::tempdir().unwrap();
    fixture::copy_pack(original.path(), copy.path()).unwrap();
    edit(copy.path());
    (original, copy, before)
}

fn ll(lon: f64, lat: f64) -> LonLat {
    LonLat::new(lon, lat)
}

fn remedy() -> String {
    reinstall_remedy(DEFAULT_PACK_DIR)
}

// ---------------------------------------------------------------------------
// Opening and accessors
// ---------------------------------------------------------------------------

#[test]
fn fixture_opens_and_the_manifest_is_mirrored() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    assert_eq!(pack.root(), dir.path());
    let m = pack.manifest();
    assert_eq!(m.schema_version, ATLAS_SCHEMA_VERSION);
    assert_eq!(m.pack_type, "atlas");
    assert_eq!(m.pack_id, fixture::FIXTURE_PACK_ID);
    assert_eq!(m.pack_version, "2026.11.28");
    assert_eq!(m.retrieved, "2026-11-28");
    assert_eq!(m.projection.kind, "equirectangular");
    assert_eq!(m.projection.standard_parallel_deg, 47.0);
    assert_eq!(m.bounds, Bounds { west_deg: 20.0, east_deg: 32.0, south_deg: 44.0, north_deg: 50.0 });
    assert_eq!(m.relief.cols, 12);
    assert_eq!(m.relief.mask_bits.len(), 2);
    assert_eq!(m.relief.tiles_missing, vec!["N49_00_E031_00".to_string()]);
    assert_eq!(m.layers.len(), 6);
    assert_eq!(m.layer("countries_pol").unwrap().variant.as_deref(), Some("pol"));
    assert_eq!(m.layer("rivers").unwrap().geometry, Geometry::Line);
    let dem = m.source("copernicus-dem-glo90").unwrap();
    assert_eq!(dem.doi.as_deref(), Some("10.5270/ESA-c5d3d65"));
    assert_eq!(dem.extra.get("extra_note"), Some(&serde_json::json!("kept")));
    assert_eq!(m.inputs[0].sha256.as_deref(), Some("00"));
    assert_eq!(m.inputs[1].etag.as_deref(), Some("abc"));
    assert_eq!(m.assets.len(), 9);
    assert_eq!(pack.label().pack_id, fixture::FIXTURE_PACK_ID);
    assert!(pack.attribution_text().unwrap().contains("Synthetic test atlas"));
}

#[test]
fn layers_variants_and_features() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    assert_eq!(pack.default_variant(), "ukr");
    let variants = pack.variants();
    assert_eq!(variants.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["defacto", "pol", "ukr"]);
    assert!(variants.iter().all(|(_, s)| !s.is_empty()));
    for v in ["ukr", "pol", "defacto"] {
        let layer = pack.countries(v).unwrap();
        assert_eq!(layer.id, format!("countries_{v}"));
        assert_eq!(layer.features.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["AAA", "EEE", "BBB", "CCC"]);
    }
    assert!(pack.countries("xyz").is_none());

    let proj = *pack.projection();
    let deg2 = proj.km_per_deg_lon * proj.km_per_deg_lat;
    let ukr = pack.countries("ukr").unwrap();
    let aaa = ukr.feature("AAA").unwrap();
    assert_eq!(aaa.name, "Aaaland");
    assert_eq!(aaa.props.get("iso_a3").map(String::as_str), Some("AAA"));
    assert_eq!(aaa.polygons.len(), 1);
    assert_eq!(aaa.polygons[0].len(), 2, "outer ring and one hole");
    assert_eq!(aaa.polygons[0][1][0], ll(22.0, 46.0));
    assert_eq!(aaa.bbox, (ll(20.0, 44.0), ll(26.0, 50.0)));
    assert_eq!(aaa.outline_km.len(), 2);
    assert_eq!(aaa.outline_km[0].len(), 5, "outlines stay closed");
    assert_eq!(aaa.outline_km[0][0], proj.project(ll(20.0, 44.0)));
    // The hole is left open: 36 − 1 square degrees.
    assert!((aaa.mesh.area_km2() - 35.0 * deg2).abs() < 1e-6 * deg2, "{}", aaa.mesh.area_km2() / deg2);
    assert!(aaa.mesh.indices.iter().all(|&i| (i as usize) < aaa.mesh.vertices_km.len()));
    assert!(aaa.contains(aaa.label_anchor));
    let bbb = ukr.feature("BBB").unwrap();
    assert_eq!(bbb.polygons.len(), 2);
    assert!((bbb.mesh.area_km2() - 32.0 * deg2).abs() < 1e-6 * deg2);
    // Anchored in the larger polygon, not the peninsula.
    assert!(bbb.label_anchor.lat > 45.0, "{:?}", bbb.label_anchor);
    for layer in [ukr, pack.countries("defacto").unwrap(), pack.lakes()] {
        for f in &layer.features {
            assert!(f.contains(f.label_anchor), "{} anchor {:?}", f.id, f.label_anchor);
            assert!(f.mesh.triangle_count() > 0, "{}", f.id);
        }
    }

    let lake = &pack.lakes().features[0];
    assert_eq!((lake.id.as_str(), lake.name.as_str()), ("L1", "Test Lake"));
    assert!((lake.mesh.area_km2() - deg2).abs() < 1e-6 * deg2);

    let river = &pack.rivers().features[0];
    assert_eq!(river.name, "Test River");
    assert_eq!(river.lines, vec![vec![ll(21.0, 49.5), ll(23.0, 48.5), ll(25.0, 47.5), ll(27.0, 46.0)]]);
    assert_eq!(river.lines_km[0][3], proj.project(ll(27.0, 46.0)));

    let places = &pack.places().features;
    assert_eq!(places.len(), 3);
    let alpha = pack.places().feature("P1").unwrap();
    assert_eq!(alpha.name, "Alpha City");
    assert_eq!(alpha.at, ll(21.0, 45.0));
    assert_eq!(alpha.at_km, proj.project(ll(21.0, 45.0)));
    assert_eq!((alpha.rank, alpha.capital, alpha.regional_capital, alpha.pop_max), (2, true, false, 1_000_000));
    assert_eq!(alpha.props.get("adm0name").map(String::as_str), Some("Aaaland"));
    // The source flags regional capitals with capital = "1" too.
    let beta = pack.places().feature("P2").unwrap();
    assert_eq!(beta.props.get("capital").map(String::as_str), Some("1"));
    assert_eq!((beta.capital, beta.regional_capital), (false, true));
    let gamma = pack.places().feature("P3").unwrap();
    assert_eq!((gamma.rank, gamma.capital, gamma.regional_capital, gamma.pop_max), (8, false, false, 20_000));
}

#[test]
fn place_country_follows_the_variant_not_adm0name() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let gamma = pack.places().feature("P3").unwrap();
    assert_eq!(gamma.props.get("adm0name").map(String::as_str), Some("Cccstan"));
    let country = |v: &str| pack.place_country(v, gamma).map(|f| f.id.clone());
    assert_eq!(country("ukr").as_deref(), Some("BBB"));
    assert_eq!(country("pol").as_deref(), Some("BBB"));
    assert_eq!(country("defacto").as_deref(), Some("CCC"));
    assert_eq!(country("nope"), None);
    let alpha = pack.places().feature("P1").unwrap();
    assert_eq!(pack.place_country("ukr", alpha).map(|f| f.id.as_str()), Some("AAA"));
}

#[test]
fn point_in_polygon_respects_holes_and_variants() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let id = |v: &str, p: LonLat| pack.country_at(v, p).map(|f| f.id.clone());
    for v in ["ukr", "pol", "defacto"] {
        assert_eq!(id(v, ll(21.0, 45.0)).as_deref(), Some("AAA"));
        assert_eq!(id(v, ll(21.9, 46.5)).as_deref(), Some("AAA"), "just west of the hole");
        assert_eq!(id(v, ll(22.5, 46.5)).as_deref(), Some("EEE"), "inside AAA's hole");
        assert_eq!(id(v, ll(28.0, 48.0)).as_deref(), Some("BBB"));
        assert_eq!(id(v, ll(31.0, 44.5)).as_deref(), Some("CCC"));
        assert_eq!(id(v, ll(27.0, 44.5)), None, "sea");
        assert_eq!(id(v, ll(40.0, 47.0)), None, "outside every outline");
    }
    assert_eq!(id("ukr", ll(29.0, 44.5)).as_deref(), Some("BBB"));
    assert_eq!(id("pol", ll(29.0, 44.5)).as_deref(), Some("BBB"));
    assert_eq!(id("defacto", ll(29.0, 44.5)).as_deref(), Some("CCC"));
    assert_eq!(id("nope", ll(21.0, 45.0)), None);
    let aaa = pack.countries("ukr").unwrap().feature("AAA").unwrap();
    assert!(!aaa.contains(ll(22.5, 46.5)));
    assert!(aaa.contains(ll(23.5, 46.5)));
}

#[test]
fn nearest_place_within_a_radius() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let name = |p: LonLat, km: f64| pack.nearest_place(p, km).map(|f| f.name.clone());
    assert_eq!(name(ll(21.1, 45.1), 50.0).as_deref(), Some("Alpha City"));
    assert_eq!(name(ll(29.2, 44.7), 100.0).as_deref(), Some("Gamma Port"));
    assert_eq!(name(ll(29.0, 47.0), 500.0).as_deref(), Some("Beta Town"));
    assert_eq!(name(ll(25.0, 47.0), 1.0), None);
    // Exactly at a place.
    assert_eq!(name(ll(29.0, 48.0), 0.0).as_deref(), Some("Beta Town"));
}

#[test]
fn attribution_lines_are_credit_then_notice() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let lines = pack.attribution_lines();
    assert_eq!(
        lines,
        vec![
            FIXTURE_NE_CREDIT.to_string(),
            "produced using Copernicus WorldDEM-90 (test)".to_string(),
            FIXTURE_DEM_NOTICE.to_string()
        ]
    );
}

// ---------------------------------------------------------------------------
// Projection
// ---------------------------------------------------------------------------

#[test]
fn projection_round_trips_and_is_oriented() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    for proj in [Projection::from_manifest(pack.manifest()), Projection::new(29.0, 50.0)] {
        for lon in [-180.0, -12.345, 0.0, 13.0, 29.0, 30.52, 45.0, 179.99] {
            for lat in [-89.0, -10.0, 0.0, 43.0, 50.45, 57.0, 89.0] {
                let back = proj.unproject(proj.project(ll(lon, lat)));
                assert!((back.lon - lon).abs() < 1e-9 && (back.lat - lat).abs() < 1e-9, "{lon} {lat} -> {back:?}");
            }
        }
        let origin = proj.project(ll(proj.central_meridian_deg, 0.0));
        assert_eq!(origin, [0.0, 0.0]);
        let kyiv = proj.project(ll(30.52, 50.45));
        let warsaw = proj.project(ll(21.01, 52.23));
        assert!(kyiv[0] > warsaw[0], "Kyiv is east of Warsaw");
        assert!(kyiv[1] < warsaw[1], "Kyiv is south of Warsaw");
        let p = proj.project(ll(25.0, 48.0));
        assert!(proj.project(ll(25.1, 48.0))[0] > p[0], "x grows east");
        assert!(proj.project(ll(25.0, 48.1))[1] > p[1], "y grows north");
    }
    // Scale: true along the standard parallel.
    let proj = Projection::new(29.0, 50.0);
    let a = ll(28.0, 50.0);
    let b = ll(30.0, 50.0);
    let along = proj.project(b)[0] - proj.project(a)[0];
    assert!((along - a.distance_km(b)).abs() < 0.01 * along, "{along} vs {}", a.distance_km(b));
    // Kyiv–Warsaw great circle is about 690 km.
    let d = ll(30.52, 50.45).distance_km(ll(21.01, 52.23));
    assert!((680.0..700.0).contains(&d), "{d}");

    let (lo, hi) = pack.projection().bounds_km(pack.manifest());
    assert_eq!(lo, pack.projection().project(ll(20.0, 44.0)));
    assert_eq!(hi, pack.projection().project(ll(32.0, 50.0)));
    assert!(lo[0] < hi[0] && lo[1] < hi[1]);
}

// ---------------------------------------------------------------------------
// Relief
// ---------------------------------------------------------------------------

#[test]
fn relief_samples_known_cells() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let r = pack.relief();
    assert_eq!((r.cols, r.rows), (12, 6));
    assert_eq!(r.label(), "Synthetic DEM (native 1°), resampled to 3600″ overview; test only");
    assert_eq!(r.bounds(), (ll(20.0, 44.0), ll(32.0, 50.0)));
    assert_eq!(r.cell_center(3, 2), ll(23.5, 47.5));
    // Cell (3, 2): 100 + 150 + 20.
    assert_eq!(r.sample(ll(23.2, 47.7)), ReliefSample { elevation_m: Some(270), source_present: true, land: true });
    assert_eq!(r.sample(ll(20.01, 49.99)).elevation_m, Some(100), "row 0 is north, column 0 is west");
    assert_eq!(r.sample(ll(31.99, 44.01)).elevation_m, Some(100 + 550 + 50));
    // No-data at sea.
    assert_eq!(r.sample(ll(26.5, 44.5)), ReliefSample { elevation_m: None, source_present: false, land: false });
    // Sea in a present tile (a small positive coastal value).
    assert_eq!(r.sample(ll(27.5, 44.5)), ReliefSample { elevation_m: Some(4), source_present: true, land: false });
    // Land with a missing tile.
    assert_eq!(r.sample(ll(31.5, 49.5)), ReliefSample { elevation_m: None, source_present: false, land: true });
    assert_eq!(r.sample(ll(19.0, 47.0)), ReliefSample::OUTSIDE);
    // Cells are half-open: west and north edges in, east and south edges out.
    assert_eq!(r.sample(ll(20.0, 50.0)).elevation_m, Some(100));
    assert_eq!(r.sample(ll(25.0, 44.0)), ReliefSample::OUTSIDE);
    assert_eq!(r.sample(ll(32.0, 47.0)), ReliefSample::OUTSIDE);
    for row in 0..6 {
        for col in 0..12 {
            assert_eq!(r.elevation(col, row), fixture::fixture_elevation(col, row));
            assert_eq!(r.mask()[(row * 12 + col) as usize], fixture::fixture_mask(col, row));
        }
    }
}

#[test]
fn shaded_relief_is_sized_deterministic_and_paints_sea() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    let r = pack.relief();
    let style = ShadeStyle::default();
    assert_eq!(style, ShadeStyle { sun_azimuth_deg: 315.0, sun_altitude_deg: 45.0, vertical_exaggeration: 8.0 });
    let rgba = r.shaded_rgba(&style);
    assert_eq!(rgba.len(), 12 * 6 * 4);
    assert_eq!(sha256_hex(&rgba), sha256_hex(&r.shaded_rgba(&style)));
    let px = |col: usize, row: usize| -> [u8; 4] { rgba[(row * 12 + col) * 4..][..4].try_into().unwrap() };
    for (col, row) in [(6, 5), (7, 5), (11, 0)] {
        assert_eq!(px(col, row), SEA_RGBA, "({col}, {row})");
    }
    for row in 0..6 {
        for col in 0..12 {
            if ![(6, 5), (7, 5), (11, 0)].contains(&(col, row)) {
                assert_ne!(px(col, row), SEA_RGBA);
                assert_eq!(px(col, row)[3], 255);
            }
        }
    }
    assert_eq!(sha256_hex(&rgba), GOLDEN_FIXTURE_SHADE, "shading output changed");
}

/// SHA-256 of the fixture's shaded relief with the default style. Changes
/// only when the shading formula, the tint ramp or the fixture changes.
const GOLDEN_FIXTURE_SHADE: &str = "1038878d73c2c8fd0849d67135eeb494ac5e6b830c1033f2b839c82c82e9a96b";

/// Brightness (R + G + B) of a pixel.
fn lum(rgba: &[u8], cols: usize, col: usize, row: usize) -> u32 {
    rgba[(row * cols + col) * 4..][..3].iter().map(|&v| u32::from(v)).sum()
}

#[test]
fn shading_is_north_up_and_lit_from_the_north_west() {
    // An east-west ridge peaking at row 4 of 9: rows 0–3 face north, rows
    // 5–8 face south. 1′ cells, 300 m per cell.
    let (cols, rows) = (5_u32, 9_u32);
    let georef = ReliefGeoref { west_deg: 30.0, north_deg: 50.0, cell_deg: 1.0 / 60.0 };
    let samples: Vec<i16> = (0..rows).flat_map(|r| (0..cols).map(move |_| 1500 - 300 * (r as i16 - 4).abs())).collect();
    let mask = vec![MASK_SOURCE_PRESENT | MASK_LAND; (cols * rows) as usize];
    let ridge = Relief::from_parts(cols, rows, georef, i16::MIN, samples, mask, "ridge").unwrap();
    let nw = ridge.shaded_rgba(&ShadeStyle::default());
    let north_face = lum(&nw, 5, 2, 2);
    let south_face = lum(&nw, 5, 2, 6);
    assert!(north_face > south_face, "NW sun: north face {north_face} should be brighter than south face {south_face}");
    // With the sun in the south-east the faces swap.
    let se = ridge.shaded_rgba(&ShadeStyle { sun_azimuth_deg: 135.0, ..ShadeStyle::default() });
    assert!(lum(&se, 5, 2, 2) < lum(&se, 5, 2, 6));

    // A north-south ridge peaking at column 4 of 9: west faces are lit by a
    // NW sun, east faces are not.
    let (cols, rows) = (9_u32, 5_u32);
    let samples: Vec<i16> = (0..rows).flat_map(|_| (0..cols).map(|c| 1500 - 300 * (c as i16 - 4).abs())).collect();
    let mask = vec![MASK_SOURCE_PRESENT | MASK_LAND; (cols * rows) as usize];
    let ridge = Relief::from_parts(cols, rows, georef, i16::MIN, samples, mask, "ridge").unwrap();
    let nw = ridge.shaded_rgba(&ShadeStyle::default());
    assert!(lum(&nw, 9, 2, 2) > lum(&nw, 9, 6, 2), "west face brighter than east face");

    // Level ground keeps its tint exactly.
    let flat = Relief::from_parts(1, 1, georef, i16::MIN, vec![0], vec![3], "flat").unwrap();
    let px = flat.shaded_rgba(&ShadeStyle::default());
    let tint = hypsometric_tint(0.0);
    assert_eq!(px, vec![tint[0] as u8, tint[1] as u8, tint[2] as u8, 255]);
}

#[test]
fn relief_from_parts_checks_lengths() {
    let g = ReliefGeoref { west_deg: 0.0, north_deg: 1.0, cell_deg: 0.5 };
    assert!(Relief::from_parts(2, 2, g, -1, vec![0; 4], vec![0; 3], "").is_none());
    assert!(Relief::from_parts(2, 2, g, -1, vec![0; 3], vec![0; 4], "").is_none());
    assert!(Relief::from_parts(2, 2, ReliefGeoref { cell_deg: 0.0, ..g }, -1, vec![0; 4], vec![0; 4], "").is_none());
    assert!(Relief::from_parts(2, 2, g, -1, vec![0; 4], vec![0; 4], "").is_some());
}

// ---------------------------------------------------------------------------
// Integrity (brief 01, "Offline data integrity")
// ---------------------------------------------------------------------------

#[test]
fn a_missing_layer_is_named_with_the_remedy_and_the_original_is_untouched() {
    let (original, copy, before) = altered_copy(|d| std::fs::remove_file(d.join("rivers.json")).unwrap());
    let copy_before = snapshot(copy.path());
    let err = AtlasPack::open(copy.path()).unwrap_err();
    match &err {
        PackError::MissingAsset { pack, asset, remedy: r } => {
            assert_eq!(asset, "rivers.json");
            assert_eq!(r, &remedy());
            assert_eq!(pack.pack_type, "atlas");
            assert_eq!(pack.pack_id, fixture::FIXTURE_PACK_ID);
            assert_eq!(pack.root, copy.path().display().to_string());
        }
        other => panic!("expected MissingAsset, got {other:?}"),
    }
    let msg = err.to_string();
    assert!(msg.contains("'rivers.json' is missing") && msg.contains(&remedy()), "{msg}");
    // Opening reads only: neither the copy nor the original changed.
    assert_eq!(snapshot(copy.path()), copy_before);
    AtlasPack::open(original.path()).unwrap();
    assert_eq!(snapshot(original.path()), before);
}

#[test]
fn a_flipped_relief_byte_is_corrupt() {
    let (original, copy, before) = altered_copy(|d| {
        let p = d.join("relief_test.i16le.bin");
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[17] ^= 0x01;
        std::fs::write(p, bytes).unwrap();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == "relief_test.i16le.bin" && detail.contains("SHA-256")),
        "{err:?}"
    );
    assert_eq!(err.remedy(), remedy());
    assert_eq!(snapshot(original.path()), before);
}

#[test]
fn a_truncated_relief_with_a_matching_hash_fails_the_size_check() {
    let (_original, copy, _) = altered_copy(|d| {
        let p = d.join("relief_test.i16le.bin");
        let bytes = std::fs::read(&p).unwrap();
        std::fs::write(&p, &bytes[..bytes.len() - 2]).unwrap();
        fixture::reseal(d).unwrap();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    match &err {
        PackError::CorruptAsset { asset, detail, .. } => {
            assert_eq!(asset, "relief_test.i16le.bin");
            assert!(detail.contains("size") && detail.contains("142") && detail.contains("144"), "{detail}");
        }
        other => panic!("expected CorruptAsset, got {other:?}"),
    }
    // The same for the mask.
    let (_original, copy, _) = altered_copy(|d| {
        std::fs::write(d.join("relief_test_mask.u8.bin"), [3_u8; 71]).unwrap();
        fixture::reseal(d).unwrap();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == "relief_test_mask.u8.bin" && detail.contains("size")),
        "{err:?}"
    );
}

#[test]
fn manifest_problems_have_precise_errors() {
    let edit_manifest = |f: fn(&mut serde_json::Value)| {
        altered_copy(move |d| {
            let mut m = fixture::read_manifest(d).unwrap();
            f(&mut m);
            fixture::write_manifest(d, &m).unwrap();
        })
    };

    let (_o, copy, _) = edit_manifest(|m| m["schema_version"] = 2.into());
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(matches!(&err, PackError::UnsupportedSchema { found: 2, .. }), "{err:?}");
    assert_eq!(err.remedy(), remedy());

    let (_o, copy, _) = edit_manifest(|m| m["pack_type"] = "exercise".into());
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::WrongPackType { expected, found, .. } if expected == "atlas" && found == "exercise"),
        "{err:?}"
    );

    let (_o, copy, _) = altered_copy(|d| std::fs::remove_file(d.join("manifest.json")).unwrap());
    let err = AtlasPack::open(copy.path()).unwrap_err();
    match &err {
        PackError::ManifestMissing { pack, remedy: r } => {
            assert_eq!(pack.pack_type, "atlas");
            assert_eq!(r, &remedy());
        }
        other => panic!("expected ManifestMissing, got {other:?}"),
    }

    let (_o, copy, _) = altered_copy(|d| std::fs::write(d.join("manifest.json"), b"{ not json").unwrap());
    assert!(matches!(AtlasPack::open(copy.path()).unwrap_err(), PackError::ManifestInvalid { .. }));

    let (_o, copy, _) = edit_manifest(|m| {
        m.as_object_mut().unwrap().remove("relief");
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(matches!(&err, PackError::ManifestInvalid { detail, .. } if detail.contains("relief")), "{err:?}");

    // The relief grid no longer covers the bounds.
    let (_o, copy, _) = edit_manifest(|m| m["relief"]["cols"] = 13.into());
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("bounds")), "{err:?}");

    // Declared relief size disagrees with cols × rows × 2: caught before hashing.
    let (_o, copy, _) = edit_manifest(|m| {
        m["relief"]["cols"] = 13.into();
        m["bounds"]["east_deg"] = 33.into();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. }
            if asset == "relief_test.i16le.bin" && detail.contains("size is 144 bytes") && detail.contains("156")),
        "{err:?}"
    );

    let (_o, copy, _) = edit_manifest(|m| m["boundary_convention"]["default_variant"] = "xyz".into());
    assert!(matches!(AtlasPack::open(copy.path()).unwrap_err(), PackError::Invalid { .. }));

    // A listed asset dropped from the list fails the content hash.
    let (_o, copy, _) = edit_manifest(|m| {
        m["assets"].as_array_mut().unwrap().retain(|a| a["path"] != "ATTRIBUTION.md");
    });
    assert!(matches!(AtlasPack::open(copy.path()).unwrap_err(), PackError::ContentHashMismatch { .. }));

    // A path escaping the pack is refused.
    let (_o, copy, _) = edit_manifest(|m| {
        m["assets"].as_array_mut().unwrap().push(serde_json::json!({ "path": "../x", "bytes": 0, "sha256": "" }));
    });
    assert!(matches!(AtlasPack::open(copy.path()).unwrap_err(), PackError::UnsafePath { .. }));
}

/// Replace one layer file of a copy by `edit(json)` and reseal the hashes, so
/// only the layer parser can catch the problem.
fn broken_layer(file: &'static str, edit: fn(&mut serde_json::Value)) -> PackError {
    let (_o, copy, _) = altered_copy(move |d| {
        let p = d.join(file);
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        edit(&mut v);
        std::fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        fixture::reseal(d).unwrap();
    });
    AtlasPack::open(copy.path()).unwrap_err()
}

#[test]
fn bad_rings_and_layer_contents_are_corrupt_assets_naming_the_feature() {
    let err = broken_layer("countries_ukr.json", |v| {
        // Open the outer ring of BBB's first polygon.
        let ring = v["features"][2]["polygons"][0][0].as_array_mut().unwrap();
        ring.pop();
    });
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. }
            if asset == "countries_ukr.json" && detail.contains("'BBB'") && detail.contains("not closed")),
        "{err:?}"
    );

    let err = broken_layer("lakes.json", |v| {
        v["features"][0]["polygons"][0][0] = serde_json::json!([[240000, 480000], [250000, 480000], [240000, 480000]]);
    });
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. }
            if asset == "lakes.json" && detail.contains("'L1'") && detail.contains("at least 4")),
        "{err:?}"
    );

    let err = broken_layer("rivers.json", |v| v["features"] = serde_json::json!("nope"));
    assert!(matches!(&err, PackError::CorruptAsset { asset, .. } if asset == "rivers.json"), "{err:?}");

    let err = broken_layer("places.json", |v| {
        v["features"].as_array_mut().unwrap().pop();
    });
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == "places.json" && detail.contains("2 features")),
        "{err:?}"
    );

    let err = broken_layer("places.json", |v| v["layer_id"] = "towns".into());
    assert!(matches!(&err, PackError::CorruptAsset { asset, .. } if asset == "places.json"), "{err:?}");

    let err = broken_layer("places.json", |v| v["features"][0]["point"] = serde_json::json!([2_000_000, 450_000]));
    assert!(
        matches!(&err, PackError::CorruptAsset { detail, .. } if detail.contains("'P1'") && detail.contains("out of range")),
        "{err:?}"
    );
}

#[test]
fn opening_from_any_pack_source() {
    struct Mem(BTreeMap<String, Vec<u8>>);
    impl gor_core::pack::PackSource for Mem {
        fn describe(&self) -> String {
            "memory:test".into()
        }
        fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
            Ok(self.0.get(path).cloned())
        }
    }
    let dir = fixture_dir();
    let files: BTreeMap<String, Vec<u8>> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())
        })
        .collect();
    let pack = AtlasPack::open_source(&Mem(files)).unwrap();
    assert_eq!(pack.root(), Path::new("memory:test"));
    assert_eq!(pack.places().features.len(), 3);
}

// ---------------------------------------------------------------------------
// Hardening: pack sources, manifest edits not covered by a hash
// ---------------------------------------------------------------------------

#[test]
fn dirsource_cannot_alias_other_files_or_devices() {
    use gor_core::pack::PackSource;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("world.json"), b"{}").unwrap();
    std::fs::create_dir(dir.path().join("terrain")).unwrap();
    std::fs::write(dir.path().join("terrain").join("c+0000_+0000.i16le"), [1u8, 0]).unwrap();
    let src = DirSource::new(dir.path());
    assert_eq!(src.read("world.json").unwrap().as_deref(), Some(&b"{}"[..]));
    assert_eq!(src.read("terrain/c+0000_+0000.i16le").unwrap().as_deref(), Some(&[1u8, 0][..]));
    assert_eq!(src.read("absent.json").unwrap(), None);
    // Names the platform would resolve to another file or a device are refused outright ...
    for unsafe_name in
        ["world.json.", "world.json ", "nul", "NUL.txt", "con", "aux.json", "a\nb", "world.json:stream", "../world.json"]
    {
        assert!(src.read(unsafe_name).is_err(), "{unsafe_name:?} must be refused");
    }
    // ... and a different spelling of an existing file (case, on a case-insensitive file system)
    // is "not in the pack", never that file's bytes.
    for alias in ["WORLD.JSON", "World.Json", "TERRAIN/c+0000_+0000.i16le", "terrain/C+0000_+0000.I16LE"] {
        assert!(matches!(src.read(alias), Ok(None)), "{alias:?} aliased to an existing file");
    }
    // The pack root itself may be spelled any way the caller likes (relative, with `..`).
    let roundabout = dir.path().join("terrain").join("..");
    assert_eq!(DirSource::new(roundabout).read("world.json").unwrap().as_deref(), Some(&b"{}"[..]));
}

#[test]
fn verify_assets_rejects_entries_for_files_that_are_not_in_the_pack() {
    use gor_core::pack::{AssetEntry, PackLabel, content_hash, verify_assets};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("world.json"), b"{}").unwrap();
    let src = DirSource::new(dir.path());
    let label = PackLabel { pack_type: "exercise".into(), pack_id: "x".into(), root: "r".into() };
    let entry =
        |path: &str, data: &[u8]| AssetEntry { path: path.into(), bytes: data.len() as u64, sha256: sha256_hex(data) };
    let check = |assets: Vec<AssetEntry>| {
        let h = content_hash(&assets);
        verify_assets(&src, &label, &assets, &h, "reinstall")
    };
    check(vec![entry("world.json", b"{}")]).unwrap();
    // The reviewer's two entries: neither file exists under that exact name.
    let err = check(vec![entry("nul", b""), entry("world.json.", b"{}")]).unwrap_err();
    assert!(matches!(&err, PackError::UnsafePath { asset, .. } if asset == "nul"), "{err:?}");
    let err = check(vec![entry("world.json.", b"{}")]).unwrap_err();
    assert!(matches!(&err, PackError::UnsafePath { asset, .. } if asset == "world.json."), "{err:?}");
    // A differently-cased entry is a missing asset, not a pass.
    let err = check(vec![entry("WORLD.JSON", b"{}")]).unwrap_err();
    assert!(matches!(&err, PackError::MissingAsset { asset, .. } if asset == "WORLD.JSON"), "{err:?}");
    // The same file listed under two spellings is refused before any file is read.
    let err = check(vec![entry("world.json", b"{}"), entry("WORLD.JSON", b"{}")]).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("differ only by letter case")),
        "{err:?}"
    );
}

/// A fixture copy whose manifest is edited by `edit` (hashes untouched; `manifest.json` has none).
fn open_edited_fixture(edit: fn(&mut serde_json::Value)) -> Result<AtlasPack, PackError> {
    let (_o, copy, _) = altered_copy(move |d| {
        let mut m = fixture::read_manifest(d).unwrap();
        edit(&mut m);
        fixture::write_manifest(d, &m).unwrap();
    });
    AtlasPack::open(copy.path())
}

#[test]
fn a_known_packs_extent_is_checked_against_its_constants() {
    // The fixture grid (12 x 6 cells of 3600 arc-seconds) exactly covers its bounds, so it is
    // self-consistent. Claiming to be `ukraine-region` makes the table check apply.
    let err = open_edited_fixture(|m| m["pack_id"] = "ukraine-region".into()).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. }
            if detail.contains("bounds W 20 E 32 S 44 N 50") && detail.contains("W 13 E 45 S 43 N 57")),
        "{err:?}"
    );
    // An unknown pack id skips the table but keeps the consistency check.
    open_edited_fixture(|m| m["pack_id"] = "some-future-pack".into()).unwrap();
    let err = open_edited_fixture(|m| m["bounds"]["east_deg"] = 33.into()).unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("does not cover the bounds")), "{err:?}");
}

#[test]
fn a_pack_in_a_known_packs_directory_cannot_rename_itself_out_of_the_check() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("ukraine-region");
    fixture::write_fixture_pack(&dir).unwrap();
    let mut m = fixture::read_manifest(&dir).unwrap();
    m["pack_id"] = "renamed".into();
    fixture::write_manifest(&dir, &m).unwrap();
    let err = AtlasPack::open(&dir).unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("pack_id") && detail.contains("ukraine-region")),
        "{err:?}"
    );
}

#[test]
fn required_attribution_is_enforced_on_open() {
    let err = open_edited_fixture(|m| {
        m["sources"][1].as_object_mut().unwrap().remove("credit");
        m["sources"][1].as_object_mut().unwrap().remove("notice");
    })
    .unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("copernicus-dem-glo90") && detail.contains("credit")),
        "{err:?}"
    );
    let err = open_edited_fixture(|m| {
        m["sources"][1].as_object_mut().unwrap().remove("notice");
    })
    .unwrap_err();
    assert!(
        matches!(&err, PackError::Invalid { detail, .. } if detail.contains("copernicus-dem-glo90") && detail.contains("notice")),
        "{err:?}"
    );
    let err = open_edited_fixture(|m| m["sources"][0]["credit"] = "".into()).unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("natural-earth")), "{err:?}");
    let err = open_edited_fixture(|m| {
        m["sources"].as_array_mut().unwrap().remove(0);
    })
    .unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("natural-earth")), "{err:?}");
    // A source that does not require attribution may omit it.
    open_edited_fixture(|m| {
        m["sources"].as_array_mut().unwrap().push(serde_json::json!({
            "id": "other", "title": "Other", "version": "1", "date": "2026-01-01",
            "url": "https://example.invalid/o", "licence": "CC0"
        }));
    })
    .unwrap();
}

#[test]
fn unsafe_and_case_colliding_manifest_asset_paths_are_refused() {
    let err = open_edited_fixture(|m| {
        m["assets"].as_array_mut().unwrap().push(serde_json::json!({ "path": "nul", "bytes": 0, "sha256": "" }));
    })
    .unwrap_err();
    assert!(matches!(&err, PackError::UnsafePath { asset, .. } if asset == "nul"), "{err:?}");
    let err = open_edited_fixture(|m| {
        let path = m["assets"][0]["path"].as_str().unwrap().to_uppercase();
        let mut copy = m["assets"][0].clone();
        copy["path"] = path.into();
        m["assets"].as_array_mut().unwrap().push(copy);
    })
    .unwrap_err();
    assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("differ only by letter case")), "{err:?}");
}

#[test]
fn relief_cell_edges_belong_to_the_cell_east_and_south_of_them() {
    // A 60-arc-second grid like the real pack's: edges are multiples of 1/60 degree, which have
    // no exact binary form, so `(lon - west) / cell_deg` can land a hair below the integer.
    let (cols, rows) = (1920u32, 840u32);
    let g = ReliefGeoref { west_deg: 13.0, north_deg: 57.0, cell_deg: 60.0 / 3600.0 };
    let n = (cols * rows) as usize;
    let r = Relief::from_parts(cols, rows, g, -32768, vec![0; n], vec![3; n], "").unwrap();
    for row in (0..rows).step_by(7) {
        for col in (0..cols).step_by(11) {
            let lon = 13.0 + f64::from(col) / 60.0;
            let lat = 57.0 - f64::from(row) / 60.0;
            assert_eq!(r.cell_of(ll(lon, lat)), Some((col, row)), "edge of cell ({col}, {row})");
        }
    }
    // Just inside a cell stays in that cell, and the far bounds are outside (half-open).
    assert_eq!(r.cell_of(ll(13.0 + 44.9 / 60.0, 57.0 - 0.1 / 60.0)), Some((44, 0)));
    assert_eq!(r.cell_of(ll(13.0 + 43.999 / 60.0, 57.0)), Some((43, 0)));
    assert_eq!(r.cell_of(ll(45.0, 50.0)), None);
    assert_eq!(r.cell_of(ll(30.0, 43.0)), None);
    assert_eq!(r.cell_of(ll(13.0, 57.0)), Some((0, 0)));
}

// ---------------------------------------------------------------------------
// Ukraine-first additions: detail relief, oblasts, roads (all optional)
// ---------------------------------------------------------------------------

const DETAIL_ASSET: &str = "relief_detail.i16le.bin";
const DETAIL_MASK: &str = "relief_detail_mask.u8.bin";

/// Detail grid of the test: 4 x 2 cells of 0.5 degrees (1800 arc-seconds) over 24-26 E x 47-48 N,
/// elevation `1000 + 10*col + row` m, mask 3, except cell (3, 1) no-data at sea (mask 0).
fn add_detail_relief(d: &Path) {
    let mut samples = Vec::new();
    let mut mask = Vec::new();
    for row in 0..2i16 {
        for col in 0..4i16 {
            let nodata = (col, row) == (3, 1);
            samples.extend_from_slice(&(if nodata { i16::MIN } else { 1000 + 10 * col + row }).to_le_bytes());
            mask.push(if nodata { 0_u8 } else { 3 });
        }
    }
    std::fs::write(d.join(DETAIL_ASSET), samples).unwrap();
    std::fs::write(d.join(DETAIL_MASK), mask).unwrap();
    let rect = |w: f64, s: f64, e: f64, n: f64| {
        let c = |lon: f64, lat: f64| serde_json::json!([(lon * 1e4).round() as i64, (lat * 1e4).round() as i64]);
        serde_json::json!([c(w, s), c(e, s), c(e, n), c(w, n), c(w, s)])
    };
    let layer = |id: &str, geometry: &str, features: serde_json::Value| {
        serde_json::json!({ "schema_version": 1, "layer_id": id, "geometry": geometry, "coord_scale": 10000, "features": features })
    };
    let oblasts = layer(
        "oblasts_ukr",
        "polygon",
        serde_json::json!([
            { "id": "O1", "name": "West Oblast", "props": { "iso_3166_2": "XX-1", "kind": "oblast" }, "polygons": [[rect(26.0, 45.0, 28.0, 50.0)]] },
            { "id": "O2", "name": "East Oblast", "props": { "iso_3166_2": "XX-2", "kind": "oblast" }, "polygons": [[rect(28.0, 45.0, 32.0, 50.0)]] }
        ]),
    );
    let roads = layer(
        "roads_ukr",
        "line",
        serde_json::json!([{ "id": "H1", "name": "", "props": { "type": "Major Highway" },
            "lines": [[[270000, 460000], [290000, 480000]]] }]),
    );
    std::fs::write(d.join("oblasts_ukr.json"), serde_json::to_vec(&oblasts).unwrap()).unwrap();
    std::fs::write(d.join("roads_ukr.json"), serde_json::to_vec(&roads).unwrap()).unwrap();

    let mut m = fixture::read_manifest(d).unwrap();
    m["relief_detail"] = serde_json::json!({
        "asset": DETAIL_ASSET, "mask_asset": DETAIL_MASK, "cols": 4, "rows": 2, "cell_arcsec": 1800,
        "bounds": { "west_deg": 24, "east_deg": 26, "south_deg": 47, "north_deg": 48 },
        "row_order": "north_to_south", "sample_type": "int16_le", "unit": "m", "nodata": -32768,
        "mask_bits": { "1": "source tile present and elevation finite", "2": "cell centre inside land" },
        "product": "Synthetic DEM", "kind": "synthetic", "native_sampling": "1 degree", "release": "test",
        "acquisition": "none", "label": "Synthetic detail DEM, resampled to 1800 arc-second overview; detail"
    });
    let layers = m["layers"].as_array_mut().unwrap();
    layers.push(serde_json::json!({ "id": "oblasts_ukr", "asset": "oblasts_ukr.json", "geometry": "polygon", "feature_count": 2 }));
    layers.push(serde_json::json!({ "id": "roads_ukr", "asset": "roads_ukr.json", "geometry": "line", "feature_count": 1 }));
    for path in [DETAIL_ASSET, DETAIL_MASK, "oblasts_ukr.json", "roads_ukr.json"] {
        m["assets"].as_array_mut().unwrap().push(serde_json::json!({ "path": path, "bytes": 0, "sha256": "" }));
    }
    fixture::write_manifest(d, &m).unwrap();
    fixture::reseal(d).unwrap();
}

#[test]
fn an_old_pack_without_the_new_keys_still_opens() {
    let dir = fixture_dir();
    let pack = AtlasPack::open(dir.path()).unwrap();
    assert!(pack.manifest().relief_detail.is_none());
    assert!(pack.relief_detail().is_none());
    assert!(pack.oblasts().is_none() && pack.roads().is_none());
    assert!(pack.oblast_at(ll(24.0, 48.0)).is_none());
    assert_eq!(pack.ukraine_bounds(), None, "the synthetic pack has no Ukraine");
    assert!(pack.countries("ukr").unwrap().features.iter().all(|f| !pack.is_ukraine(f)));
    // best_relief_at is the regional relief everywhere.
    assert_eq!(pack.best_relief_at(ll(24.5, 47.5)).cols, 12);
}

#[test]
fn the_detail_relief_oblasts_and_roads_load_and_are_exposed() {
    let (_o, copy, _) = altered_copy(add_detail_relief);
    let pack = AtlasPack::open(copy.path()).unwrap();
    let d = pack.relief_detail().expect("detail relief");
    assert_eq!((d.cols, d.rows), (4, 2));
    assert_eq!(d.georef, ReliefGeoref { west_deg: 24.0, north_deg: 48.0, cell_deg: 0.5 });
    assert!(d.label().contains("1800 arc-second") && d.label().ends_with("detail"));
    assert_eq!(d.bounds(), (ll(24.0, 47.0), ll(26.0, 48.0)));
    // Cell (col, row) = (1, 0): 24.5..25.0 E, 47.5..48.0 N.
    let s = d.sample(ll(24.75, 47.75));
    assert_eq!((s.elevation_m, s.land, s.source_present), (Some(1010), true, true));
    let sea = d.sample(ll(25.75, 47.25));
    assert_eq!((sea.elevation_m, sea.land, sea.source_present), (None, false, false));
    assert_eq!(d.sample(ll(26.5, 47.5)), ReliefSample::OUTSIDE, "outside the detail grid");

    // The finest relief: the detail inside its box, the regional grid elsewhere.
    assert_eq!(pack.best_relief_at(ll(24.75, 47.75)).cols, 4);
    assert_eq!(pack.best_relief_at(ll(27.0, 47.5)).cols, 12);
    // The regional relief is untouched.
    assert_eq!(pack.relief().cols, 12);

    let oblasts = pack.oblasts().expect("oblasts");
    assert_eq!(oblasts.features.len(), 2);
    assert_eq!(pack.oblast_at(ll(29.0, 47.0)).map(|f| f.name.as_str()), Some("East Oblast"));
    assert_eq!(pack.oblast_at(ll(27.0, 47.0)).map(|f| f.id.as_str()), Some("O1"));
    assert!(pack.oblast_at(ll(21.0, 47.0)).is_none());
    assert_eq!(pack.roads().expect("roads").features[0].lines_km.len(), 1);
    assert_eq!(pack.manifest().layers.len(), 8);
    // Opening it twice gives the same relief (no hidden state).
    assert_eq!(AtlasPack::open(copy.path()).unwrap().relief_detail(), pack.relief_detail());
}

#[test]
fn ukraine_is_the_ukr_feature_of_the_default_variant() {
    let (_o, copy, _) = altered_copy(|d| {
        for variant in ["ukr", "pol", "defacto"] {
            let p = d.join(format!("countries_{variant}.json"));
            let text = std::fs::read_to_string(&p).unwrap().replace("AAA", "UKR");
            std::fs::write(p, text).unwrap();
        }
        fixture::reseal(d).unwrap();
    });
    let pack = AtlasPack::open(copy.path()).unwrap();
    assert_eq!(pack.ukraine_bounds(), Some(Bounds { west_deg: 20.0, east_deg: 26.0, south_deg: 44.0, north_deg: 50.0 }));
    let alpha = pack.places().feature("P1").unwrap();
    let beta = pack.places().feature("P2").unwrap();
    assert!(pack.place_is_ukraine("ukr", alpha) && !pack.place_is_ukraine("ukr", beta));
    let ukraine = pack.country_at("ukr", ll(21.0, 45.0)).unwrap();
    assert!(pack.is_ukraine(ukraine));
    assert!(!pack.is_ukraine(pack.country_at("ukr", ll(29.0, 48.0)).unwrap()));
    assert!(!pack.place_is_ukraine("nope", alpha), "an unknown variant has no countries");
}

#[test]
fn a_corrupt_or_inconsistent_detail_relief_is_refused() {
    // A flipped byte.
    let (_o, copy, _) = altered_copy(|d| {
        add_detail_relief(d);
        let p = d.join(DETAIL_ASSET);
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[3] ^= 1;
        std::fs::write(p, bytes).unwrap();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == DETAIL_ASSET && detail.contains("SHA-256")),
        "{err:?}"
    );
    // A truncated file whose hash was recomputed.
    let (_o, copy, _) = altered_copy(|d| {
        add_detail_relief(d);
        std::fs::write(d.join(DETAIL_MASK), [3_u8; 7]).unwrap();
        fixture::reseal(d).unwrap();
    });
    let err = AtlasPack::open(copy.path()).unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == DETAIL_MASK && detail.contains("size")),
        "{err:?}"
    );
    // Manifest problems.
    let edited = |edit: fn(&mut serde_json::Value)| {
        let (_o, copy, _) = altered_copy(|d| {
            add_detail_relief(d);
            let mut m = fixture::read_manifest(d).unwrap();
            edit(&mut m);
            fixture::write_manifest(d, &m).unwrap();
        });
        AtlasPack::open(copy.path()).unwrap_err()
    };
    let invalid = |e: PackError, what: &str| {
        assert!(matches!(&e, PackError::Invalid { detail, .. } if detail.contains(what)), "{what}: {e:?}");
    };
    invalid(edited(|m| m["relief_detail"]["bounds"]["west_deg"] = 10.into()), "not inside the pack bounds");
    invalid(edited(|m| m["relief_detail"]["bounds"]["east_deg"] = 30.into()), "does not cover its bounds");
    invalid(edited(|m| m["relief_detail"]["cell_arcsec"] = 0.into()), "zero size");
    invalid(edited(|m| m["relief_detail"]["row_order"] = "south_to_north".into()), "row_order");
    invalid(edited(|m| m["relief_detail"]["sample_type"] = "float32".into()), "sample_type");
    invalid(edited(|m| m["relief_detail"]["nodata"] = 99999.into()), "nodata");
    invalid(edited(|m| m["relief_detail"]["asset"] = "unlisted.bin".into()), "not listed in assets");
    // The oblast layer must be a polygon layer without a variant; roads a line layer.
    invalid(edited(|m| m["layers"][6]["geometry"] = "line".into()), "oblasts_ukr");
    invalid(edited(|m| m["layers"][7]["variant"] = "ukr".into()), "roads_ukr");
}
