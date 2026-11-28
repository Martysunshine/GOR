//! Committed scenario revisions and the head of each exercise's default line.
//!
//! ```text
//! revisions/<exercise_id>/<revision_id>.json   committed revision (pretty JSON + newline)
//! revisions/<exercise_id>/HEAD                 the head revision ID (text + newline)
//! revisions/<exercise_id>/legacy/<id>.v0.json  original bytes kept by `upgrade_in_place`
//! ```
//!
//! A revision file is self-contained (decision D-25): it lists every command
//! from the installed baseline, so a missing parent can never stop it opening.
//! `parent` is history only. Saving writes the revision first and moves `HEAD`
//! second, so a crash between the two leaves an unreferenced revision, never a
//! `HEAD` that names a missing file.

use crate::error::{StoreError, parse_id};
use crate::fs::{atomic_write, read_bytes};
use crate::migrate::{self, MigrationNotice, map_revision_error};
use crate::store::{Store, dir_names, read_id_file};
use gor_core::canon::sha256_hex;
use gor_core::ids::{ExerciseId, RevisionId};
use gor_scenario::Revision;
use std::path::PathBuf;
use std::sync::Mutex;

/// Serialises the read-parent / write-revision / move-HEAD sequence between
/// the threads of one process. Two processes saving into the same exercise at
/// the same instant can both move `HEAD` (last one wins), but `HEAD` is always
/// a whole valid ID of a stored revision, and neither revision is lost.
static HEAD_LOCK: Mutex<()> = Mutex::new(());

/// A revision saved while the head had moved on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The head when the save was attempted (`None`: the exercise has no head yet).
    pub expected_head: Option<RevisionId>,
    /// The parent the saved revision was made from.
    pub found_parent: Option<RevisionId>,
}

/// The outcome of [`Store::save_revision`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRevision {
    pub revision_id: RevisionId,
    pub path: PathBuf,
    /// The identical revision was already stored; nothing was rewritten.
    pub already_stored: bool,
    /// This call moved `HEAD` to the revision.
    pub head_moved: bool,
    /// `HEAD` after the call.
    pub head: Option<RevisionId>,
    /// Set when the revision's parent is not the head: it is stored, `HEAD`
    /// is untouched, and the caller should offer "Save as branch".
    pub conflict: Option<Conflict>,
}

/// A revision read from disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedRevision {
    pub revision: Revision,
    /// Non-empty when a legacy file was migrated in memory (the file is unchanged).
    pub notices: Vec<MigrationNotice>,
    /// The schema the file declared (0 = legacy).
    pub source_schema: u32,
    pub path: PathBuf,
    /// SHA-256 of the file's bytes.
    pub file_sha256: String,
}

/// One line of [`Store::list_revisions`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionSummary {
    pub revision_id: RevisionId,
    pub parent: Option<RevisionId>,
    pub label: String,
    pub command_count: usize,
    pub is_head: bool,
    /// The file is a legacy schema and was migrated in memory to be listed.
    pub legacy: bool,
}

/// A revision file that could not be listed, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadableRecord {
    pub path: PathBuf,
    pub error: String,
}

/// Every stored revision of an exercise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevisionList {
    /// Sorted by revision ID.
    pub revisions: Vec<RevisionSummary>,
    /// Files that could not be read (corrupt, future schema, ...), left untouched.
    pub unreadable: Vec<UnreadableRecord>,
}

fn file_bytes(rev: &Revision) -> Vec<u8> {
    let mut text = rev.to_json_pretty();
    text.push('\n');
    text.into_bytes()
}

impl Store {
    /// Save `rev` as a committed revision of `exercise_id` and, if its parent
    /// is the current head, move `HEAD` to it.
    ///
    /// * The structure is checked first (schema, base named, unique command IDs).
    /// * Identical content already stored: success with `already_stored`.
    /// * A *different* revision with this ID: [`StoreError::IdConflict`]; nothing is overwritten.
    /// * Parent is not the head: stored, `HEAD` untouched, `conflict` set.
    pub fn save_revision(
        &self,
        exercise_id: impl AsRef<str>,
        rev: &Revision,
    ) -> Result<SavedRevision, StoreError> {
        self.save_revision_inner(exercise_id.as_ref(), rev, true)
    }

