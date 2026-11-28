//! `profile list | show | validate | duplicate | save | install-builtin`.
//!
//! Profiles are immutable versions in the profile directory. A version is
//! identified by its content hash; runs record the hash, so an old run always
//! resolves its original profile however many versions are saved later.

use super::fail;
use crate::fmt::short;
use crate::home::{open_store, store_message};
use gor_core::ids::ProfileId;
use gor_profiles::{OutageBehaviour, ProfileDraft, ProfileError, VehicleProfile, builtin_profiles};
use gor_store::Store;
use std::io::Write;
use std::path::Path;

/// Why a profile file could not become a profile.
enum FileProblem {
    /// Printed as `error: ...` and nothing else.
    Message(String),
    /// Field-level errors (every one of them) with the draft's label.
    Fields { label: &'static str, errors: Vec<(String, String)> },
}

fn read_profile(file: &Path) -> Result<VehicleProfile, FileProblem> {
    let text = std::fs::read(file).map_err(|e| {
        FileProblem::Message(format!(
            "cannot read {}: {e}. Remedy: check the path; `gor-headless profile show <id> --json` prints a file to start from",
            file.display()
        ))
    })?;
    let text = String::from_utf8(text).map_err(|e| {
        FileProblem::Message(format!("{} is not UTF-8 text: {e}. Remedy: save the file as UTF-8 JSON", file.display()))
    })?;
    let draft = ProfileDraft::from_json(&text).map_err(|e| match e {
        ProfileError::Syntax(detail) => FileProblem::Message(format!(
            "{} is not readable JSON: {detail}. Remedy: fix the syntax; `gor-headless profile show <id> --json` prints a valid example",
            file.display()
        )),
        ProfileError::Invalid(fields) => FileProblem::Fields {
            label: "draft",
            errors: fields.into_iter().map(|f| (f.field, f.message)).collect(),
        },
    })?;
    draft.validate().map_err(|errors| FileProblem::Fields {
        label: draft.label(),
        errors: errors.into_iter().map(|f| (f.field, f.message)).collect(),
    })
}

/// Print a [`FileProblem`] and return exit code 1.
fn report(file: &Path, problem: FileProblem, saving: bool, err: &mut dyn Write) -> i32 {
    match problem {
        FileProblem::Message(m) => fail(err, m),
        FileProblem::Fields { label, errors } => {
            let _ = writeln!(
                err,
                "error: {} is not a valid profile ({} problem{}; it is labelled '{label}'){}",
                file.display(),
                errors.len(),
                if errors.len() == 1 { "" } else { "s" },
                if saving { "; nothing was saved" } else { "" }
            );
            for (field, message) in &errors {
                let _ = writeln!(err, "  {field}: {message}");
            }
            let _ = writeln!(
                err,
                "Remedy: correct or fill in the listed fields (a blank number means the characteristic is unknown, and \
                 an unknown profile cannot run); properties the simulation does not evaluate must be removed"
            );
            1
        }
    }
}

fn describe(p: &VehicleProfile) -> String {
    format!("\"{}\"  {}  {}", p.display_name, p.motion.key(), p.on_service_outage.key())
}

/// Look a profile up by ID: the newest stored version, else the builtin one.
fn source_profile(store: &Store, id: &str) -> Result<(VehicleProfile, String), String> {
    let pid: ProfileId = id.parse().map_err(|e| format!("profile id '{id}' is not valid: {e}"))?;
    match store.latest_profile(id) {
        Ok(Some(stored)) => {
            let origin = format!("stored v{} {}", stored.version_ref.version, short(&stored.version_ref.hash));
            return Ok((stored.profile, origin));
        }
        Ok(None) => {}
        Err(e) => return Err(store_message(&e)),
    }
    if let Some(p) = builtin_profiles().into_iter().find(|p| p.profile_id == pid) {
        return Ok((p, "builtin".to_string()));
    }
    let mut known: Vec<String> = store.list_profile_ids().unwrap_or_default().iter().map(ToString::to_string).collect();
    known.extend(builtin_profiles().iter().map(|p| p.profile_id.to_string()));
    known.sort();
    known.dedup();
    Err(format!(
        "profile '{id}' is not in the profile directory {} and is not a builtin (known: {}). Remedy: check the id, or \
         `gor-headless profile install-builtin`",
        store.root().display(),
        known.join(", ")
    ))
}

/// `profile list`
pub fn list(home: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let ids = match store.list_profile_ids() {
        Ok(ids) => ids,
        Err(e) => return fail(err, store_message(&e)),
    };
    if ids.is_empty() {
        let _ = writeln!(
            out,
            "no profiles stored in {} (run `gor-headless profile install-builtin` to add the shipped ones)",
            home.display()
        );
        return 0;
    }
    for id in ids {
        let versions = match store.list_profile_versions(id.as_str()) {
            Ok(v) => v,
            Err(e) => return fail(err, store_message(&e)),
        };
        for v in versions {
            let stored = match store.load_profile(id.as_str(), v.version) {
                Ok(s) => s,
                Err(e) => return fail(err, store_message(&e)),
            };
            let _ = writeln!(out, "{}  v{}  {}  {}", id, v.version, short(&v.hash), describe(&stored.profile));
        }
    }
    0
}

/// `profile show <id> [--version N] [--json]`
pub fn show(home: &Path, id: &str, version: Option<u32>, json_only: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let stored = match version {
        Some(n) => store.load_profile(id, n).map_err(|e| store_message(&e)),
        None => match store.latest_profile(id) {
            Ok(Some(s)) => Ok(s),
            Ok(None) => Err(format!(
                "profile '{id}' has no stored version in {}. Remedy: `gor-headless profile install-builtin`, or `profile save <file>`",
                home.display()
            )),
            Err(e) => Err(store_message(&e)),
        },
    };
    let stored = match stored {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    if !json_only {
        let _ = writeln!(
            out,
            "profile {}  v{}  hash {}",
            stored.version_ref.profile_id, stored.version_ref.version, stored.version_ref.hash
        );
    }
    let _ = write!(out, "{}", stored.profile.to_json_pretty());
    0
}

/// `profile validate <file.json>`: every field error, exit 1 if any.
pub fn validate(file: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match read_profile(file) {
        Ok(p) => {
            let _ = writeln!(out, "OK  {}  {}  hash {}", p.profile_id, describe(&p), short(&p.content_hash()));
            0
        }
        Err(problem) => report(file, problem, false, err),
    }
}

/// `profile save <file.json>`: store an immutable version, print `v<N> <hash12>`.
pub fn save(home: &Path, file: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let profile = match read_profile(file) {
        Ok(p) => p,
        Err(problem) => return report(file, problem, true, err),
    };
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    match store.save_profile_version(&profile) {
        Ok(v) => {
            let _ = writeln!(out, "v{} {}", v.version, short(&v.hash));
            0
        }
        Err(e) => fail(err, store_message(&e)),
    }
}

/// `profile duplicate <id> <new-id> [--name N] [--outage KEY]`
pub fn duplicate(
    home: &Path,
    id: &str,
    new_id: &str,
    name: Option<&str>,
    outage: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let (source, _origin) = match source_profile(&store, id) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let new_pid: ProfileId = match new_id.parse() {
        Ok(p) => p,
        Err(e) => {
            return fail(
                err,
                format!(
                    "new profile id '{new_id}' is not valid: {e}. Remedy: use lowercase letters, digits, '-', '_' or '.'"
                ),
            );
        }
    };
    if new_pid == source.profile_id {
        return fail(
            err,
            format!(
                "the new id '{new_id}' is the same as the source. Remedy: choose a different id; to save a new version of \
                 '{id}' edit a JSON file and use `profile save <file>`"
            ),
        );
    }
    let display = name.map_or_else(|| format!("{} (copy)", source.display_name), str::to_string);
    let mut copy = source.duplicate(new_pid, display);
    if let Some(key) = outage {
        match OutageBehaviour::from_key(key) {
            Some(b) => copy.on_service_outage = b,
            None => {
                let keys: Vec<&str> = OutageBehaviour::ALL.iter().map(|b| b.key()).collect();
                return fail(
                    err,
                    format!("--outage '{key}' is not a supported behaviour. Remedy: use one of {}", keys.join(", ")),
                );
            }
        }
    }
    match store.save_profile_version(&copy) {
        Ok(v) => {
            let _ = writeln!(out, "v{} {}", v.version, short(&v.hash));
            0
        }
        Err(e) => fail(err, store_message(&e)),
    }
}

/// `profile install-builtin`: store the shipped profiles (idempotent).
pub fn install_builtin(home: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let store = match open_store(home) {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    match store.install_builtin_profiles() {
        Ok(versions) => {
            for v in versions {
                let _ = writeln!(out, "{}  v{}  {}", v.profile_id, v.version, short(&v.hash));
            }
            0
        }
        Err(e) => fail(err, store_message(&e)),
    }
}
