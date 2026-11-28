//! Vehicle profiles: immutable versions and editable drafts.
//!
//! ```text
//! profiles/<profile_id>/v<NNN>-<hash12>.json   immutable version (the brief-03 profile file)
//! profiles/<profile_id>/drafts/<name>.json     editable draft, stored as typed ('unknown' ones too)
//! ```
//!
//! `NNN` counts 1, 2, 3, ... per profile in the order versions were saved and
//! `hash12` is the first 12 hex digits of the profile's content hash, which is
//! the version identity runs record. A version file is never rewritten, and
//! loading recomputes the hash: a file edited on disk no longer matches its
//! name and is reported as [`StoreError::Corrupt`].

use crate::error::{StoreError, parse_id};
use crate::fs::{atomic_write, read_bytes};
use crate::store::{Store, dir_names};
use gor_core::ids::ProfileId;
use gor_profiles::{ProfileDraft, ProfileRegistry, VehicleProfile, VersionRef};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Serialises "next version number" decisions between threads of this process.
static VERSION_LOCK: Mutex<()> = Mutex::new(());

/// A stored profile version and where it lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredProfile {
    pub version_ref: VersionRef,
    pub profile: VehicleProfile,
    pub path: PathBuf,
}

struct Entry {
    version: u32,
    hash12: String,
    path: PathBuf,
}

