//! The desktop app must stay offline by construction and must not link the 3D worker's stack
//! (decisions D-20 and D-05): no network crate, no MuJoCo, no GL context crate in `cargo tree`.

use std::process::Command;

/// Crates `gor` must not depend on, by name. eframe's own winit is fine; the worker's
/// `glutin` and `mujoco-rs` are not.
const FORBIDDEN: &[&str] = &[
    // network (D-20)
    "reqwest",
    "ureq",
    "hyper",
    "curl",
    "isahc",
    "attohttpc",
    "surf",
    "tungstenite",
    "tokio-tungstenite",
    "native-tls",
    "rustls",
    "openssl",
    // the 3D worker's stack lives in its own process
    "mujoco-rs",
    "mujoco-rs-sys",
    "glutin",
    "glutin-winit",
    "gor-physics",
    "gor-view3d",
];

fn cargo_tree(extra: &[&str]) -> String {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let out = Command::new(env!("CARGO"))
        .args(["tree", "--offline", "--manifest-path"])
        .arg(&manifest)
        .args(["-p", "gor-app", "--prefix", "none", "--edges", "normal,build"])
        .args(extra)
        .output()
        .expect("cargo tree runs");
    assert!(out.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_app_depends_on_no_network_crate_no_mujoco_and_no_gl_context_crate() {
    let tree = cargo_tree(&[]);
    let names: std::collections::BTreeSet<&str> = tree.lines().filter_map(|l| l.split_whitespace().next()).collect();
    assert!(names.contains("gor-app") && names.contains("eframe"), "unexpected tree:\n{tree}");
    let found: Vec<&&str> = FORBIDDEN.iter().filter(|f| names.contains(**f)).collect();
    assert!(found.is_empty(), "gor-app must not depend on {found:?}; cargo tree:\n{tree}");
}

#[test]
fn the_app_draws_through_wgpu_not_opengl() {
    let tree = cargo_tree(&[]);
    let names: std::collections::BTreeSet<&str> = tree.lines().filter_map(|l| l.split_whitespace().next()).collect();
    assert!(names.contains("egui-wgpu"), "eframe should be configured with wgpu");
    assert!(!names.contains("egui_glow"), "eframe must not pull the glow (OpenGL) renderer");
}
