//! A small synthetic atlas pack for tests (this crate's and downstream).
//!
//! Enabled by the `fixture` feature. It only ever writes into a directory the
//! caller owns (normally a temp dir), never into an installed pack.
//!
//! Content (degrees; bounds 20–32 °E, 44–50 °N; projection centred on 26 °E,
//! standard parallel 47 °N):
//!
//! * countries, variants `ukr`, `pol` (same geometry) and `defacto`:
//!   * `AAA` "Aaaland": 20–26 °E × 44–50 °N with a hole 22–23 °E × 46–47 °N;
//!   * `EEE` "Enclavia": exactly that hole;
//!   * `BBB` "Bbbia": 26–32 °E × 45–50 °N, plus (`ukr`/`pol` only) the
//!     "peninsula" 28–30 °E × 44–45 °N;
//!   * `CCC` "Cccstan": 30–32 °E × 44–45 °N, plus (`defacto` only) the peninsula;
//!   * 26–28 °E × 44–45 °N is sea (no country).
//! * lakes: `L1` "Test Lake" 24–25 °E × 48–49 °N.
//! * rivers: `R1` "Test River" through (21, 49.5) (23, 48.5) (25, 47.5) (27, 46).
//! * places (props mimic Natural Earth, quirks included):
//!   `P1` "Alpha City" (21, 45) "Admin-0 capital", rank 2, pop 1 000 000;
//!   `P2` "Beta Town" (29, 48) "Admin-1 capital" (source `capital` "1"),
//!   rank 6, pop 50 000; `P3` "Gamma Port" (29.5, 44.5) on the peninsula,
//!   "Populated place", rank 8, pop 20 000, `adm0name` "Cccstan" (de facto)
//!   under every variant.
//! * relief: 12 × 6 cells of 1° (`cell_arcsec` 3600), elevation
//!   `100 + 50·col + 10·row` m with mask 3, except cell (6, 5) no-data at sea
//!   (mask 0), cell (7, 5) +4 m at sea in a present tile (mask 1) and cell
//!   (11, 0) no-data on land with a missing tile (mask 2).

use gor_core::canon::sha256_hex;
use gor_core::pack::{AssetEntry, content_hash};
use serde_json::{Value, json};
use std::io;
use std::path::Path;

/// `pack_id` of the fixture.
pub const FIXTURE_PACK_ID: &str = "test-region";
/// Relief grid of the fixture.
pub const FIXTURE_COLS: u32 = 12;
pub const FIXTURE_ROWS: u32 = 6;
/// Credit of the fixture's Natural Earth source.
pub const FIXTURE_NE_CREDIT: &str = "Made with Natural Earth. Free vector and raster map data @ naturalearthdata.com.";
/// Notice of the fixture's Copernicus source.
pub const FIXTURE_DEM_NOTICE: &str = "The organisations in charge of the Copernicus programme by law or by delegation do not incur any liability for any use of the Copernicus WorldDEM-90";

/// Elevation of fixture cell `(col, row)`, `None` for no-data.
pub fn fixture_elevation(col: u32, row: u32) -> Option<i16> {
    match (col, row) {
        (6, 5) | (11, 0) => None,
        (7, 5) => Some(4),
        _ => Some(100 + 50 * col as i16 + 10 * row as i16),
    }
}

/// Mask byte of fixture cell `(col, row)`.
pub fn fixture_mask(col: u32, row: u32) -> u8 {
    match (col, row) {
        (6, 5) => 0,
        (7, 5) => 1,
        (11, 0) => 2,
        _ => 3,
    }
}

fn c(lon: f64, lat: f64) -> Value {
    json!([(lon * 10_000.0).round() as i64, (lat * 10_000.0).round() as i64])
}

/// A closed axis-aligned rectangle ring.
fn rect(w: f64, s: f64, e: f64, n: f64) -> Value {
    json!([c(w, s), c(e, s), c(e, n), c(w, n), c(w, s)])
}

fn layer(id: &str, geometry: &str, features: Vec<Value>) -> Value {
    json!({ "schema_version": 1, "layer_id": id, "geometry": geometry, "coord_scale": 10000, "features": features })
}

fn country(id: &str, name: &str, polygons: Vec<Value>) -> Value {
    json!({ "id": id, "name": name, "props": { "iso_a3": id, "name": name, "type": "Sovereign country" }, "polygons": polygons })
}

