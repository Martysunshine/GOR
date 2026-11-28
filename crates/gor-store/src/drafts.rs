//! Recoverable dirty edits: one fsynced line per command.
//!
//! ```text
//! drafts/<exercise_id>/<draft_id>/meta.json      {"schema":1,"draft_id":..,"exercise_id":..,"parent":..,"base_hash":..}
//! drafts/<exercise_id>/<draft_id>/journal.jsonl  one `EditCommand` JSON per line
//! ```
//!
//! [`DraftJournal::append`] writes the line and `sync_all`s before it returns,
//! so a crash loses at most the command in flight. Recovery reads the journal
//! back: a final line without a newline that does not parse is a **torn tail**
//! (a partial write), is dropped, and is reported; a bad line anywhere else is
//! real damage and is reported as [`StoreError::Corrupt`], never skipped.
//! Replaying the recovered commands through `gor_scenario::Draft` is the caller's job.

use crate::error::{StoreError, parse_id};
use crate::fs::{atomic_write, read_bytes};
use crate::store::{Store, dir_names};
use gor_core::ids::{ExerciseId, RevisionId};
use gor_scenario::EditCommand;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const META_FILE: &str = "meta.json";
const JOURNAL_FILE: &str = "journal.jsonl";
const DRAFT_SCHEMA: u32 = 1;

/// The name of one draft: a validated identifier, so it is a safe directory name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DraftId(String);

impl DraftId {
    /// Validate (same rules as every other ID: `a-z 0-9 . _ -`, at most 64, not a device name).
    pub fn new(value: &str) -> Result<DraftId, StoreError> {
        // `RevisionId` carries exactly the identifier rules this needs.
        parse_id::<RevisionId>("draft id", value).map(|_| DraftId(value.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DraftId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Serialize, Deserialize)]
struct Meta {
    schema: u32,
    draft_id: String,
    exercise_id: String,
    parent: Option<RevisionId>,
    base_hash: String,
}

/// What a journal holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveredDraft {
    pub draft_id: DraftId,
    pub exercise_id: ExerciseId,
    /// The revision the draft started from.
    pub parent: Option<RevisionId>,
    /// The installed base the draft was made against.
    pub base_hash: String,
    /// The commands, in order.
    pub commands: Vec<EditCommand>,
    /// The last line was a partial write and was dropped.
    pub torn_tail: bool,
}

/// One line of [`Store::list_drafts`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftSummary {
    pub draft_id: DraftId,
    pub parent: Option<RevisionId>,
    pub base_hash: String,
    pub command_count: usize,
    pub torn_tail: bool,
    /// Set when the draft could not be read; the other fields are then empty.
    pub problem: Option<String>,
}

/// An open draft journal.
#[derive(Clone, Debug)]
pub struct DraftJournal {
    exercise_id: ExerciseId,
    draft_id: DraftId,
    dir: PathBuf,
    count: usize,
    store: Store,
}

struct Parsed {
    commands: Vec<EditCommand>,
    torn_tail: bool,
    /// The last line parsed but has no newline yet.
    unterminated: bool,
}

fn parse_journal(path: &Path, bytes: &[u8]) -> Result<Parsed, StoreError> {
    let mut commands = Vec::new();
    let mut rest = bytes;
    let mut line_no = 0usize;
    while let Some(nl) = rest.iter().position(|b| *b == b'\n') {
        line_no += 1;
        let line = &rest[..nl];
        let command: EditCommand = serde_json::from_slice(line).map_err(|e| {
            StoreError::corrupt(
                path,
                format!("journal line {line_no} is not a command: {e}"),
            )
        })?;
        commands.push(command);
        rest = &rest[nl + 1..];
    }
    if rest.is_empty() {
        return Ok(Parsed {
            commands,
            torn_tail: false,
            unterminated: false,
        });
    }
    match serde_json::from_slice::<EditCommand>(rest) {
        Ok(command) => {
            commands.push(command);
            Ok(Parsed {
                commands,
                torn_tail: false,
                unterminated: true,
            })
        }
        Err(_) => Ok(Parsed {
            commands,
            torn_tail: true,
            unterminated: false,
        }),
    }
}

fn journal_bytes(commands: &[EditCommand]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in commands {
        out.extend_from_slice(
            serde_json::to_string(c)
                .expect("an edit command is plain data and always serialises")
                .as_bytes(),
        );
        out.push(b'\n');
    }
    out
}

impl Store {
    fn drafts_dir(&self, exercise: &ExerciseId) -> PathBuf {
        self.drafts_root().join(exercise.as_str())
    }

    fn read_meta(
        &self,
        dir: &Path,
        exercise: &ExerciseId,
        draft: &DraftId,
    ) -> Result<Meta, StoreError> {
        let path = dir.join(META_FILE);
        let bytes = read_bytes(&path, &format!("draft '{draft}' of exercise '{exercise}'"))?;
        let meta: Meta = serde_json::from_slice(&bytes)
            .map_err(|e| StoreError::corrupt(&path, format!("not a readable draft record: {e}")))?;
        if meta.schema != DRAFT_SCHEMA {
            return Err(StoreError::UnsupportedSchema {
                path,
                found: u64::from(meta.schema),
                supported: DRAFT_SCHEMA,
            });
        }
        if meta.draft_id != draft.as_str() || meta.exercise_id != exercise.as_str() {
            return Err(StoreError::corrupt(
                &path,
                format!(
                    "it records draft '{}' of exercise '{}' but lives in the folder of draft '{draft}' of exercise '{exercise}'",
                    meta.draft_id, meta.exercise_id
                ),
            ));
        }
        Ok(meta)
    }

