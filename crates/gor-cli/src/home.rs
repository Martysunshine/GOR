//! Where the profile directory is, and opening the store in it.
//!
//! Search order (first match wins):
//! 1. an explicit `--profile-dir <dir>`;
//! 2. the `GOR_HOME` environment variable;
//! 3. `%APPDATA%\gor` on Windows;
//! 4. `$XDG_DATA_HOME/gor`, else `~/.local/share/gor`.
//!
//! Tests always pass an explicit temporary directory.

use gor_store::{Store, StoreError};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Environment variable that overrides the default profile directory.
pub const HOME_ENV: &str = "GOR_HOME";

/// The default profile directory computed from an environment lookup.
/// `windows` selects the `%APPDATA%` rule. Pure, so it is unit-tested without
/// touching the process environment.
pub fn default_profile_dir_from(
    get: &dyn Fn(&str) -> Option<OsString>,
    windows: bool,
) -> Result<PathBuf, String> {
    let non_empty = |key: &str| get(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = non_empty(HOME_ENV) {
        return Ok(dir);
    }
    if windows {
        if let Some(appdata) = non_empty("APPDATA") {
            return Ok(appdata.join("gor"));
        }
        if let Some(profile) = non_empty("USERPROFILE") {
            return Ok(profile.join("AppData").join("Roaming").join("gor"));
        }
    } else {
        if let Some(xdg) = non_empty("XDG_DATA_HOME") {
            return Ok(xdg.join("gor"));
        }
        if let Some(home) = non_empty("HOME") {
            return Ok(home.join(".local").join("share").join("gor"));
        }
    }
    Err(format!(
        "no profile directory could be chosen. Remedy: pass --profile-dir <dir> or set {HOME_ENV}"
    ))
}

/// The default profile directory of this process.
pub fn default_profile_dir() -> Result<PathBuf, String> {
    default_profile_dir_from(&|k| std::env::var_os(k), cfg!(windows))
}

/// `--profile-dir` if given, else the default.
pub fn resolve(explicit: Option<&Path>) -> Result<PathBuf, String> {
    match explicit {
        Some(dir) => Ok(dir.to_path_buf()),
        None => default_profile_dir(),
    }
}

/// What to do about a store error, for the `error:` line.
pub fn store_remedy(e: &StoreError) -> &'static str {
    match e {
        StoreError::InvalidId { .. } => "use lowercase letters, digits, '-', '_' or '.' (at most 64 characters)",
        StoreError::Invalid { .. } => "fix the listed problem and try again; nothing was saved",
        StoreError::NotFound { .. } => "check the identifier, or list what exists first",
        StoreError::Corrupt { .. } => {
            "restore the file from a backup or a bundle; the file was not modified, so no data was lost"
        }
        StoreError::UnsupportedSchema { .. } => "open it with the build that wrote it, or export it from there",
        StoreError::MissingBase { .. } => "re-save the record from an installed exercise pack",
        StoreError::IdConflict { .. } => "choose a different identifier; stored records are never overwritten",
        StoreError::Interrupted { .. } => "unset GOR_FAULT and try again",
        StoreError::BadFault { .. } => "unset GOR_FAULT or use a known value",
        StoreError::Io { .. } => "check that the profile directory exists, is writable and has free space",
        StoreError::Refused { .. } => "see the reason above",
    }
}

/// A store error as one `error:` message with its remedy.
pub fn store_message(e: &StoreError) -> String {
    format!("{e}. Remedy: {}", store_remedy(e))
}

/// Open (creating if needed) the profile directory.
pub fn open_store(home: &Path) -> Result<Store, String> {
    Store::open(home).map_err(|e| format!("cannot open the profile directory {}: {}", home.display(), store_message(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| map.get(k).map(OsString::from)
    }

    #[test]
    fn gor_home_wins_over_everything() {
        let get = env(&[("GOR_HOME", "/data/gor"), ("APPDATA", "C:/Users/x/AppData/Roaming")]);
        assert_eq!(default_profile_dir_from(&get, true).unwrap(), PathBuf::from("/data/gor"));
        assert_eq!(default_profile_dir_from(&get, false).unwrap(), PathBuf::from("/data/gor"));
    }

    #[test]
    fn windows_uses_appdata() {
        let get = env(&[("APPDATA", "C:/Users/x/AppData/Roaming")]);
        assert_eq!(default_profile_dir_from(&get, true).unwrap(), PathBuf::from("C:/Users/x/AppData/Roaming").join("gor"));
    }

    #[test]
    fn unix_uses_xdg_then_home() {
        let get = env(&[("XDG_DATA_HOME", "/x/share"), ("HOME", "/home/u")]);
        assert_eq!(default_profile_dir_from(&get, false).unwrap(), PathBuf::from("/x/share").join("gor"));
        let get = env(&[("HOME", "/home/u")]);
        assert_eq!(
            default_profile_dir_from(&get, false).unwrap(),
            PathBuf::from("/home/u").join(".local").join("share").join("gor")
        );
    }

    #[test]
    fn an_empty_variable_is_ignored_and_nothing_found_is_an_actionable_error() {
        let get = env(&[("GOR_HOME", ""), ("HOME", "/home/u")]);
        assert!(default_profile_dir_from(&get, false).unwrap().ends_with("gor"));
        let none = env(&[]);
        let e = default_profile_dir_from(&none, false).unwrap_err();
        assert!(e.contains("--profile-dir") && e.contains("GOR_HOME"), "{e}");
    }
}
