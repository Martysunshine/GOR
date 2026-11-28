//! The atomic write primitive and the fault hook that tests it.
//!
//! `atomic_write` is the only way the store replaces a committed file:
//!
//! 1. create the parent directories;
//! 2. write the bytes to a uniquely named temp file in the **same directory**
//!    (`.<name>.tmp-<pid>-<n>`, never matching a committed name) and `sync_all` it;
//! 3. **re-read the temp file** and run the caller's validation on what is on
//!    disk, not on what was meant to be written;
//! 4. `rename` it over the target (on Windows `rename` replaces an existing
//!    file; sharing violations are retried a few times with a short back-off);
//! 5. sync the directory where the platform allows it.
//!
//! On any failure the temp file is removed and the old target is byte-identical.
//! The one deliberate exception is the fault hook: it stops *after* the temp
//! file exists, leaving it behind exactly as a crash would, so recovery on the
//! next open can be tested.

use crate::error::StoreError;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The environment variable read by [`FaultInjector::from_env`].
pub const FAULT_ENV: &str = "GOR_FAULT";

/// How many times a rename blocked by a sharing violation is attempted.
const RENAME_ATTEMPTS: u32 = 5;

/// A point at which a save is deliberately stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Stop right after the temp file is written and synced.
    SaveAfterTemp,
    /// Stop after the temp file has been re-read and validated, before the rename.
    SaveAfterValidate,
}

impl Fault {
    /// The `GOR_FAULT` spelling.
    pub fn key(self) -> &'static str {
        match self {
            Fault::SaveAfterTemp => "save_after_temp",
            Fault::SaveAfterValidate => "save_after_validate",
        }
    }

    fn from_key(key: &str) -> Option<Fault> {
        match key {
            "save_after_temp" => Some(Fault::SaveAfterTemp),
            "save_after_validate" => Some(Fault::SaveAfterValidate),
            _ => None,
        }
    }
}

/// Where (if anywhere) saves are stopped on purpose. Passed around by value so
/// tests never touch the process-wide environment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FaultInjector {
    fault: Option<Fault>,
}

impl FaultInjector {
    /// No fault.
    pub const fn none() -> Self {
        Self { fault: None }
    }

    /// Stop saves at `fault`.
    pub const fn at(fault: Fault) -> Self {
        Self { fault: Some(fault) }
    }

    /// Read `GOR_FAULT`. Unset or empty means no fault; an unknown value is an error.
    pub fn from_env() -> Result<Self, StoreError> {
        match std::env::var(FAULT_ENV) {
            Ok(value) => Self::parse(Some(&value)),
            Err(std::env::VarError::NotPresent) => Ok(Self::none()),
            Err(std::env::VarError::NotUnicode(raw)) => Err(StoreError::BadFault {
                value: raw.to_string_lossy().into_owned(),
            }),
        }
    }

    /// Interpret the text of `GOR_FAULT` (`None` or empty: no fault).
    pub fn parse(value: Option<&str>) -> Result<Self, StoreError> {
        match value {
            None | Some("") => Ok(Self::none()),
            Some(v) => Fault::from_key(v)
                .map(Self::at)
                .ok_or_else(|| StoreError::BadFault {
                    value: v.to_string(),
                }),
        }
    }

    /// The configured fault.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    pub(crate) fn hits(&self, point: Fault) -> bool {
        self.fault == Some(point)
    }
}

// ---------------------------------------------------------------------------
// Temp names
// ---------------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// File names of temp files and directories this process is writing right now.
/// Recovery never removes these, which is what lets a second `Store::open` in
/// the same process run while a save is in flight.
static ACTIVE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Registers a temp name as in use until dropped.
pub(crate) struct ActiveTemp(String);

impl ActiveTemp {
    pub(crate) fn new(name: &str) -> Self {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string());
        ActiveTemp(name.to_string())
    }
}

impl Drop for ActiveTemp {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// A fresh temp name for `target_name`: `.<target>.tmp-<pid>-<n>`.
pub(crate) fn temp_name(target_name: &str) -> String {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(".{target_name}.tmp-{}-{n}", std::process::id())
}

/// If `file_name` is a temp name, the process ID that owns it.
pub(crate) fn temp_owner(file_name: &str) -> Option<u32> {
    if !file_name.starts_with('.') {
        return None;
    }
    let (_, tail) = file_name.rsplit_once(".tmp-")?;
    let (pid, n) = tail.split_once('-')?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok()
}

/// Whether recovery may remove the temp named `file_name`: it must be a temp
/// name, and not one this process is still writing.
pub(crate) fn is_stale_temp(file_name: &str) -> bool {
    let Some(owner) = temp_owner(file_name) else {
        return false;
    };
    owner != std::process::id()
        || !ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(file_name)
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn is_transient(e: &std::io::Error) -> bool {
    cfg!(windows)
        && (e.kind() == std::io::ErrorKind::PermissionDenied
            || matches!(e.raw_os_error(), Some(5 | 32 | 33)))
}

/// `rename`, retried briefly when Windows reports a sharing violation.
pub(crate) fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt + 1 < RENAME_ATTEMPTS && is_transient(&e) => {
                std::thread::sleep(Duration::from_millis(5 << attempt));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Flush a directory's entries to disk where the platform allows it. Best
/// effort: a platform or file system that refuses is not an error.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(f) = File::open(dir) {
            let _ = f.sync_all();
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        if let Ok(f) = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
        {
            let _ = f.sync_all();
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
    }
}

/// Create `path` (which must not exist), write `bytes`, and `sync_all`.
pub(crate) fn write_new_synced(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| StoreError::io("create", path, e))?;
    file.write_all(bytes)
        .map_err(|e| StoreError::io("write", path, e))?;
    file.sync_all().map_err(|e| StoreError::io("sync", path, e))
}

/// Read a whole file; a missing file is [`StoreError::NotFound`] naming `what`.
pub(crate) fn read_bytes(path: &Path, what: &str) -> Result<Vec<u8>, StoreError> {
    fs::read(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            StoreError::not_found(what, path)
        } else {
            StoreError::io("read", path, e)
        }
    })
}