fn countries(variant: &str) -> Value {
    let defacto = variant == "defacto";
    let peninsula = json!([rect(28.0, 44.0, 30.0, 45.0)]);
    let mut bbb = vec![json!([rect(26.0, 45.0, 32.0, 50.0)])];
    let mut ccc = vec![json!([rect(30.0, 44.0, 32.0, 45.0)])];
    if defacto {
        ccc.push(peninsula)
    } else {
        bbb.push(peninsula)
    }
    layer(
        &format!("countries_{variant}"),
        "polygon",
        vec![
            country("AAA", "Aaaland", vec![json!([rect(20.0, 44.0, 26.0, 50.0), rect(22.0, 46.0, 23.0, 47.0)])]),
            country("EEE", "Enclavia", vec![json!([rect(22.0, 46.0, 23.0, 47.0)])]),
            country("BBB", "Bbbia", bbb),
            country("CCC", "Cccstan", ccc),
        ],
    )
}

fn place(id: &str, name: &str, (lon, lat): (f64, f64), adm0: &str, featurecla: &str, rank: i32, pop: i64) -> Value {
    json!({
        "id": id, "name": name, "point": c(lon, lat),
        "props": {
            "adm0name": adm0,
            "featurecla": featurecla,
            "pop_max": pop.to_string(),
            "scalerank": rank.to_string(),
            // Like the source: "1" for national and regional capitals alike.
            "capital": if featurecla.contains("capital") { "1" } else { "0" },
        }
    })
}

/// The data files of the fixture (everything except the manifest).
pub fn fixture_files() -> Vec<(String, Vec<u8>)> {
    let mut relief = Vec::new();
    let mut mask = Vec::new();
    for row in 0..FIXTURE_ROWS {
        for col in 0..FIXTURE_COLS {
            relief.extend_from_slice(&fixture_elevation(col, row).unwrap_or(i16::MIN).to_le_bytes());
            mask.push(fixture_mask(col, row));
        }
    }
    let pretty = |v: Value| serde_json::to_vec_pretty(&v).expect("fixture JSON serialises");
    vec![
        ("ATTRIBUTION.md".into(), b"# Attribution\n\nSynthetic test atlas; no real data.\n".to_vec()),
        ("countries_ukr.json".into(), pretty(countries("ukr"))),
        ("countries_pol.json".into(), pretty(countries("pol"))),
        ("countries_defacto.json".into(), pretty(countries("defacto"))),
        (
            "lakes.json".into(),
            pretty(layer(
                "lakes",
                "polygon",
                vec![
                    json!({ "id": "L1", "name": "Test Lake", "props": { "scalerank": "3" }, "polygons": [[rect(24.0, 48.0, 25.0, 49.0)]] }),
                ],
            )),
        ),
        (
            "rivers.json".into(),
            pretty(layer(
                "rivers",
                "line",
                vec![json!({ "id": "R1", "name": "Test River", "props": { "scalerank": "5" },
                             "lines": [[c(21.0, 49.5), c(23.0, 48.5), c(25.0, 47.5), c(27.0, 46.0)]] })],
            )),
        ),
        (
            "places.json".into(),
            pretty(layer(
                "places",
                "point",
                vec![
                    place("P1", "Alpha City", (21.0, 45.0), "Aaaland", "Admin-0 capital", 2, 1_000_000),
                    place("P2", "Beta Town", (29.0, 48.0), "Bbbia", "Admin-1 capital", 6, 50_000),
                    place("P3", "Gamma Port", (29.5, 44.5), "Cccstan", "Populated place", 8, 20_000),
                ],
            )),
        ),
        ("relief_test.i16le.bin".into(), relief),
        ("relief_test_mask.u8.bin".into(), mask),
    ]
}