    /// Read a draft back: its commands and whether a partial last line was dropped.
    /// Read-only; the files are not modified.
    pub fn recover_draft(
        &self,
        exercise_id: impl AsRef<str>,
        draft_id: impl AsRef<str>,
    ) -> Result<RecoveredDraft, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let draft = DraftId::new(draft_id.as_ref())?;
        let dir = self.drafts_dir(&exercise).join(draft.as_str());
        let meta = self.read_meta(&dir, &exercise, &draft)?;
        let path = dir.join(JOURNAL_FILE);
        let parsed = parse_journal(&path, &read_bytes(&path, "the draft journal")?)?;
        Ok(RecoveredDraft {
            draft_id: draft,
            exercise_id: exercise,
            parent: meta.parent,
            base_hash: meta.base_hash,
            commands: parsed.commands,
            torn_tail: parsed.torn_tail,
        })
    }

    /// The drafts of an exercise, in ID order. An unreadable draft is listed
    /// with its `problem` instead of hiding the others.
    pub fn list_drafts(
        &self,
        exercise_id: impl AsRef<str>,
    ) -> Result<Vec<DraftSummary>, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let mut out = Vec::new();
        for name in dir_names(&self.drafts_dir(&exercise), true)? {
            let Ok(draft) = DraftId::new(&name) else {
                continue;
            };
            out.push(
                match self.recover_draft(exercise.as_str(), draft.as_str()) {
                    Ok(r) => DraftSummary {
                        draft_id: draft,
                        parent: r.parent,
                        base_hash: r.base_hash,
                        command_count: r.commands.len(),
                        torn_tail: r.torn_tail,
                        problem: None,
                    },
                    Err(e) => DraftSummary {
                        draft_id: draft,
                        parent: None,
                        base_hash: String::new(),
                        command_count: 0,
                        torn_tail: false,
                        problem: Some(e.to_string()),
                    },
                },
            );
        }
        Ok(out)
    }

    /// Delete a draft (after it has been saved as a revision, or on the user's request).
    pub fn discard_draft(
        &self,
        exercise_id: impl AsRef<str>,
        draft_id: impl AsRef<str>,
    ) -> Result<(), StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let draft = DraftId::new(draft_id.as_ref())?;
        let dir = self.drafts_dir(&exercise).join(draft.as_str());
        if !dir.is_dir() {
            return Err(StoreError::not_found(format!("draft '{draft}'"), &dir));
        }
        fs::remove_dir_all(&dir).map_err(|e| StoreError::io("delete draft", &dir, e))
    }

    /// Drafts (`<exercise>/<draft>`) whose journal ends in a partial line.
    pub(crate) fn find_torn_drafts(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(exercises) = dir_names(&self.drafts_root(), true) else {
            return out;
        };
        for ex in exercises {
            let Ok(list) = self.list_drafts(&ex) else {
                continue;
            };
            out.extend(
                list.into_iter()
                    .filter(|d| d.torn_tail)
                    .map(|d| format!("{ex}/{}", d.draft_id)),
            );
        }
        out
    }
}

impl DraftJournal {
    /// Start a new, empty draft. With `draft_id: None` the ID is `draft-<n>`
    /// for the smallest unused `n`; an explicit ID that exists is
    /// [`StoreError::IdConflict`].
    pub fn create(
        store: &Store,
        exercise_id: impl AsRef<str>,
        parent: Option<RevisionId>,
        base_hash: &str,
        draft_id: Option<&str>,
    ) -> Result<DraftJournal, StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        if base_hash.is_empty() {
            return Err(StoreError::invalid("draft", "the base hash is empty"));
        }
        // Validate everything before the first directory is created.
        let explicit = draft_id.map(DraftId::new).transpose()?;
        let parent_dir = store.drafts_dir(&exercise);
        fs::create_dir_all(&parent_dir)
            .map_err(|e| StoreError::io("create directory", &parent_dir, e))?;

        // `create_dir` is the reservation: it fails if the draft exists.
        let (draft, dir) = match explicit {
            Some(draft) => {
                let dir = parent_dir.join(draft.as_str());
                match fs::create_dir(&dir) {
                    Ok(()) => (draft, dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(StoreError::IdConflict {
                            kind: "draft",
                            id: draft.to_string(),
                            path: dir,
                        });
                    }
                    Err(e) => return Err(StoreError::io("create draft", &dir, e)),
                }
            }
            None => {
                let mut n = 1u32;
                loop {
                    let draft = DraftId::new(&format!("draft-{n}"))?;
                    let dir = parent_dir.join(draft.as_str());
                    match fs::create_dir(&dir) {
                        Ok(()) => break (draft, dir),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                        Err(e) => return Err(StoreError::io("create draft", &dir, e)),
                    }
                }
            }
        };

