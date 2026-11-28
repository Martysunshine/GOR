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
    /// Folder of converted fields (`<profile>/areas`) searched after `exercises/`; `None` uses the default profile folder.
    fields_dir: Option<PathBuf>,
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
        AssetRoot { root: dir.into(), found_by: "explicit", fields_dir: None }
    }

    /// Locate the asset root (see the module docs for the order).
    pub fn discover(explicit: Option<&Path>) -> Result<AssetRoot, AssetRootError> {
        let mut searched = Vec::new();
        let mut consider = |dir: PathBuf, how: &'static str| -> Option<AssetRoot> {
            searched.push(format!("{} ({how})", dir.display()));
            is_asset_root(&dir).then_some(AssetRoot { root: dir, found_by: how, fields_dir: None })
        };
        if let Some(dir) = explicit {
            // An explicit choice is final: never silently fall back to another tree.
            return consider(dir.to_path_buf(), "--assets").ok_or(AssetRootError { searched });
        }
        if let Some(dir) = std::env::var_os("GOR_ASSETS")
            && let Some(found) = consider(PathBuf::from(dir), "GOR_ASSETS")
        {
            return Ok(found);
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            if let Some(found) = consider(exe_dir.join("assets"), "beside the executable") {
                return Ok(found);
            }
            for ancestor in exe_dir.ancestors().skip(1).take(4) {
                if let Some(found) = consider(ancestor.join("assets"), "build tree") {
                    return Ok(found);
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir()
            && let Some(found) = consider(cwd.join("assets"), "current directory")
        {
            return Ok(found);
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
    /// Use `dir` (`<profile>/areas`) as the place converted fields live.
    pub fn with_fields_dir(mut self, dir: impl Into<PathBuf>) -> AssetRoot {
        self.fields_dir = Some(dir.into());
        self
    }

    /// The folder of converted fields: the explicit one, else `<default profile>/areas`.
    pub fn fields_dir(&self) -> Option<PathBuf> {
        self.fields_dir.clone().or_else(|| crate::home::default_profile_dir().ok().map(|d| d.join("areas")))
    }

    /// One exercise pack by ID.
    pub fn exercise_dir(&self, exercise_id: &str) -> PathBuf {
        let bundled = self.exercises_dir().join(exercise_id);
        if bundled.is_dir() {
            return bundled;
        }
        match self.fields_dir().map(|d| d.join(exercise_id)) {
            Some(field) if field.is_dir() => field,
            _ => bundled,
        }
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
    fn converted_fields_are_found_after_the_bundled_exercises() {
        let tmp = tempfile::tempdir().unwrap();
        let (assets, fields) = (tmp.path().join("assets"), tmp.path().join("areas"));
        std::fs::create_dir_all(assets.join("exercises").join("bundled")).unwrap();
        std::fs::create_dir_all(fields.join("mine")).unwrap();
        std::fs::create_dir_all(fields.join("bundled")).unwrap();
        let root = AssetRoot::at(&assets).with_fields_dir(&fields);
        assert_eq!(root.exercise_dir("bundled"), assets.join("exercises").join("bundled"), "installed packs win");
        assert_eq!(root.exercise_dir("mine"), fields.join("mine"));
        assert_eq!(root.exercise_dir("nowhere"), assets.join("exercises").join("nowhere"));
    }

    #[test]
    fn the_repository_assets_are_found_from_a_build_tree() {
        // Test binaries live in target/<profile>/deps, below the repository root.
        let found = AssetRoot::discover(None).expect("repository assets/");
        assert!(is_asset_root(found.root()));
    }
}
