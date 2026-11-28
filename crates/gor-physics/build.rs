//! Makes `cargo test`, `cargo run` and a hand-copied target folder find `mujoco.dll` on Windows
//! without anybody editing `PATH`.
//!
//! `mujoco-rs` declares `links = "mujoco"` and its build script prints
//! `cargo::metadata=lib_dir=<...>/lib`, which Cargo hands to the build scripts of *direct*
//! dependents as `DEP_MUJOCO_LIB_DIR` (this crate depends on it directly, so it is set here; a
//! crate that only depends on `gor-physics` does NOT receive it and needs its own copy of this
//! script). On Windows the import library lives in `lib\` and the DLL in the sibling `bin\`. The
//! Windows loader looks next to the executable first, so the DLL is copied to:
//!
//! * `target/<profile>/`          - binaries (`cargo run`, and what gets packaged),
//! * `target/<profile>/deps/`     - unit and integration test executables (`cargo test`),
//! * `target/<profile>/examples/` - examples.
//!
//! Nothing outside the target directory is touched. On other operating systems the linker records
//! the library location itself, so the script does nothing there.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=DEP_MUJOCO_LIB_DIR");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let lib_dir = PathBuf::from(env::var_os("DEP_MUJOCO_LIB_DIR").expect(
        "mujoco-rs did not export DEP_MUJOCO_LIB_DIR (gor-physics must depend on mujoco-rs directly)",
    ));
    let dll = lib_dir
        .parent()
        .expect("the MuJoCo lib dir has a parent")
        .join("bin")
        .join("mujoco.dll");
    assert!(
        dll.is_file(),
        "mujoco.dll not found at {} (expected next to the import library; run scripts/setup to fetch MuJoCo)",
        dll.display()
    );
    println!("cargo::rerun-if-changed={}", dll.display());

    // OUT_DIR = <target>/<profile>/build/<package>-<hash>/out, for every profile and --target triple.
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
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
    println!("cargo::rustc-env=GOR_MUJOCO_DLL_SOURCE={}", dll.display());
}

fn copy_if_different(src: &Path, dst_dir: &Path) {
    let dst = dst_dir.join(src.file_name().expect("the DLL path has a file name"));
    let same = match (fs::metadata(src), fs::metadata(&dst)) {
        // `fs::copy` keeps the modification time, so an identical copy compares equal.
        (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() == b.modified().ok(),
        _ => false,
    };
    if same {
        return;
    }
    fs::create_dir_all(dst_dir).unwrap_or_else(|e| panic!("create {}: {e}", dst_dir.display()));
    // A running process keeps the DLL mapped; a failed overwrite of an identical file is harmless.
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