        // Journal first, meta last: a draft is listed only once its meta exists.
        let faults = store.faults;
        atomic_write(&dir.join(JOURNAL_FILE), &[], |_| Ok(()), &faults)?;
        let meta = Meta {
            schema: DRAFT_SCHEMA,
            draft_id: draft.to_string(),
            exercise_id: exercise.to_string(),
            parent,
            base_hash: base_hash.to_string(),
        };
        let mut text = serde_json::to_string_pretty(&meta).expect("draft meta always serialises");
        text.push('\n');
        atomic_write(
            &dir.join(META_FILE),
            text.as_bytes(),
            |b| {
                serde_json::from_slice::<Meta>(b)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            &faults,
        )?;
        Ok(DraftJournal {
            exercise_id: exercise,
            draft_id: draft,
            dir,
            count: 0,
            store: store.clone(),
        })
    }

    /// Reopen an existing draft to keep editing it. A partial last line is
    /// dropped (the journal is rewritten atomically without it), so appending
    /// continues from a clean file.
    pub fn open(
        store: &Store,
        exercise_id: impl AsRef<str>,
        draft_id: impl AsRef<str>,
    ) -> Result<(DraftJournal, RecoveredDraft), StoreError> {
        let exercise: ExerciseId = parse_id("exercise id", exercise_id.as_ref())?;
        let draft = DraftId::new(draft_id.as_ref())?;
        let dir = store.drafts_dir(&exercise).join(draft.as_str());
        let meta_check = store.read_meta(&dir, &exercise, &draft)?;
        let path = dir.join(JOURNAL_FILE);
        let parsed = parse_journal(&path, &read_bytes(&path, "the draft journal")?)?;
        if parsed.torn_tail || parsed.unterminated {
            atomic_write(
                &path,
                &journal_bytes(&parsed.commands),
                |_| Ok(()),
                &store.faults,
            )?;
        }
        let recovered = RecoveredDraft {
            draft_id: draft.clone(),
            exercise_id: exercise.clone(),
            parent: meta_check.parent,
            base_hash: meta_check.base_hash,
            commands: parsed.commands,
            torn_tail: parsed.torn_tail,
        };
        let journal = DraftJournal {
            exercise_id: exercise,
            draft_id: draft,
            dir,
            count: recovered.commands.len(),
            store: store.clone(),
        };
        Ok((journal, recovered))
    }

    pub fn draft_id(&self) -> &DraftId {
        &self.draft_id
    }

    pub fn exercise_id(&self) -> &ExerciseId {
        &self.exercise_id
    }

    /// Commands currently in the journal.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join(JOURNAL_FILE)
    }

    /// Append one command as one line and `sync_all` before returning.
    pub fn append(&mut self, command: &EditCommand) -> Result<(), StoreError> {
        let mut line = serde_json::to_string(command)
            .expect("an edit command is plain data and always serialises");
        line.push('\n');
        let path = self.journal_path();
        let mut file = OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| StoreError::io("open draft journal", &path, e))?;
        file.write_all(line.as_bytes())
            .map_err(|e| StoreError::io("append to draft journal", &path, e))?;
        file.sync_all()
            .map_err(|e| StoreError::io("sync draft journal", &path, e))?;
        self.count += 1;
        Ok(())
    }

    fn read_commands(&self) -> Result<Vec<EditCommand>, StoreError> {
        let path = self.journal_path();
        Ok(parse_journal(&path, &read_bytes(&path, "the draft journal")?)?.commands)
    }

    /// Undo support: drop the last command, rewriting the journal atomically.
    /// Returns the dropped command, or `None` if the journal was empty.
    pub fn remove_last(&mut self) -> Result<Option<EditCommand>, StoreError> {
        let mut commands = self.read_commands()?;
        let Some(last) = commands.pop() else {
            return Ok(None);
        };
        self.rewrite(&commands)?;
        Ok(Some(last))
    }

    /// Keep only the first `n` commands (a no-op if there are fewer).
    pub fn truncate_to(&mut self, n: usize) -> Result<(), StoreError> {
        let mut commands = self.read_commands()?;
        if commands.len() <= n {
            return Ok(());
        }
        commands.truncate(n);
        self.rewrite(&commands)
    }

    fn rewrite(&mut self, commands: &[EditCommand]) -> Result<(), StoreError> {
        atomic_write(
            &self.journal_path(),
            &journal_bytes(commands),
            |_| Ok(()),
            &self.store.faults,
        )?;
        self.count = commands.len();
        Ok(())
    }

    /// Read the journal back (what [`Store::recover_draft`] returns).
    pub fn recover(&self) -> Result<RecoveredDraft, StoreError> {
        self.store
            .recover_draft(self.exercise_id.as_str(), self.draft_id.as_str())
    }

    /// Delete this draft.
    pub fn discard(self) -> Result<(), StoreError> {
        self.store
            .discard_draft(self.exercise_id.as_str(), self.draft_id.as_str())
    }
}
