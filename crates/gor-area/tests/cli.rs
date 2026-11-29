//! The binary: usage errors (exit 2), `plan` without network, `verify`, and refusal messages.

use std::process::Command;

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_gor-area")).args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn usage_errors_exit_2_and_name_the_limit() {
    let (c, _, e) = run(&["build", "--id", "x", "--title", "t", "--centre", "49.2,28.5", "--size-km", "13"]);
    assert_eq!(c, 2, "{e}");
    assert!(e.contains("12"), "{e}");
    let (c, _, e) = run(&["build", "--id", "x", "--title", "t", "--bbox", "21,50,21.05,50.05"]);
    assert_eq!(c, 2);
    assert!(e.contains("not inside Ukraine"), "{e}");
    let (c, _, e) = run(&["build", "--id", "x", "--title", "t"]);
    assert_eq!(c, 2);
    assert!(e.contains("no area given"), "{e}");
    assert_eq!(run(&["nonsense"]).0, 2);
    // In json mode the error is a JSON line on stdout.
    let (c, o, _) = run(&["build", "--id", "x", "--title", "t", "--centre", "55,28.5", "--progress", "json"]);
    assert_eq!(c, 2);
    let v: serde_json::Value = serde_json::from_str(o.lines().last().unwrap()).unwrap();
    assert_eq!(v["step"], "error");
    assert!(v["message"].is_string() && v["remedy"].is_string());
}

#[test]
fn plan_prints_tiles_and_classes_without_network() {
    let (c, o, e) = run(&["plan", "--centre", "49.2330,28.4680", "--size-km", "5"]);
    assert_eq!(c, 0, "{e}");
    assert!(o.contains("Copernicus_DSM_COG_10_N49_00_E028_00_DEM") && o.contains("buildings") && o.contains("estimated download"), "{o}");
    let (c, o, _) = run(&["plan", "--centre", "49.2330,28.4680", "--json"]);
    assert_eq!(c, 0);
    let v: serde_json::Value = serde_json::from_str(&o).unwrap();
    assert_eq!(v["osm_classes"].as_array().unwrap().len(), 12, "8 pack classes and 4 map-layer classes");
    assert!(v["osm_classes"].as_array().unwrap().iter().any(|c| c["class"] == "landcover"));
}

#[test]
fn offline_without_a_cache_fails_with_exit_1_naming_the_tile_and_verify_rejects_a_missing_pack() {
    let d = tempfile::tempdir().unwrap();
    let out = d.path().join("p");
    let cache = d.path().join("c");
    let (c, _, e) = run(&[
        "build", "--offline", "--id", "x", "--title", "t", "--centre", "49.2330,28.4680", "--cache-dir",
        cache.to_str().unwrap(), "--out", out.to_str().unwrap(),
    ]);
    assert_eq!(c, 1);
    assert!(e.contains("--offline") && e.contains("N49_00_E028"), "{e}");
    assert!(!out.exists());
    let (c, _, e) = run(&["verify", d.path().join("nope").to_str().unwrap()]);
    assert_eq!(c, 1);
    assert!(e.contains("manifest.json"), "{e}");
}
