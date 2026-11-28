//! Shared helpers for the integration tests: where the committed pack lives,
//! one loaded copy of its world, and a few independent geometry helpers (the
//! tests deliberately do not reuse the generator's own maths).
#![allow(dead_code)]

use gor_core::geom::PointMm;
use gor_core::route::Route;
use gor_core::world::World;
use gor_exercise::ExercisePack;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The repository root, found from this crate's manifest directory.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/gor-exercise is two levels below the root")
        .to_path_buf()
}

pub fn pack_dir() -> PathBuf {
    repo_root().join("assets").join("exercises").join("ridge-road")
}

pub fn exercises_dir() -> PathBuf {
    repo_root().join("assets").join("exercises")
}

pub fn fixture_path() -> PathBuf {
    repo_root().join("fixtures").join("orientation").join("valley-yard.json")
}

pub fn fixture() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(fixture_path()).expect("the orientation fixture is committed"))
        .expect("fixture is JSON")
}

pub fn pack() -> &'static ExercisePack {
    static PACK: OnceLock<ExercisePack> = OnceLock::new();
    PACK.get_or_init(|| ExercisePack::open(&pack_dir()).expect("the committed pack opens"))
}

/// The baseline world of the committed pack, loaded once per test binary.
pub fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| pack().load_world().expect("the committed pack loads"))
}

pub fn route() -> &'static Route {
    world().routes.values().next().expect("the world has a route")
}

/// Shortest distance from `p` to the polyline, in millimetres (floating point; tests only).
pub fn distance_to_route_mm(route: &Route, p: PointMm) -> f64 {
    let (px, py) = (p.x_mm as f64, p.y_mm as f64);
    route
        .vertices()
        .windows(2)
        .map(|w| {
            let (ax, ay) = (w[0].x_mm as f64, w[0].y_mm as f64);
            let (dx, dy) = (w[1].x_mm as f64 - ax, w[1].y_mm as f64 - ay);
            let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
        })
        .fold(f64::MAX, f64::min)
}

/// SHA-256 of every file under `root`, keyed by `/`-separated relative path.
pub fn hash_tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).expect("directory is readable") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.insert(rel, gor_core::canon::sha256_hex(&std::fs::read(&path).expect("file is readable")));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Copy a directory tree.
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
