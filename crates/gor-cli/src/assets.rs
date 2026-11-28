//! Finding the bundled assets without any network or configuration.
//!
//! Search order (first match wins):
//! 1. an explicit `--assets <dir>`;
//! 2. the `GOR_ASSETS` environment variable;
//! 3. `assets/` beside the executable (installed package layout);
//! 4. `assets/` in an ancestor of the executable's directory (a `cargo build`
//!    tree: `target/<profile>/gor.exe` → repository root);
//! 5. `assets/` in the current directory.
//!
//! A directory qualifies when it contains `exercises/`.

use std::path::{Path, PathBuf};

/// The located asset root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetRoot {
    root: PathBuf,
    /// How it was found, for diagnostics ("--assets", "GOR_ASSETS", ...).
    pub found_by: &'static str,
}

/// Why no asset root could be found.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "bundled assets not found (looked in: {}). Remedy: pass --assets <dir>, set GOR_ASSETS, or run from the installed package folder that contains 'assets'",
    .searched.join("; ")
)]
pub struct AssetRootError {
    pub searched: Vec<String>,
}

/// Whether `dir` looks like an asset root.
pub fn is_asset_root(dir: &Path) -> bool {
    dir.join("exercises").is_dir()
}

impl AssetRoot {
    /// Use `dir` as the root without checking it.
    pub fn at(dir: impl Into<PathBuf>) -> AssetRoot {
        AssetRoot { root: dir.into(), found_by: "explicit" }
    }

    /// Locate the asset root (see the module docs for the order).
    pub fn discover(explicit: Option<&Path>) -> Result<AssetRoot, AssetRootError> {
        let mut searched = Vec::new();
        let mut consider = |dir: PathBuf, how: &'static str| -> Option<AssetRoot> {
            searched.push(format!("{} ({how})", dir.display()));
            is_asset_root(&dir).then(|| AssetRoot { root: dir, found_by: how })
        };
        if let Some(dir) = explicit {
            // An explicit choice is final: never silently fall back to another tree.
            return consider(dir.to_path_buf(), "--assets").ok_or(AssetRootError { searched });
        }
        if let Some(dir) = std::env::var_os("GOR_ASSETS") {
            if let Some(found) = consider(PathBuf::from(dir), "GOR_ASSETS") {
                return Ok(found);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                if let Some(found) = consider(exe_dir.join("assets"), "beside the executable") {
                    return Ok(found);
                }
                for ancestor in exe_dir.ancestors().skip(1).take(4) {
                    if let Some(found) = consider(ancestor.join("assets"), "build tree") {
                        return Ok(found);
                    }
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            if let Some(found) = consider(cwd.join("assets"), "current directory") {
                return Ok(found);
            }
        }
        Err(AssetRootError { searched })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    /// The bundled regional atlas pack.
    pub fn atlas_dir(&self) -> PathBuf {
        self.root.join("atlas").join("ukraine-region")
    }
    /// Directory holding every exercise pack.
    pub fn exercises_dir(&self) -> PathBuf {
        self.root.join("exercises")
    }
    /// One exercise pack by ID.
    pub fn exercise_dir(&self, exercise_id: &str) -> PathBuf {
        self.exercises_dir().join(exercise_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_root_is_final_and_reports_what_was_searched() {
        let tmp = tempfile::tempdir().unwrap();
        let err = AssetRoot::discover(Some(tmp.path())).unwrap_err();
        assert_eq!(err.searched.len(), 1);
        assert!(err.to_string().contains("Remedy"), "{err}");

        std::fs::create_dir_all(tmp.path().join("exercises")).unwrap();
        let found = AssetRoot::discover(Some(tmp.path())).unwrap();
        assert_eq!(found.root(), tmp.path());
        assert_eq!(found.found_by, "--assets");
        assert_eq!(found.exercise_dir("ridge-road"), tmp.path().join("exercises").join("ridge-road"));
        assert_eq!(found.atlas_dir(), tmp.path().join("atlas").join("ukraine-region"));
    }

    #[test]
    fn the_repository_assets_are_found_from_a_build_tree() {
        // Test binaries live in target/<profile>/deps, below the repository root.
        let found = AssetRoot::discover(None).expect("repository assets/");
        assert!(is_asset_root(found.root()));
    }
}