/// Create a fresh temp file next to `parent/target_name`.
fn create_temp(parent: &Path, target_name: &str) -> Result<(PathBuf, String, File), StoreError> {
    for _ in 0..64 {
        let name = temp_name(target_name);
        let path = parent.join(&name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, name, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(StoreError::io("create temp file", &path, e)),
        }
    }
    Err(StoreError::Refused {
        detail: format!(
            "could not find an unused temp name next to {}",
            parent.display()
        ),
    })
}

/// Write `bytes` to `path` atomically (see the module docs). `validate`
/// receives the bytes **as re-read from the temp file**; an `Err` aborts the
/// save, removes the temp file and leaves `path` untouched.
pub fn atomic_write(
    path: &Path,
    bytes: &[u8],
    validate: impl Fn(&[u8]) -> Result<(), String>,
    faults: &FaultInjector,
) -> Result<(), StoreError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            StoreError::invalid(
                path.display().to_string(),
                "the path has no parent directory",
            )
        })?;
    let target_name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        StoreError::invalid(
            path.display().to_string(),
            "the file name is not valid text",
        )
    })?;
    fs::create_dir_all(parent).map_err(|e| StoreError::io("create directory", parent, e))?;

    let (temp, temp_file_name, mut file) = create_temp(parent, target_name)?;
    let _active = ActiveTemp::new(&temp_file_name);
    let remove_temp = |temp: &Path| {
        let _ = fs::remove_file(temp);
    };

    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        remove_temp(&temp);
        return Err(StoreError::io("write temp file for", path, e));
    }
    if faults.hits(Fault::SaveAfterTemp) {
        return Err(StoreError::Interrupted {
            stage: Fault::SaveAfterTemp.key(),
            path: path.to_path_buf(),
        });
    }

    let reread = match fs::read(&temp) {
        Ok(b) => b,
        Err(e) => {
            remove_temp(&temp);
            return Err(StoreError::io("re-read temp file for", path, e));
        }
    };
    if reread != bytes {
        remove_temp(&temp);
        return Err(StoreError::invalid(
            path.display().to_string(),
            "the temp file does not hold the bytes that were written (short or failed write)",
        ));
    }
    if let Err(detail) = validate(&reread) {
        remove_temp(&temp);
        return Err(StoreError::invalid(path.display().to_string(), detail));
    }
    if faults.hits(Fault::SaveAfterValidate) {
        return Err(StoreError::Interrupted {
            stage: Fault::SaveAfterValidate.key(),
            path: path.to_path_buf(),
        });
    }

    if let Err(e) = rename_with_retry(&temp, path) {
        remove_temp(&temp);
        return Err(StoreError::io("replace", path, e));
    }
    sync_dir(parent);
    Ok(())
}

/// Every file or directory under `root` (skipping `quarantine`) whose name is a temp name.
pub(crate) fn find_temps(root: &Path) -> Vec<(PathBuf, bool)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, bool)>) {
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if temp_owner(&name).is_some() {
                out.push((path, is_dir));
            } else if is_dir && name != "quarantine" {
                walk(&path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names_round_trip_and_committed_names_never_match() {
        let name = temp_name("a.json");
        assert!(name.starts_with(".a.json.tmp-"));
        assert_eq!(temp_owner(&name), Some(std::process::id()));
        for committed in [
            "a.json",
            "HEAD",
            "v001-abc.json",
            ".gitkeep",
            ".x.tmp-",
            ".x.tmp-1",
            ".x.tmp-1-",
            ".x.tmp-a-1",
        ] {
            assert_eq!(temp_owner(committed), None, "{committed}");
        }
        assert_eq!(temp_owner(".run-1.tmp-77-3"), Some(77));
    }

    #[test]
    fn a_temp_this_process_is_writing_is_not_stale() {
        let name = temp_name("x");
        assert!(
            is_stale_temp(&name),
            "unregistered temp of this pid is stale"
        );
        let guard = ActiveTemp::new(&name);
        assert!(!is_stale_temp(&name));
        drop(guard);
        assert!(is_stale_temp(&name));
        assert!(
            is_stale_temp(".x.tmp-1-1"),
            "another process's temp is stale"
        );
        assert!(!is_stale_temp("x"));
    }

    #[test]
    fn fault_text_is_parsed_strictly() {
        assert_eq!(FaultInjector::parse(None).unwrap(), FaultInjector::none());
        assert_eq!(
            FaultInjector::parse(Some("")).unwrap(),
            FaultInjector::none()
        );
        assert_eq!(
            FaultInjector::parse(Some("save_after_temp"))
                .unwrap()
                .fault(),
            Some(Fault::SaveAfterTemp)
        );
        assert_eq!(
            FaultInjector::parse(Some("save_after_validate"))
                .unwrap()
                .fault(),
            Some(Fault::SaveAfterValidate)
        );
        assert!(matches!(
            FaultInjector::parse(Some("boom")),
            Err(StoreError::BadFault { .. })
        ));
    }
}
