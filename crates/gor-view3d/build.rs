//! Makes `cargo run`, `cargo test` and a hand-copied target folder all find `mujoco.dll`.
//!
//! `mujoco-rs` declares `links = "mujoco"` and its build script prints
//! `cargo::metadata=lib_dir=<...>/lib`, which Cargo hands to the build scripts of *direct*
//! dependents as `DEP_MUJOCO_LIB_DIR`. On Windows the import library lives in `lib\` and the DLL
//! in the sibling `bin\`. The Windows loader looks next to the executable first, so the DLL is
//! copied to:
//!
//! * `target/<profile>/`       - binaries (`cargo run`, and what gets packaged),
//! * `target/<profile>/deps/`  - unit and integration test executables (`cargo test`),
//! * `target/<profile>/examples/` - examples.
//!
//! Nothing outside the target directory is touched and no PATH tweaking is needed.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=DEP_MUJOCO_LIB_DIR");
    println!("cargo::rerun-if-env-changed=MUJOCO_DYNAMIC_LINK_DIR");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // DEP_MUJOCO_LIB_DIR only reaches *direct* dependents of mujoco-rs; a crate further down the
    // dependency chain falls back to the variable that told mujoco-rs where the import library is.
    let lib_dir = PathBuf::from(
        env::var_os("DEP_MUJOCO_LIB_DIR")
            .or_else(|| env::var_os("MUJOCO_DYNAMIC_LINK_DIR"))
            .expect("neither DEP_MUJOCO_LIB_DIR nor MUJOCO_DYNAMIC_LINK_DIR is set"),
    );
    let dll = lib_dir
        .parent()
        .expect("lib dir has a parent")
        .join("bin")
        .join("mujoco.dll");
    assert!(dll.is_file(), "mujoco.dll not found at {}", dll.display());
    println!("cargo::rerun-if-changed={}", dll.display());

    // OUT_DIR = <target>/<profile>/build/<pkg>-<hash>/out for every profile and --target triple.
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let profile_dir = out_dir
        .ancestors()
        .nth(3)
        .expect("OUT_DIR has the usual depth")
        .to_path_buf();

    for dir in [
        profile_dir.clone(),
        profile_dir.join("deps"),
        profile_dir.join("examples"),
    ] {
        copy_if_different(&dll, &dir);
    }
    // Lets the crate print where the DLL came from (useful in error messages).
    println!(
        "cargo::rustc-env=GOR_VIEW3D_MUJOCO_DLL_SOURCE={}",
        dll.display()
    );
}

fn copy_if_different(src: &Path, dst_dir: &Path) {
    let dst = dst_dir.join(src.file_name().unwrap());
    let same = match (fs::metadata(src), fs::metadata(&dst)) {
        (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() <= b.modified().ok(),
        _ => false,
    };
    if same {
        return;
    }
    fs::create_dir_all(dst_dir).unwrap_or_else(|e| panic!("create {}: {e}", dst_dir.display()));
    // A running worker keeps the DLL mapped; a failed overwrite of an identical file is harmless.
    if let Err(e) = fs::copy(src, &dst) {
        if !dst.is_file() {
            panic!("copy {} -> {}: {e}", src.display(), dst.display());
        }
        println!(
            "cargo::warning=could not refresh {} ({e}); keeping the existing copy",
            dst.display()
        );
    }
}