fn parse_entry_name(dir: &Path, name: &str) -> Option<Entry> {
    let stem = name.strip_suffix(".json")?;
    let rest = stem.strip_prefix('v')?;
    let (num, hash12) = rest.split_once('-')?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if hash12.len() != 12
        || !hash12
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    Some(Entry {
        version: num.parse().ok()?,
        hash12: hash12.to_string(),
        path: dir.join(name),
    })
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Store {
    fn profile_entries(&self, profile: &ProfileId) -> Result<Vec<Entry>, StoreError> {
        let dir = self.profile_dir(profile);
        let mut out: Vec<Entry> = dir_names(&dir, false)?
            .iter()
            .filter_map(|n| parse_entry_name(&dir, n))
            .collect();
        out.sort_by_key(|e| e.version);
        Ok(out)
    }

    fn load_entry(&self, profile: &ProfileId, entry: &Entry) -> Result<StoredProfile, StoreError> {
        let bytes = read_bytes(
            &entry.path,
            &format!("version {} of profile '{profile}'", entry.version),
        )?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| StoreError::corrupt(&entry.path, format!("not UTF-8 text: {e}")))?;
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text)
            && let Some(found) = map.get("schema_version").and_then(Value::as_u64)
            && found != u64::from(gor_profiles::PROFILE_SCHEMA_VERSION)
        {
            return Err(StoreError::UnsupportedSchema {
                path: entry.path.clone(),
                found,
                supported: gor_profiles::PROFILE_SCHEMA_VERSION,
            });
        }
        let parsed = VehicleProfile::from_json(text)
            .map_err(|e| StoreError::corrupt(&entry.path, e.to_string()))?;
        if &parsed.profile_id != profile {
            return Err(StoreError::corrupt(
                &entry.path,
                format!(
                    "it holds profile '{}' but lives in the folder of profile '{profile}'",
                    parsed.profile_id
                ),
            ));
        }
        let hash = parsed.content_hash();
        if !hash.starts_with(&entry.hash12) {
            return Err(StoreError::corrupt(
                &entry.path,
                format!(
                    "its content hashes to {} but its name says {}: the file was changed after it was saved",
                    &hash[..12],
                    entry.hash12
                ),
            ));
        }
        Ok(StoredProfile {
            version_ref: VersionRef {
                profile_id: profile.clone(),
                version: entry.version,
                hash,
            },
            profile: parsed,
            path: entry.path.clone(),
        })
    }

    /// Save `profile` as the next immutable version of its ID. Content that is
    /// already stored (same content hash) returns the existing version.
    pub fn save_profile_version(&self, profile: &VehicleProfile) -> Result<VersionRef, StoreError> {
        profile.validate().map_err(|errors| {
            StoreError::invalid(
                format!("profile '{}'", profile.profile_id),
                errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        let hash = profile.content_hash();
        let _lock = VERSION_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let entries = self.profile_entries(&profile.profile_id)?;
        for entry in entries.iter().filter(|e| hash.starts_with(&e.hash12)) {
            let stored = self.load_entry(&profile.profile_id, entry)?;
            if stored.version_ref.hash == hash {
                return Ok(stored.version_ref);
            }
        }
        let version = entries
            .last()
            .map_or(Some(1), |e| e.version.checked_add(1))
            .ok_or_else(|| StoreError::Refused {
                detail: format!(
                    "profile '{}' has no version numbers left",
                    profile.profile_id
                ),
            })?;
        let path = self
            .profile_dir(&profile.profile_id)
            .join(format!("v{version:03}-{}.json", &hash[..12]));
        let expected = profile.clone();
        let text = profile.to_json_pretty();
        atomic_write(
            &path,
            text.as_bytes(),
            move |on_disk| {
                let text = std::str::from_utf8(on_disk).map_err(|e| e.to_string())?;
                match VehicleProfile::from_json(text) {
                    Ok(back) if back == expected => Ok(()),
                    Ok(_) => Err(
                        "the profile read back from the temp file differs from the one saved"
                            .into(),
                    ),
                    Err(e) => Err(e.to_string()),
                }
            },
            &self.faults,
        )?;
        Ok(VersionRef {
            profile_id: profile.profile_id.clone(),
            version,
            hash,
        })
    }

    /// Save the shipped profiles (idempotent: unchanged ones keep their versions).
    pub fn install_builtin_profiles(&self) -> Result<Vec<VersionRef>, StoreError> {
        gor_profiles::builtin_profiles()
            .iter()
            .map(|p| self.save_profile_version(p))
            .collect()
    }

    /// A stored version by number.
    pub fn load_profile(
        &self,
        profile_id: impl AsRef<str>,
        version: u32,
    ) -> Result<StoredProfile, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        let entries = self.profile_entries(&profile)?;
        match entries.iter().find(|e| e.version == version) {
            Some(entry) => self.load_entry(&profile, entry),
            None => Err(StoreError::not_found(
                format!("version {version} of profile '{profile}'"),
                &self.profile_dir(&profile),
            )),
        }
    }

    /// A stored version by content hash (what a run manifest records). The
    /// file's hash is recomputed; a mismatch is [`StoreError::Corrupt`].
    pub fn load_profile_by_hash(&self, hash: &str) -> Result<StoredProfile, StoreError> {
        if !is_hash(hash) {
            return Err(StoreError::InvalidId {
                field: "profile hash",
                value: hash.to_string(),
                detail: "a content hash is 64 lowercase hexadecimal digits".into(),
            });
        }
        for profile in self.list_profile_ids()? {
            for entry in self
                .profile_entries(&profile)?
                .iter()
                .filter(|e| hash.starts_with(&e.hash12))
            {
                let stored = self.load_entry(&profile, entry)?;
                if stored.version_ref.hash == hash {
                    return Ok(stored);
                }
            }
        }
        Err(StoreError::not_found(
            format!("profile version with hash {hash}"),
            &self.profiles_root(),
        ))
    }

    /// Profile IDs that have a folder, in order.
    pub fn list_profile_ids(&self) -> Result<Vec<ProfileId>, StoreError> {
        let mut ids: Vec<ProfileId> = dir_names(&self.profiles_root(), true)?
            .iter()
            .filter_map(|n| n.parse().ok())
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// Every version of a profile, oldest first. Each file is read and its hash verified.
    pub fn list_profile_versions(
        &self,
        profile_id: impl AsRef<str>,
    ) -> Result<Vec<VersionRef>, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        self.profile_entries(&profile)?
            .iter()
            .map(|e| self.load_entry(&profile, e).map(|s| s.version_ref))
            .collect()
    }

    /// The newest version of a profile, if any.
    pub fn latest_profile(
        &self,
        profile_id: impl AsRef<str>,
    ) -> Result<Option<StoredProfile>, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        match self.profile_entries(&profile)?.last() {
            Some(entry) => self.load_entry(&profile, entry).map(Some),
            None => Ok(None),
        }
    }

    /// A registry rebuilt from disk in version order, so every stored version
    /// (and therefore every old run's profile hash) resolves.
    pub fn registry(&self) -> Result<ProfileRegistry, StoreError> {
        let mut registry = ProfileRegistry::new();
        for profile in self.list_profile_ids()? {
            for entry in self.profile_entries(&profile)? {
                let stored = self.load_entry(&profile, &entry)?;
                let added = registry.add(stored.profile);
                if added.version != entry.version || added.hash != stored.version_ref.hash {
                    return Err(StoreError::corrupt(
                        &entry.path,
                        format!(
                            "profile '{profile}' is numbered 1, 2, 3, ... in the registry but this file is version {} \
                             (a version file is missing or duplicated)",
                            entry.version
                        ),
                    ));
                }
            }
        }
        Ok(registry)
    }

    // -----------------------------------------------------------------
    // Drafts
    // -----------------------------------------------------------------

    fn profile_draft_path(&self, profile: &ProfileId, name: &str) -> Result<PathBuf, StoreError> {
        let name: ProfileId = parse_id("profile draft name", name)?;
        Ok(self
            .profile_dir(profile)
            .join("drafts")
            .join(format!("{name}.json")))
    }

    /// Save an editable draft of `profile_id` under `name`, replacing a draft of that name.
    /// Drafts are stored as typed; invalid and 'unknown' ones are fine.
    pub fn save_profile_draft(
        &self,
        profile_id: impl AsRef<str>,
        name: &str,
        draft: &ProfileDraft,
    ) -> Result<PathBuf, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        let path = self.profile_draft_path(&profile, name)?;
        atomic_write(
            &path,
            draft.to_json_pretty().as_bytes(),
            |on_disk| {
                let text = std::str::from_utf8(on_disk).map_err(|e| e.to_string())?;
                ProfileDraft::from_json(text)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            &self.faults,
        )?;
        Ok(path)
    }

    pub fn load_profile_draft(
        &self,
        profile_id: impl AsRef<str>,
        name: &str,
    ) -> Result<ProfileDraft, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        let path = self.profile_draft_path(&profile, name)?;
        let bytes = read_bytes(&path, &format!("draft '{name}' of profile '{profile}'"))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| StoreError::corrupt(&path, format!("not UTF-8 text: {e}")))?;
        ProfileDraft::from_json(text).map_err(|e| StoreError::corrupt(&path, e.to_string()))
    }

    /// Draft names of a profile, in order.
    pub fn list_profile_drafts(
        &self,
        profile_id: impl AsRef<str>,
    ) -> Result<Vec<String>, StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        let dir = self.profile_dir(&profile).join("drafts");
        Ok(dir_names(&dir, false)?
            .into_iter()
            .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
            .collect())
    }

    /// Delete a draft, on explicit request.
    pub fn delete_profile_draft(
        &self,
        profile_id: impl AsRef<str>,
        name: &str,
    ) -> Result<(), StoreError> {
        let profile: ProfileId = parse_id("profile id", profile_id.as_ref())?;
        let path = self.profile_draft_path(&profile, name)?;
        std::fs::remove_file(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                StoreError::not_found(format!("draft '{name}' of profile '{profile}'"), &path)
            } else {
                StoreError::io("delete", &path, e)
            }
        })
    }
}