/// The fixture manifest for the given asset list.
pub fn fixture_manifest(assets: &[AssetEntry]) -> Value {
    json!({
        "schema_version": 1,
        "pack_type": "atlas",
        "pack_id": FIXTURE_PACK_ID,
        "pack_version": "2026.11.28",
        "title": "Synthetic test atlas",
        "retrieved": "2026-11-28",
        "projection": { "kind": "equirectangular", "standard_parallel_deg": 47, "central_meridian_deg": 26, "datum": "WGS84" },
        "bounds": { "west_deg": 20, "east_deg": 32, "south_deg": 44, "north_deg": 50 },
        "boundary_convention": {
            "default_variant": "ukr",
            "variants": {
                "ukr": "Test: the peninsula belongs to Bbbia (Bbbia point of view).",
                "pol": "Test: the peninsula belongs to Bbbia (third-country point of view).",
                "defacto": "Test: the peninsula is shown under Cccstan, who controls it."
            },
            "source_policy": "Synthetic."
        },
        "relief": {
            "asset": "relief_test.i16le.bin", "mask_asset": "relief_test_mask.u8.bin",
            "cols": FIXTURE_COLS, "rows": FIXTURE_ROWS, "cell_arcsec": 3600,
            "row_order": "north_to_south", "sample_type": "int16_le", "unit": "m", "nodata": -32768,
            "mask_bits": { "1": "source tile present and elevation finite", "2": "cell centre inside land" },
            "product": "Synthetic DEM", "kind": "synthetic", "native_sampling": "1 degree",
            "release": "test", "acquisition": "none",
            "label": "Synthetic DEM (native 1°), resampled to 3600″ overview; test only",
            "tiles_expected": 72, "tiles_present": 71, "tiles_missing": ["N49_00_E031_00"]
        },
        "layers": [
            { "id": "countries_ukr", "asset": "countries_ukr.json", "geometry": "polygon", "variant": "ukr", "feature_count": 4 },
            { "id": "countries_pol", "asset": "countries_pol.json", "geometry": "polygon", "variant": "pol", "feature_count": 4 },
            { "id": "countries_defacto", "asset": "countries_defacto.json", "geometry": "polygon", "variant": "defacto", "feature_count": 4 },
            { "id": "lakes", "asset": "lakes.json", "geometry": "polygon", "feature_count": 1 },
            { "id": "rivers", "asset": "rivers.json", "geometry": "line", "feature_count": 1 },
            { "id": "places", "asset": "places.json", "geometry": "point", "feature_count": 3 }
        ],
        "sources": [
            { "id": "natural-earth", "title": "Natural Earth (test)", "version": "5.1.2", "date": "2022-05-13",
              "url": "https://example.invalid/ne", "licence": "Public domain", "credit": FIXTURE_NE_CREDIT },
            { "id": "copernicus-dem-glo90", "title": "Copernicus DEM (test)", "version": "2021", "date": "2022-05-09",
              "url": "https://example.invalid/dem", "licence": "Copernicus DEM licence", "licence_url": "https://example.invalid/licence",
              "credit": "produced using Copernicus WorldDEM-90 (test)", "doi": "10.5270/ESA-c5d3d65",
              "notice": FIXTURE_DEM_NOTICE, "extra_note": "kept" }
        ],
        "inputs": [
            { "url": "https://example.invalid/ne.zip", "bytes": 10, "sha256": "00" },
            { "url": "https://example.invalid/tile.tif", "bytes": 20, "etag": "abc" }
        ],
        "assets": assets,
        "content_hash": content_hash(assets),
    })
}

/// Write the fixture pack into `dir` (created if needed).
pub fn write_fixture_pack(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut assets = Vec::new();
    for (path, bytes) in fixture_files() {
        std::fs::write(dir.join(&path), &bytes)?;
        assets.push(AssetEntry { path, bytes: bytes.len() as u64, sha256: sha256_hex(&bytes) });
    }
    write_manifest(dir, &fixture_manifest(&assets))
}

/// Write `manifest` as `dir/manifest.json`.
pub fn write_manifest(dir: &Path, manifest: &Value) -> io::Result<()> {
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?)
}

/// Read `dir/manifest.json` as JSON.
pub fn read_manifest(dir: &Path) -> io::Result<Value> {
    serde_json::from_slice(&std::fs::read(dir.join("manifest.json"))?).map_err(io::Error::other)
}

/// Recompute the size and SHA-256 of every listed asset that exists in `dir`
/// and the content hash, so a deliberately altered copy passes the hash
/// checks. For tests on copies only.
pub fn reseal(dir: &Path) -> io::Result<()> {
    let mut manifest = read_manifest(dir)?;
    let entries: Vec<AssetEntry> = serde_json::from_value(manifest["assets"].clone()).map_err(io::Error::other)?;
    let mut resealed = Vec::with_capacity(entries.len());
    for e in entries {
        match std::fs::read(dir.join(&e.path)) {
            Ok(bytes) => {
                resealed.push(AssetEntry { bytes: bytes.len() as u64, sha256: sha256_hex(&bytes), path: e.path })
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => resealed.push(e),
            Err(err) => return Err(err),
        }
    }
    manifest["content_hash"] = json!(content_hash(&resealed));
    manifest["assets"] = serde_json::to_value(&resealed).map_err(io::Error::other)?;
    write_manifest(dir, &manifest)
}

/// Copy every file of a flat pack directory.
pub fn copy_pack(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}