    /// Store a copy of `rev` under `new_revision_id` with `label`, keeping its
    /// parent, and never move `HEAD`. Returns the new ID.
    pub fn save_as_branch(
        &self,
        exercise_id: impl AsRef<str>,
        rev: &Revision,
        new_revision_id: impl AsRef<str>,
        label: &str,
    ) -> Result<RevisionId, StoreError> {
        let new_id: RevisionId = parse_id("new revision id", new_revision_id.as_ref())?;
        let mut copy = rev.clone();
        copy.revision_id = new_id.clone();
        copy.label = label.to_string();
        self.save_revision_inner(exercise_id.as_ref(), &copy, false)?;
        Ok(new_id)
    }

    fn save_revision_inner(
        &self,
        exercise_id: &str,
        rev: &Revision,
        follow_head: bool,
    ) -> Result<SavedRevision, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id)?;
        let path = self.revision_path(&exercise, &rev.revision_id);
        rev.check_structure().map_err(|e| match e {
            gor_scenario::RevisionError::Invalid { .. }
            | gor_scenario::RevisionError::DuplicateCommandId { .. } => {
                StoreError::invalid(format!("revision '{}'", rev.revision_id), e.to_string())
            }
            other => map_revision_error(&path, other),
        })?;
        let bytes = file_bytes(rev);

        let _lock = HEAD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut already_stored = false;
        match std::fs::read(&path) {
            Ok(existing) => {
                // Never overwrite: an unreadable or newer-schema file is reported as such.
                let (stored, _) = migrate::revision_at(&path, &existing)?;
                if stored == *rev {
                    already_stored = true;
                } else {
                    return Err(StoreError::IdConflict {
                        kind: "revision",
                        id: rev.revision_id.to_string(),
                        path,
                    });
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let expected = rev.clone();
                let check_path = path.clone();
                atomic_write(
                    &path,
                    &bytes,
                    move |on_disk| match migrate::revision_at(&check_path, on_disk) {
                        Ok((back, _)) if back == expected => Ok(()),
                        Ok(_) => Err(
                            "the revision read back from the temp file differs from the one saved"
                                .into(),
                        ),
                        Err(e) => Err(e.to_string()),
                    },
                    &self.faults,
                )?;
            }
            Err(e) => return Err(StoreError::io("read", &path, e)),
        }

        let head = self.head_unlocked(&exercise)?;
        let mut saved = SavedRevision {
            revision_id: rev.revision_id.clone(),
            path,
            already_stored,
            head_moved: false,
            head: head.clone(),
            conflict: None,
        };
        if !follow_head || head.as_ref() == Some(&rev.revision_id) {
            return Ok(saved);
        }
        if rev.parent == head {
            let text = format!("{}\n", rev.revision_id);
            atomic_write(
                &self.head_path(&exercise),
                text.as_bytes(),
                |b| {
                    std::str::from_utf8(b)
                        .map_err(|e| e.to_string())
                        .and_then(|t| {
                            t.trim()
                                .parse::<RevisionId>()
                                .map(|_| ())
                                .map_err(|e| e.to_string())
                        })
                },
                &self.faults,
            )?;
            saved.head_moved = true;
            saved.head = Some(rev.revision_id.clone());
        } else {
            saved.conflict = Some(Conflict {
                expected_head: head,
                found_parent: rev.parent.clone(),
            });
        }
        Ok(saved)
    }

    /// The head revision of the exercise's default line, if there is one.
    pub fn head(&self, exercise_id: impl AsRef<str>) -> Result<Option<RevisionId>, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        self.head_unlocked(&exercise)
    }

    fn head_unlocked(&self, exercise: &ExerciseId) -> Result<Option<RevisionId>, StoreError> {
        let path = self.head_path(exercise);
        let Some(head) = read_id_file::<RevisionId>(&path, "HEAD")? else {
            return Ok(None);
        };
        let target = self.revision_path(exercise, &head);
        if !target.is_file() {
            return Err(StoreError::corrupt(
                &path,
                format!(
                    "HEAD names revision '{head}', which is not stored ({})",
                    target.display()
                ),
            ));
        }
        Ok(Some(head))
    }

    /// Open a revision. A legacy file is migrated in memory and the notices
    /// say so; an unknown schema or damaged file is an error naming the file,
    /// which is left untouched.
    pub fn open_revision(
        &self,
        exercise_id: impl AsRef<str>,
        revision_id: impl AsRef<str>,
    ) -> Result<LoadedRevision, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let id: RevisionId = parse_id("revision id", revision_id.as_ref())?;
        let path = self.revision_path(&exercise, &id);
        let bytes = read_bytes(&path, &format!("revision '{id}' of exercise '{exercise}'"))?;
        let (revision, notices) = migrate::revision_at(&path, &bytes)?;
        if revision.revision_id != id {
            return Err(StoreError::corrupt(
                &path,
                format!(
                    "the file is named for revision '{id}' but holds revision '{}'",
                    revision.revision_id
                ),
            ));
        }
        let source_schema = if notices.is_empty() {
            gor_scenario::REVISION_SCHEMA_VERSION
        } else {
            migrate::declared_schema(&bytes)
                .and_then(|s| u32::try_from(s).ok())
                .unwrap_or(migrate::LEGACY_V0)
        };
        Ok(LoadedRevision {
            revision,
            notices,
            source_schema,
            path,
            file_sha256: sha256_hex(&bytes),
        })
    }

    /// Every revision of the exercise, sorted by ID. A file that cannot be
    /// read is listed in `unreadable` rather than hiding the others.
    pub fn list_revisions(&self, exercise_id: impl AsRef<str>) -> Result<RevisionList, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let head = self.head_unlocked(&exercise).ok().flatten();
        let dir = self.revisions_dir(&exercise);
        let mut list = RevisionList::default();
        for name in dir_names(&dir, false)? {
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            let path = dir.join(&name);
            let Ok(id) = stem.parse::<RevisionId>() else {
                list.unreadable.push(UnreadableRecord {
                    path,
                    error: format!("'{stem}' is not a valid revision id"),
                });
                continue;
            };
            match self.open_revision(exercise.as_str(), id.as_str()) {
                Ok(loaded) => list.revisions.push(RevisionSummary {
                    is_head: head.as_ref() == Some(&id),
                    revision_id: id,
                    parent: loaded.revision.parent.clone(),
                    label: loaded.revision.label.clone(),
                    command_count: loaded.revision.commands.len(),
                    legacy: !loaded.notices.is_empty(),
                }),
                Err(e) => list.unreadable.push(UnreadableRecord {
                    path,
                    error: e.to_string(),
                }),
            }
        }
        list.revisions
            .sort_by(|a, b| a.revision_id.cmp(&b.revision_id));
        Ok(list)
    }

    /// Rewrite a legacy revision file as the current schema, on request only.
    /// The original bytes are first copied to `legacy/<id>.v<schema>.json`.
    /// Returns whether anything was upgraded (a current file is left alone).
    pub fn upgrade_in_place(
        &self,
        exercise_id: impl AsRef<str>,
        revision_id: impl AsRef<str>,
    ) -> Result<bool, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let loaded = self.open_revision(exercise.as_str(), revision_id.as_ref())?;
        if loaded.notices.is_empty() {
            return Ok(false);
        }
        let original = read_bytes(&loaded.path, "the revision file")?;
        let backup = self.revisions_dir(&exercise).join("legacy").join(format!(
            "{}.v{}.json",
            loaded.revision.revision_id, loaded.source_schema
        ));
        match std::fs::read(&backup) {
            Ok(existing) if existing == original => {}
            Ok(_) => {
                return Err(StoreError::Refused {
                    detail: format!(
                        "{} already holds different legacy bytes; move it aside before upgrading",
                        backup.display()
                    ),
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                atomic_write(&backup, &original, |_| Ok(()), &self.faults)?;
            }
            Err(e) => return Err(StoreError::io("read", &backup, e)),
        }
        let expected = loaded.revision.clone();
        let check_path = loaded.path.clone();
        let _lock = HEAD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        atomic_write(
            &loaded.path,
            &file_bytes(&loaded.revision),
            move |on_disk| match migrate::revision_at(&check_path, on_disk) {
                Ok((back, notices)) if back == expected && notices.is_empty() => Ok(()),
                Ok(_) => Err(
                    "the upgraded file does not read back as the same current-schema revision"
                        .into(),
                ),
                Err(e) => Err(e.to_string()),
            },
            &self.faults,
        )?;
        Ok(true)
    }
}
