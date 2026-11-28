//! The store handle: opening a profile directory, recovery, quarantine, paths.

use crate::error::{StoreError, parse_id};
use crate::fs::{
    FaultInjector, atomic_write, find_temps, is_stale_temp, read_bytes, rename_with_retry,
};
use gor_core::ids::{ExerciseId, PlanId, ProfileId, RevisionId, RunId};
use serde_json::Value;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The layout version of the profile directory (`store.json`).
pub const STORE_FORMAT: u32 = 1;

/// Name of the directory unreadable files are moved into on request.
pub const QUARANTINE_DIR: &str = "quarantine";

/// The five files of a run directory.
const RUN_FILES: [&str; 5] = [
    gor_sim::MANIFEST_FILE,
    gor_sim::EVENTS_FILE,
    gor_sim::OBSERVATIONS_FILE,
    gor_sim::STATES_FILE,
    gor_sim::SUMMARY_FILE,
];

/// What [`Store::open`] found and did. Paths are relative to the profile
/// directory, written with `/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Temp files and temp run directories left by an interrupted save, now removed.
    pub removed_temps: Vec<String>,
    /// Stale temps that could not be removed (still locked by something).
    pub could_not_remove: Vec<String>,
    /// Incomplete run directories moved into `quarantine/` (never deleted).
    pub quarantined: Vec<String>,
    /// Drafts (`<exercise>/<draft>`) whose journal ended in a partial line.
    /// They are only reported here; the partial line is dropped when the draft
    /// is recovered or reopened.
    pub torn_drafts: Vec<String>,
}

impl RecoveryReport {
    /// Whether opening changed or found anything.
    pub fn is_clean(&self) -> bool {
        self.removed_temps.is_empty()
            && self.could_not_remove.is_empty()
            && self.quarantined.is_empty()
            && self.torn_drafts.is_empty()
    }
}

/// A handle on one profile directory. Cheap to clone; every operation reads
/// and writes the directory directly, so any number of handles may coexist.
#[derive(Clone, Debug)]
pub struct Store {
    pub(crate) root: PathBuf,
    pub(crate) faults: FaultInjector,
    recovery: RecoveryReport,
}

impl Store {
    /// Open (creating if needed) the profile directory `dir`, honouring the
    /// `GOR_FAULT` environment variable, and run recovery.
    pub fn open(dir: impl AsRef<Path>) -> Result<Store, StoreError> {
        Self::open_with(dir, FaultInjector::from_env()?)
    }

    /// [`Store::open`] with an explicit fault injector (tests never set environment variables).
    pub fn open_with(dir: impl AsRef<Path>, faults: FaultInjector) -> Result<Store, StoreError> {
        let root = dir.as_ref().to_path_buf();
        fs::create_dir_all(&root)
            .map_err(|e| StoreError::io("create profile directory", &root, e))?;
        let mut store = Store {
            root,
            faults,
            recovery: RecoveryReport::default(),
        };
        store.check_or_create_marker()?;
        store.recovery = store.recover();
        Ok(store)
    }

    /// The same directory, saving with a different fault injector.
    pub fn with_faults(&self, faults: FaultInjector) -> Store {
        Store {
            faults,
            ..self.clone()
        }
    }

    /// The profile directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What recovery did when this handle was opened.
    pub fn recovery(&self) -> &RecoveryReport {
        &self.recovery
    }

    fn marker_path(&self) -> PathBuf {
        self.root.join("store.json")
    }

