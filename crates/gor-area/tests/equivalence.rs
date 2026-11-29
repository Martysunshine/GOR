//! Offline equivalence of `gor-area` with the committed Python-generated pack `ukraine-fastiv-power`,
//! built from the cached raw data in `tools/area-prep/cache/ukraine-fastiv-power` (skipped with a message
//! when the cache is absent). Also runs the real binary with `--progress json` and checks the lines.

use gor_core::entity::EntityKind;
use gor_core::geom::PointMm;
use gor_core::terrain::SampleIx;
use gor_exercise::ExercisePack;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

const ID: &str = "ukraine-fastiv-power";

fn cache() -> Option<PathBuf> {
    let c = root().join("tools/area-prep/cache").join(ID);
    (c.join("dem/Copernicus_DSM_COG_10_N50_00_E029_00_DEM.tif").exists() && c.join("osm/roads.json").exists()).then_some(c)
}

#[test]
fn rust_pack_matches_the_committed_python_pack() {
    let Some(cache) = cache() else {
        eprintln!("SKIPPED: tools/area-prep/cache/{ID} is absent (the raw Fastiv data is git-ignored)");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join(ID);
    let o = Command::new(env!("CARGO_BIN_EXE_gor-area"))
        .args(["build", "--offline", "--id", ID, "--title", "Fastiv power line (Ukraine, real terrain)"])
        // The cached Python-era data has no map-layer classes: build without layers (offline), and keep the raw surface
        // model as terrain like the Python tool did.
        .args(["--bbox", "29.877,50.052,29.9565,50.1035", "--progress", "json", "--no-layers", "--surface-terrain", "--cache-dir"])
        .arg(&cache)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Progress protocol: stdout is JSON lines only, steps from the documented set, ending in `done`.
    let allowed = ["plan", "dem", "osm-power", "osm-buildings", "osm-roads", "build-terrain", "build-world", "write", "verify", "done", "error"];
    let lines: Vec<Value> = String::from_utf8(o.stdout).unwrap().lines().map(|l| serde_json::from_str(l).expect(l)).collect();
    assert!(lines.iter().all(|v| allowed.contains(&v["step"].as_str().unwrap())));
    assert_eq!(lines.last().unwrap()["step"], "done");
    assert_eq!(lines.last().unwrap()["requests"], 0);
    assert!(lines.iter().filter(|v| v["step"] != "done").all(|v| v["done"].is_u64() && v["total"].is_u64() && v["detail"].is_string()));

    let py = ExercisePack::open(&root().join("assets/exercises").join(ID)).unwrap();
    let rs = ExercisePack::open(&out).unwrap();
    rs.verify().unwrap();
    let (wp, wr) = (py.load_world().unwrap(), rs.load_world().unwrap());
    assert_eq!(py.manifest().chunks, rs.manifest().chunks);
    assert_eq!(py.manifest().chunk_spec, rs.manifest().chunk_spec);
    let (gp, gr) = (py.manifest().geo_source.as_ref().unwrap(), rs.manifest().geo_source.as_ref().unwrap());
    assert_eq!((gp.origin_lon_e7, gp.origin_lat_e7, gp.west_e7, gp.south_e7), (gr.origin_lon_e7, gr.origin_lat_e7, gr.west_e7, gr.south_e7));
    assert_eq!(gp.attribution, gr.attribution, "the licence strings are identical");

    let count = |w: &gor_core::world::World, p: &str| w.entities.keys().filter(|k| k.as_str().starts_with(p)).count();
    let (tp, tr) = (count(&wp, "tower-"), count(&wr, "tower-"));
    let (bp, br) = (count(&wp, "bldg-"), count(&wr, "bldg-"));
    eprintln!("towers python {tp} rust {tr}; buildings python {bp} rust {br}; poles python {} rust {}", count(&wp, "pole-"), count(&wr, "pole-"));
    assert!((tp as f64 - tr as f64).abs() <= 0.02 * tp as f64);
    assert!((bp as f64 - br as f64).abs() <= 0.02 * bp as f64);

    // Every Python tower is within 1 m of the Rust tower with the same OSM id.
    let mut worst_mm = 0.0f64;
    for (id, e) in wp.entities.iter().filter(|(k, _)| k.as_str().starts_with("tower-")) {
        let r = wr.entities.get(id).unwrap_or_else(|| panic!("{id} missing"));
        worst_mm = worst_mm.max(((e.pos.x_mm - r.pos.x_mm) as f64).hypot((e.pos.y_mm - r.pos.y_mm) as f64));
    }
    eprintln!("worst tower offset {worst_mm} mm");
    assert!(worst_mm <= 1000.0);

    // Terrain: within 1 quantum for >= 99% of samples, within 3 everywhere.
    let spec = *wp.terrain.spec();
    let (mut total, mut within1, mut worst) = (0u64, 0u64, 0i16);
    for cx in wp.terrain.chunk_ids().collect::<Vec<_>>() {
        let o = spec.chunk_origin_sample(cx);
        for j in 0..=i64::from(spec.cells_per_side) {
            for i in 0..=i64::from(spec.cells_per_side) {
                let s = SampleIx::new(o.i + i, o.j + j);
                let d = (wp.terrain.height_q(s).unwrap() - wr.terrain.height_q(s).unwrap()).abs();
                total += 1;
                within1 += u64::from(d <= 1);
                worst = worst.max(d);
            }
        }
    }
    eprintln!("terrain: {within1}/{total} samples within 1 quantum, worst {worst} quanta");
    assert!(within1 as f64 >= 0.99 * total as f64 && worst <= 3);

    // Route length within 2%.
    let (rp, rr) = (wp.routes.values().next().unwrap(), wr.routes.values().next().unwrap());
    eprintln!("route python {} m rust {} m, segments {} / {}", rp.length_um() / 1_000_000, rr.length_um() / 1_000_000, rp.segments().len(), rr.segments().len());
    assert!((rp.length_um() - rr.length_um()).abs() as f64 <= 0.02 * rp.length_um() as f64);

    // Air path: same towers in the same order (same OSM way) and >= 40 m clearance sampled every 16 m.
    let (ap, ar) = (wp.air_paths.values().next().unwrap(), wr.air_paths.values().next().unwrap());
    assert_eq!(ap.waypoints().len(), ar.waypoints().len());
    for (a, b) in ap.waypoints().iter().zip(ar.waypoints()) {
        assert!(((a.pos.x_mm - b.pos.x_mm) as f64).hypot((a.pos.y_mm - b.pos.y_mm) as f64) <= 1000.0);
        assert!(wr.entities.values().any(|e| e.kind == EntityKind::UtilityTower && e.pos == b.pos.xy()));
    }
    let summary: Value = serde_json::from_slice(&std::fs::read(dir.path().join(format!("{ID}.summary.json"))).unwrap()).unwrap();
    assert_eq!(summary["air_path"]["osm_way"], 364_533_587);
    let wps = ar.waypoints();
    let mut min_clear = i64::MAX;
    for leg in 0..wps.len() - 1 {
        let (a, b) = (wps[leg].pos, wps[leg + 1].pos);
        let len = (((b.x_mm - a.x_mm) as f64).hypot((b.y_mm - a.y_mm) as f64)).max(1.0);
        let steps = (len / 16_000.0).ceil() as i64;
        for s in 0..=steps {
            let f = s as f64 / steps as f64;
            let (x, y) = (a.x_mm + ((b.x_mm - a.x_mm) as f64 * f).round() as i64, a.y_mm + ((b.y_mm - a.y_mm) as f64 * f).round() as i64);
            let z = a.z_mm + ((b.z_mm - a.z_mm) as f64 * f).round() as i64;
            min_clear = min_clear.min(z - wr.ground_z_mm(PointMm::new(x, y)).unwrap());
        }
    }
    eprintln!("air path: {} waypoints, min clearance {min_clear} mm", wps.len());
    assert!(min_clear >= 40_000);
}
