//! Audits of the crate itself: it stays free of windowing, MuJoCo and network
//! crates (decision D-20 and the lane rules), and nothing it prints depends on
//! hash-map iteration order.

mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Crates `gor-cli` and `gor-headless` must never depend on, directly or not.
/// A name matches when it equals an entry or starts with `<entry>-` / `<entry>_`.
const FORBIDDEN: [&str; 19] = [
    // windowing and rendering
    "winit",
    "eframe",
    "egui",
    "glutin",
    "wgpu",
    // physics
    "mujoco",
    // network (D-20 and the lane brief)
    "reqwest",
    "ureq",
    "hyper",
    "native-tls",
    "rustls",
    "openssl",
    "curl",
    "isahc",
    "attohttpc",
    "surf",
    "tungstenite",
    "tokio-tungstenite",
    "tokio",
];

fn is_forbidden(name: &str) -> Option<&'static str> {
    FORBIDDEN.iter().copied().find(|f| name == *f || name.starts_with(&format!("{f}-")) || name.starts_with(&format!("{f}_")))
}

/// `cargo tree` output as crate names.
fn dependency_names(extra: &[&str]) -> Vec<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let output = Command::new(cargo)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "-p", "gor-cli", "--offline", "--prefix", "none", "--target", "all"])
        .args(extra)
        .output()
        .expect("cargo tree runs");
    assert!(
        output.status.success(),
        "cargo tree failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut names: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect();
    names.sort();
    names.dedup();
    names
}

#[test]
fn gor_cli_depends_on_no_windowing_mujoco_or_network_crate() {
    // Normal, build and dev edges, for every target.
    let names = dependency_names(&[]);
    assert!(names.contains(&"gor-cli".to_string()), "{names:?}");
    // It really does use the crates this lane added (so the audit sees them).
    for expected in ["gor-store", "gor-scenario", "gor-analysis", "gor-bundle", "gor-sim", "clap"] {
        assert!(names.iter().any(|n| n == expected), "{expected} is not in the tree: {names:?}");
    }
    let bad: Vec<String> =
        names.iter().filter_map(|n| is_forbidden(n).map(|f| format!("{n} (matches '{f}')"))).collect();
    assert!(bad.is_empty(), "gor-cli must stay free of windowing, MuJoCo and network crates, but depends on: {bad:?}");
}

#[test]
fn the_audit_itself_can_tell_a_forbidden_crate_from_an_allowed_one() {
    for bad in ["winit", "eframe", "egui", "egui-wgpu", "glutin", "mujoco-rs", "wgpu", "wgpu-core", "reqwest", "ureq", "hyper", "hyper-util", "native-tls", "rustls", "rustls-pki-types", "openssl", "openssl-sys"] {
        assert!(is_forbidden(bad).is_some(), "{bad}");
    }
    for good in ["gor-store", "gor-bundle", "zip", "serde_json", "clap", "tempfile", "windows-sys", "sha2", "surface"] {
        assert!(is_forbidden(good).is_none(), "{good}");
    }
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_sources_use_ordered_collections_and_no_network_api() {
    let mut files = Vec::new();
    rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(files.len() >= 15, "{files:?}");
    let banned = ["HashMap", "HashSet", "std::net", "TcpStream", "UdpSocket", "TcpListener", "reqwest", "ureq::", "hyper::"];
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for token in banned {
            assert!(!text.contains(token), "{} mentions '{token}': printed lists must come from ordered collections", file.display());
        }
    }
}

fn ids_and_versions(list: &str) -> Vec<(String, u32)> {
    list.lines()
        .map(|l| {
            let mut parts = l.split_whitespace();
            let id = parts.next().unwrap().to_string();
            let version = parts.next().unwrap().trim_start_matches('v').parse().unwrap();
            (id, version)
        })
        .collect()
}

#[test]
fn printed_lists_are_sorted() {
    let f = fixture();
    let home = temp_home();

    // Profiles: several IDs created out of order, two versions of one.
    gor(home.path(), &["profile", "install-builtin"]).ok();
    for new_id in ["zulu-copy", "alpha-copy", "mike-copy"] {
        gor(home.path(), &["profile", "duplicate", "valley-rover-v1", new_id]).ok();
    }
    let faster = home.path().join("faster.json");
    let text = gor(home.path(), &["profile", "show", "mike-copy", "--json"]).ok().out;
    std::fs::write(&faster, text.replace("\"cruise_m_per_s\": 6", "\"cruise_m_per_s\": 7")).unwrap();
    gor(home.path(), &["profile", "save", faster.to_str().unwrap()]).ok();
    let list = gor(home.path(), &["profile", "list"]).ok();
    let entries = ids_and_versions(&list.out);
    assert_eq!(entries.len(), 6, "{}", list.out);
    let mut sorted = entries.clone();
    sorted.sort();
    assert_eq!(entries, sorted, "profile list is sorted by id, then version:\n{}", list.out);
    let installed = gor(home.path(), &["profile", "install-builtin"]).ok();
    let installed_ids: Vec<&str> = installed.out.lines().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(installed_ids, ["ridge-camera-v1", "valley-rover-v1"]);

    // Runs named in an error come out sorted, however they were created.
    for name in ["zz-run", "aa-run", "mm-run"] {
        copy_dir(&f.baseline_dir, &home.path().join("runs").join(name));
    }
    let err = gor(home.path(), &["replay", "nothing-here"]).code(1).err;
    assert!(err.contains("stored runs: aa-run, mm-run, zz-run"), "{err}");

    // The table of event kinds in counts.json is written in key order.
    let counts = std::fs::read_to_string(golden_dir().join("counts.json")).unwrap();
    let mut keys_seen = 0;
    let mut in_block = false;
    let mut keys: Vec<String> = Vec::new();
    for line in counts.lines() {
        let t = line.trim();
        if t.starts_with("\"events_by_kind\"") {
            in_block = true;
            keys.clear();
        } else if in_block && t.starts_with('}') {
            let mut sorted = keys.clone();
            sorted.sort();
            assert_eq!(keys, sorted, "events_by_kind keys are sorted");
            keys_seen += 1;
            in_block = false;
        } else if in_block {
            keys.push(t.split('"').nth(1).unwrap().to_string());
        }
    }
    assert_eq!(keys_seen, 2);

    // Output is repeatable: the same command prints the same bytes.
    let a = gor(&f.home, &["compare", BASELINE_RUN_ID, AFTER_RUN_ID, "--demo-answers"]).ok().out;
    let b = gor(&f.home, &["compare", BASELINE_RUN_ID, AFTER_RUN_ID, "--demo-answers"]).ok().out;
    assert_eq!(a, b);
    let e1 = gor(&f.home, &["replay", AFTER_RUN_ID, "--events"]).ok().out;
    let e2 = gor(&f.home, &["replay", AFTER_RUN_ID, "--events"]).ok().out;
    assert_eq!(e1, e2);
}