    fn check_or_create_marker(&self) -> Result<(), StoreError> {
        let path = self.marker_path();
        match fs::read(&path) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|e| StoreError::corrupt(&path, format!("not readable JSON: {e}")))?;
                let found = value
                    .get("store_format")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        StoreError::corrupt(&path, "it has no whole-number store_format")
                    })?;
                if found == u64::from(STORE_FORMAT) {
                    Ok(())
                } else {
                    Err(StoreError::UnsupportedSchema {
                        path,
                        found,
                        supported: STORE_FORMAT,
                    })
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let text = format!("{{\"store_format\":{STORE_FORMAT}}}\n");
                // Two handles opening a fresh directory together write identical bytes.
                atomic_write(&path, text.as_bytes(), |_| Ok(()), &FaultInjector::none())
            }
            Err(e) => Err(StoreError::io("read", &path, e)),
        }
    }

    // -----------------------------------------------------------------
    // Paths. Every ID is a validated gor_core::ids type, so a path built
    // here can only contain `[a-z0-9._-]` components that are not `.`/`..`
    // and not Windows device names.
    // -----------------------------------------------------------------

    pub(crate) fn revisions_root(&self) -> PathBuf {
        self.root.join("revisions")
    }
    pub(crate) fn revisions_dir(&self, exercise: &ExerciseId) -> PathBuf {
        self.revisions_root().join(exercise.as_str())
    }
    pub(crate) fn revision_path(&self, exercise: &ExerciseId, revision: &RevisionId) -> PathBuf {
        self.revisions_dir(exercise)
            .join(format!("{revision}.json"))
    }
    pub(crate) fn head_path(&self, exercise: &ExerciseId) -> PathBuf {
        self.revisions_dir(exercise).join("HEAD")
    }
    pub(crate) fn drafts_root(&self) -> PathBuf {
        self.root.join("drafts")
    }
    pub(crate) fn profiles_root(&self) -> PathBuf {
        self.root.join("profiles")
    }
    pub(crate) fn profile_dir(&self, profile: &ProfileId) -> PathBuf {
        self.profiles_root().join(profile.as_str())
    }
    pub(crate) fn plans_dir(&self) -> PathBuf {
        self.root.join("plans")
    }
    pub(crate) fn plan_path(&self, plan: &PlanId) -> PathBuf {
        self.plans_dir().join(format!("{plan}.json"))
    }
    pub(crate) fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }
    pub(crate) fn run_dir(&self, run: &RunId) -> PathBuf {
        self.runs_dir().join(run.as_str())
    }

    /// Exercises that have at least one stored revision, in ID order.
    pub fn list_exercises(&self) -> Result<Vec<ExerciseId>, StoreError> {
        let mut out = Vec::new();
        for name in dir_names(&self.revisions_root(), true)? {
            if let Ok(id) = name.parse::<ExerciseId>() {
                out.push(id);
            }
        }
        out.sort();
        Ok(out)
    }

    // -----------------------------------------------------------------
    // Recovery and quarantine
    // -----------------------------------------------------------------

    fn relative(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Remove stale temps, quarantine incomplete run directories, report torn
    /// drafts. Never touches a committed revision, plan, profile or run.
    fn recover(&self) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        for (path, is_dir) in find_temps(&self.root) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !is_stale_temp(&name) {
                continue;
            }
            let removed = if is_dir {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            match removed {
                Ok(()) => report.removed_temps.push(self.relative(&path)),
                Err(_) => report.could_not_remove.push(self.relative(&path)),
            }
        }

        // A run directory appears only by an atomic rename of a complete one.
        // One with a file missing was damaged from outside: set it aside.
        if let Ok(names) = dir_names(&self.runs_dir(), true) {
            for name in names {
                let dir = self.runs_dir().join(&name);
                if RUN_FILES.iter().any(|f| !dir.join(f).is_file()) && self.quarantine(&dir).is_ok()
                {
                    report.quarantined.push(self.relative(&dir));
                }
            }
        }

        report.torn_drafts = self.find_torn_drafts();
        report
    }

    /// Move a file or directory that cannot be read into `quarantine/`. The
    /// store never does this by itself for revisions, plans, profiles or
    /// drafts; the operator asks, after reading the error that named the path.
    /// Nothing is ever deleted. Returns the new location.
    pub fn quarantine(&self, path: &Path) -> Result<PathBuf, StoreError> {
        let rel = path
            .strip_prefix(&self.root)
            .map_err(|_| StoreError::Refused {
                detail: format!(
                    "{} is not inside the profile directory {}",
                    path.display(),
                    self.root.display()
                ),
            })?;
        let mut parts = Vec::new();
        for c in rel.components() {
            match c {
                Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
                _ => {
                    return Err(StoreError::Refused {
                        detail: format!(
                            "{} is not a plain path inside the profile directory",
                            path.display()
                        ),
                    });
                }
            }
        }
        if parts.is_empty() {
            return Err(StoreError::Refused {
                detail: "the profile directory itself cannot be quarantined".into(),
            });
        }
        if parts[0] == QUARANTINE_DIR {
            return Err(StoreError::Refused {
                detail: format!("{} is already in quarantine", path.display()),
            });
        }
        if parts.len() == 1 && parts[0] == "store.json" {
            return Err(StoreError::Refused {
                detail: "store.json marks the directory as a store and cannot be quarantined"
                    .into(),
            });
        }
        if !path.exists() {
            return Err(StoreError::not_found("the file to quarantine", path));
        }
        let qdir = self.root.join(QUARANTINE_DIR);
        fs::create_dir_all(&qdir).map_err(|e| StoreError::io("create", &qdir, e))?;
        let base = parts.join("__");
        for n in 1..10_000u32 {
            let dest = qdir.join(format!("{base}.q{n}"));
            if dest.exists() {
                continue;
            }
            rename_with_retry(path, &dest)
                .map_err(|e| StoreError::io("move to quarantine", path, e))?;
            return Ok(dest);
        }
        Err(StoreError::Refused {
            detail: "quarantine holds too many copies of this name".into(),
        })
    }
}

/// Names of the entries of `dir` (directories only when `dirs_only`), sorted.
/// A missing directory is an empty listing; dot-names (temps) are skipped.
pub(crate) fn dir_names(dir: &Path, dirs_only: bool) -> Result<Vec<String>, StoreError> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(StoreError::io("list", dir, e)),
    };
    let mut names = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| StoreError::io("list", dir, e))?;
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir != dirs_only {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Read a text file that holds a single ID (`HEAD`).
pub(crate) fn read_id_file<T>(path: &Path, field: &'static str) -> Result<Option<T>, StoreError>
where
    T: std::str::FromStr<Err = gor_core::ids::IdError>,
{
    let bytes = match read_bytes(path, field) {
        Ok(b) => b,
        Err(StoreError::NotFound { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| StoreError::corrupt(path, format!("not UTF-8 text: {e}")))?;
    parse_id::<T>(field, text.trim())
        .map(Some)
        .map_err(|e| StoreError::corrupt(path, e.to_string()))
}
