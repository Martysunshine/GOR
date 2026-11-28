//! Edit mode (Stage 2): the host side of `gor_ui::editor`.
//!
//! The host owns the [`Draft`]; the editor widgets only emit [`EditorAction`]s. This module applies
//! them exactly as `gor_ui::editor`'s host contract says:
//!
//! * `Command` / `Group` go to `Draft::apply` / `apply_group`; a refusal goes back to
//!   [`EditorState`] and is shown beside the field it names;
//! * the chunks a terrain edit touched invalidate the relief cache, and every applied edit bumps
//!   [`EditSession::generation`] so the 3D worker is sent the edited neighbourhood again;
//! * `SaveRevision` builds a [`Revision`] from the draft and hands it to the store. The store
//!   writes atomically, so an interrupted save leaves the last committed revision openable;
//! * `OpenRevision` / `OpenBaseline` replay on the baseline (the same code `gor-headless` uses);
//! * every applied command is journalled to a [`DraftJournal`], so an unsaved draft survives a
//!   crash and is offered again on the next start.

use std::sync::Arc;

use gor_core::ids::{CommandId, RevisionId};
use gor_core::snapshot::Selection;
use gor_core::world::World;
use gor_scenario::{ChangeSet, Draft, DraftError, EditCommand, FieldError, HistoryEntry, Revision, diff};
use gor_store::{DraftJournal, Store, StoreError};
use gor_ui::editor::{ChangeRef, EditorAction, EditorState, RevisionRow};

use crate::app_core::{AppCore, ExerciseSession, Notice};

/// An unsaved draft found in the profile folder at start-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverOffer {
    pub draft_id: String,
    /// Commands in the journal.
    pub commands: usize,
    /// The revision the draft continued from (`None`: the baseline).
    pub parent: Option<RevisionId>,
}

/// A revision saved while the head had moved on: stored, `HEAD` untouched. "Save as branch" stores
/// a copy under another ID and label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchOffer {
    pub revision: Revision,
    pub message: String,
}

/// Everything Edit mode keeps.
pub struct EditSession {
    pub draft: Draft,
    pub st: EditorState,
    /// The open revision (`None`: the baseline) and its label.
    pub open_id: Option<RevisionId>,
    pub open_label: Option<String>,
    /// The world of the open revision: baseline, or the revision replayed on it. Runs use this one,
    /// never the unsaved draft.
    pub open_world: Arc<World>,
    /// The commands of the open revision (what "saved" means for `dirty`).
    pub open_commands: Vec<EditCommand>,
    pub rows: Vec<RevisionRow>,
    pub history: Vec<HistoryEntry>,
    pub redo_history: Vec<HistoryEntry>,
    pub changes: ChangeSet,
    /// "Compare with parent" on: what the open revision changed relative to its **recorded parent**
    /// (the revision it was saved from, else the baseline); `None` while the baseline is open or
    /// the comparison is off.
    pub parent_changes: Option<ChangeSet>,
    /// "Compare with parent" on and unsaved edits exist: the open revision against the draft.
    pub unsaved_changes: Option<ChangeSet>,
    /// The recorded parent of the open revision (`Revision::parent`).
    pub open_parent: Option<RevisionId>,
    /// The parent's world (the baseline when the revision has no parent) and its label; `None`
    /// while the baseline is open or when the parent revision cannot be read.
    pub parent_world: Option<(Arc<World>, String)>,
    pub dirty: bool,
    pub journal: Option<DraftJournal>,
    pub recover: Option<RecoverOffer>,
    pub branch: Option<BranchOffer>,
    /// Bumped by every change of the draft or of what is open.
    pub generation: u64,
    /// `state_hash` of the draft's world for a generation (hashing the whole world is not cheap).
    hash_cache: std::cell::RefCell<Option<(u64, String)>>,
}

impl EditSession {
    /// A clean draft of `baseline`.
    pub fn new(baseline: &Arc<World>) -> Self {
        Self {
            draft: Draft::new(baseline.clone(), None),
            st: EditorState::default(),
            open_id: None,
            open_label: None,
            open_world: baseline.clone(),
            open_commands: Vec::new(),
            rows: Vec::new(),
            history: Vec::new(),
            redo_history: Vec::new(),
            changes: ChangeSet::default(),
            parent_changes: None,
            unsaved_changes: None,
            open_parent: None,
            parent_world: None,
            dirty: false,
            journal: None,
            recover: None,
            branch: None,
            generation: 0,
            hash_cache: std::cell::RefCell::new(None),
        }
    }

    /// Rebuild the read-only mirror the editor shows.
    pub fn refresh(&mut self) {
        let commands = self.draft.commands();
        self.history = self.draft.history();
        translate_yaw_summaries(self.draft.base(), &commands, &mut self.history);
        self.redo_history = self.draft.redo_history();
        self.changes = self.draft.changes();
        self.dirty = commands != self.open_commands;
        self.refresh_compare();
        self.generation += 1;
    }

    /// The compare panel's two lists. With a parent: the open revision against it, then the
    /// unsaved edits on top. Without one (the baseline is open): the draft against the baseline.
    fn refresh_compare(&mut self) {
        self.parent_changes = None;
        self.unsaved_changes = None;
        if !self.st.compare {
            return;
        }
        match &self.parent_world {
            Some((parent, _)) => {
                self.parent_changes = Some(diff(parent, &self.open_world));
                if self.dirty {
                    self.unsaved_changes = Some(diff(&self.open_world, self.draft.current()));
                }
            }
            None => self.parent_changes = Some(diff(&self.open_world, self.draft.current())),
        }
    }

    /// The label of what "Compare with parent" compares against.
    pub fn compare_parent_label(&self) -> &str {
        match (&self.parent_world, &self.open_id) {
            (Some((_, label)), _) => label,
            (None, None) => "Baseline",
            (None, Some(_)) => "Baseline (the parent revision cannot be read)",
        }
    }

    /// The canonical state hash of the draft's world (cached per generation).
    pub fn state_hash(&self) -> String {
        let mut cache = self.hash_cache.borrow_mut();
        match cache.as_ref() {
            Some((g, h)) if *g == self.generation => h.clone(),
            _ => {
                let h = self.draft.current().state_hash();
                *cache = Some((self.generation, h.clone()));
                h
            }
        }
    }

    /// `"Baseline"` or the label of the open revision.
    pub fn parent_label(&self) -> &str {
        self.open_label.as_deref().unwrap_or("Baseline")
    }

    /// `"Revision: After storm . Unsaved changes"`.
    pub fn status_text(&self) -> String {
        let mut text = format!("Revision: {}", self.parent_label());
        if self.dirty {
            text.push_str(" \u{b7} Unsaved changes");
        }
        text
    }

    /// The `n`-th (0-based) fresh command ID for the next edit.
    pub fn next_command_id(&self, n: usize) -> CommandId {
        CommandId::new(format!("cmd-{}", self.draft.command_count() + 1 + n)).expect("a valid command id")
    }
}

type StoreRef<'a> = Result<&'a Store, &'a str>;

fn store_text(e: &StoreError) -> String {
    gor_cli::home::store_message(e)
}

/// The rows of the revisions panel and the unsaved-draft offer, when an exercise is opened.
pub fn on_open(s: &mut ExerciseSession, store: &Store) {
    refresh_rows(s, Ok(store));
    s.saved_runs = crate::run_mode::saved_run_entries(store);
    let ex = s.id.to_string();
    match store.list_drafts(&ex) {
        Ok(drafts) => {
            s.edit.recover = drafts
                .into_iter()
                .find(|d| d.problem.is_none() && d.command_count > 0 && d.base_hash == s.baseline.exercise.base_hash)
                .map(|d| RecoverOffer { draft_id: d.draft_id.to_string(), commands: d.command_count, parent: d.parent });
        }
        Err(e) => s.notice = Some(Notice::error(format!("Could not look for an unsaved draft: {}", store_text(&e)))),
    }
    crate::profile_mode::reload(s, Ok(store));
}

/// Re-read the revisions of the exercise from the store.
pub fn refresh_rows(s: &mut ExerciseSession, store: StoreRef<'_>) {
    let Ok(store) = store else { return };
    match store.list_revisions(s.id.as_str()) {
        Ok(list) => {
            s.edit.rows = list
                .revisions
                .iter()
                .map(|r| RevisionRow {
                    id: r.revision_id.clone(),
                    label: r.label.clone(),
                    parent: r.parent.clone(),
                    command_count: r.command_count,
                    is_head: r.is_head,
                })
                .collect();
            if let Some(u) = list.unreadable.first() {
                s.notice = Some(Notice::error(format!(
                    "A saved revision cannot be read: {}. The other revisions are listed.",
                    u.error
                )));
            }
        }
        Err(e) => s.notice = Some(Notice::error(store_text(&e))),
    }
}

/// `"After storm"` -> `after-storm`; never empty, at most 56 characters.
pub fn slug(label: &str) -> String {
    let mut out = String::new();
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    let cut: String = trimmed.chars().take(56).collect();
    let cut = cut.trim_end_matches('-').to_string();
    if cut.is_empty() { "revision".to_string() } else { cut }
}

/// A revision ID for `label` that no stored file uses (saves never overwrite).
fn unique_revision_id(store: &Store, exercise: &str, label: &str) -> RevisionId {
    let base = slug(label);
    let mut n = 1u32;
    loop {
        let candidate = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        match store.open_revision(exercise, &candidate) {
            Err(StoreError::NotFound { .. }) => {
                return RevisionId::new(candidate).expect("a slug is a valid id");
            }
            _ => n += 1,
        }
        if n > 10_000 {
            return RevisionId::new(format!("revision-{}", s_hash(label))).expect("valid id");
        }
    }
}

fn s_hash(text: &str) -> String {
    gor_core::canon::sha256_hex(text.as_bytes()).chars().take(12).collect()
}

/// The history line of a yaw-only edit reads "Rotate <kind> <id> to <deg> degrees":
/// `describe` in `gor-scenario` words every `MoveEntity` as a move, so a `MoveEntity` that keeps
/// the entity where it already was (position unchanged, heading set) is rewritten here. `history`
/// has one row per applied command, in the order of `commands`.
pub fn translate_yaw_summaries(base: &World, commands: &[EditCommand], history: &mut [HistoryEntry]) {
    if commands.len() != history.len() {
        return;
    }
    let mut pos: std::collections::HashMap<gor_core::ids::EntityId, gor_core::geom::PointMm> =
        base.entities.iter().map(|(id, e)| (id.clone(), e.pos)).collect();
    for (command, row) in commands.iter().zip(history.iter_mut()) {
        match command {
            EditCommand::AddEntity { entity, .. } => {
                pos.insert(entity.id.clone(), entity.pos);
            }
            EditCommand::RemoveEntity { entity_id, .. } => {
                pos.remove(entity_id);
            }
            EditCommand::MoveEntity { entity_id, pos: to, yaw_mdeg, .. } => {
                if let (Some(yaw), Some(from)) = (yaw_mdeg, pos.get(entity_id))
                    && from == to
                    && let Some(rest) = row.summary.strip_prefix("Move ")
                    && let Some(ix) = rest.rfind(" to (")
                {
                    row.summary = format!("Rotate {} to {} degrees", &rest[..ix], gor_core::units::format_decimal(i64::from(*yaw), 3, 0));
                }
                pos.insert(entity_id.clone(), *to);
            }
            _ => {}
        }
    }
}

/// Make `rev` (or the baseline) the open revision: a clean draft continuing from it. On failure
/// nothing changes.
fn install(s: &mut ExerciseSession, store: StoreRef<'_>, rev: Option<&Revision>) -> Result<(), String> {
    let baseline = s.baseline.clone();
    // The recorded parent of the revision: replay it from the store (the baseline when there is none).
    let parent_world = rev.and_then(|r| match &r.parent {
        None => Some((baseline.clone(), "Baseline".to_string())),
        Some(pid) => {
            let loaded = gor_cli::worlds::open_stored_revision(store.ok()?, s.id.as_str(), pid.as_str()).ok()?;
            let world = loaded.revision.replay(&baseline).ok()?;
            Some((Arc::new(world), loaded.revision.label))
        }
    });
    let open_parent = rev.and_then(|r| r.parent.clone());
    let (open_world, commands, parent, label) = match rev {
        None => (baseline.clone(), Vec::new(), None, None),
        Some(r) => {
            let world = r
                .replay(&baseline)
                .map_err(|e| gor_cli::worlds::revision_error_message(s.id.as_str(), r.revision_id.as_str(), &e))?;
            (Arc::new(world), r.commands.clone(), Some(r.revision_id.clone()), Some(r.label.clone()))
        }
    };
    let mut draft = Draft::new(baseline, parent.clone());
    for (i, c) in commands.iter().enumerate() {
        draft.apply(c.clone()).map_err(|errors| {
            format!("command {} of the revision does not apply: {}", i + 1, gor_scenario::error::join_errors(&errors))
        })?;
    }
    let e = &mut s.edit;
    e.draft = draft;
    e.open_world = open_world;
    e.open_id = parent;
    e.open_label = label;
    e.open_commands = commands;
    e.open_parent = open_parent;
    e.parent_world = parent_world;
    e.refresh();
    Ok(())
}

fn reset_editor_view(s: &mut ExerciseSession) {
    s.edit.st = EditorState::default();
    s.view.selection = None;
    s.relief.clear();
}

/// Drop the journal of the draft that is being thrown away or has just been saved.
fn drop_journal(s: &mut ExerciseSession) {
    if let Some(j) = s.edit.journal.take()
        && let Err(e) = j.discard()
    {
        s.notice = Some(Notice::error(format!("The unsaved-draft journal could not be removed: {}", store_text(&e))));
    }
}

/// Keep the journal equal to the draft's command list (and gone when the draft is clean).
fn journal_sync(s: &mut ExerciseSession, store: StoreRef<'_>) {
    let Ok(store) = store else { return };
    if !s.edit.dirty {
        drop_journal(s);
        return;
    }
    let commands = s.edit.draft.commands();
    if s.edit.journal.is_none() {
        let created = DraftJournal::create(
            store,
            s.id.as_str(),
            s.edit.draft.parent().cloned(),
            &s.baseline.exercise.base_hash,
            None,
        );
        match created {
            Ok(j) => s.edit.journal = Some(j),
            Err(e) => {
                s.notice = Some(Notice::error(format!("This draft cannot be kept for crash recovery: {}", store_text(&e))));
                return;
            }
        }
    }
    let Some(journal) = s.edit.journal.as_mut() else { return };
    let outcome = (|| {
        if journal.len() > commands.len() {
            journal.truncate_to(commands.len())?;
        }
        for c in &commands[journal.len()..] {
            journal.append(c)?;
        }
        Ok::<(), StoreError>(())
    })();
    if let Err(e) = outcome {
        s.notice = Some(Notice::error(format!("The draft journal could not be written: {}", store_text(&e))));
    }
}

fn after_edit(s: &mut ExerciseSession, store: StoreRef<'_>) {
    s.edit.refresh();
    journal_sync(s, store);
}

fn centre_on_mm(s: &mut ExerciseSession, x_mm: i64, y_mm: i64) {
    s.view.camera.centre_on(x_mm as f64 / 1000.0, y_mm as f64 / 1000.0);
}

fn select_change(s: &mut ExerciseSession, change: Option<ChangeRef>) {
    let Some(change) = change else { return };
    let world = s.edit.draft.current();
    match change {
        ChangeRef::Entity(id) => {
            let pos = world.entity_pos(&id).or_else(|| s.baseline.entity_pos(&id));
            let present = world.entities.contains_key(&id);
            if let Some(p) = pos {
                centre_on_mm(s, p.x_mm, p.y_mm);
            }
            if present {
                s.view.selection = Some(Selection::Entity(id));
            }
        }
        ChangeRef::Closure(seg) => {
            let at = world.route_of_segment(&seg).map(|(route, ix)| {
                let (a, b) = route.segment_range_um(ix);
                route.point_at(a + (b - a) / 2)
            });
            if let Some(p) = at {
                centre_on_mm(s, p.x_mm, p.y_mm);
            }
            s.view.selection = Some(Selection::Segment(seg));
        }
        ChangeRef::Terrain => {
            if let Some(t) = &s.edit.changes.terrain {
                let (x, y) = ((t.bounds.min.x_mm + t.bounds.max.x_mm) / 2, (t.bounds.min.y_mm + t.bounds.max.y_mm) / 2);
                centre_on_mm(s, x, y);
            }
        }
    }
}

fn save(s: &mut ExerciseSession, store: StoreRef<'_>, label: &str) {
    let store = match store {
        Ok(st) => st,
        Err(why) => {
            s.edit.st.save_failed(vec![FieldError::new("label", format!("the profile folder is not open: {why}"))]);
            return;
        }
    };
    let id = unique_revision_id(store, s.id.as_str(), label);
    let rev = Revision::from_draft(&s.edit.draft, id.clone(), label);
    match store.save_revision(s.id.as_str(), &rev) {
        Ok(saved) => {
            // Reopen what was saved: a clean draft that continues from it.
            let notice = match install(s, Ok(store), Some(&rev)) {
                Ok(()) => {
                    drop_journal(s);
                    s.edit.st.saved();
                    let mut text = format!("Saved revision \"{label}\" ({id})");
                    if saved.already_stored {
                        text.push_str(": identical content was already stored");
                    }
                    Notice::info(text)
                }
                Err(e) => Notice::error(format!("Saved, but the revision could not be reopened: {e}")),
            };
            s.edit.branch = saved.conflict.as_ref().map(|c| BranchOffer {
                revision: rev.clone(),
                message: format!(
                    "Saved \"{label}\", but the latest revision is {} and this one continues from {}, so the latest was not moved. \
                     You can also keep a copy as a branch.",
                    c.expected_head.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string),
                    c.found_parent.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string),
                ),
            });
            s.notice = Some(notice);
            refresh_rows(s, Ok(store));
        }
        Err(e) => {
            // Nothing was committed (the store replaces files atomically): the draft is intact.
            s.edit.st.save_failed(vec![FieldError::new("label", store_text(&e))]);
            s.notice = Some(Notice::error(format!("The revision was not saved: {}", store_text(&e))));
        }
    }
}

/// Store a copy of the conflicting revision under a new ID and label ("Save as branch").
pub fn save_as_branch(s: &mut ExerciseSession, store: StoreRef<'_>) {
    let Ok(store) = store else { return };
    let Some(offer) = s.edit.branch.clone() else { return };
    let label = format!("{} (branch)", offer.revision.label);
    let id = unique_revision_id(store, s.id.as_str(), &label);
    match store.save_as_branch(s.id.as_str(), &offer.revision, id.as_str(), &label) {
        Ok(new_id) => {
            s.edit.branch = None;
            s.notice = Some(Notice::info(format!("Saved the branch \"{label}\" ({new_id}); the latest revision was not moved")));
            refresh_rows(s, Ok(store));
        }
        Err(e) => s.notice = Some(Notice::error(format!("The branch was not saved: {}", store_text(&e)))),
    }
}

fn open_revision(s: &mut ExerciseSession, store: StoreRef<'_>, id: &RevisionId) {
    let store = match store {
        Ok(st) => st,
        Err(why) => {
            s.notice = Some(Notice::error(format!("Revisions cannot be opened: {why}")));
            return;
        }
    };
    let loaded = match gor_cli::worlds::open_stored_revision(store, s.id.as_str(), id.as_str()) {
        Ok(l) => l,
        Err(e) => {
            s.notice = Some(Notice::error(e));
            return;
        }
    };
    match install(s, Ok(store), Some(&loaded.revision)) {
        Ok(()) => {
            drop_journal(s);
            reset_editor_view(s);
            s.edit.branch = None;
            let mut text = format!("Opened revision \"{}\" ({id})", loaded.revision.label);
            for n in &loaded.notices {
                text.push_str(&format!("; {} migrated from schema {} to {}", n.record, n.from_schema, n.to_schema));
            }
            s.notice = Some(Notice::info(text));
        }
        Err(e) => s.notice = Some(Notice::error(e)),
    }
}

fn open_baseline(s: &mut ExerciseSession) {
    if install(s, Err("no store needed"), None).is_ok() {
        drop_journal(s);
        reset_editor_view(s);
        s.edit.branch = None;
        s.notice = Some(Notice::info("Opened the baseline"));
    }
}

fn discard(s: &mut ExerciseSession, store: StoreRef<'_>) {
    // Back to what was open: its commands again.
    let rev = s.edit.open_id.clone().map(|id| Revision {
        schema_version: gor_scenario::REVISION_SCHEMA_VERSION,
        revision_id: id,
        parent: s.edit.open_parent.clone(),
        base_hash: s.baseline.exercise.base_hash.clone(),
        label: s.edit.open_label.clone().unwrap_or_default(),
        commands: s.edit.open_commands.clone(),
    });
    if install(s, store, rev.as_ref()).is_ok() {
        drop_journal(s);
        s.edit.st.errors.clear();
        s.relief.clear();
        s.notice = Some(Notice::info("Discarded the unsaved changes"));
    }
}

/// Apply one editor action as `gor_ui::editor`'s host contract describes.
pub fn handle(s: &mut ExerciseSession, store: StoreRef<'_>, action: EditorAction) {
    match action {
        EditorAction::Command(c) => match s.edit.draft.apply(c) {
            Ok(applied) => {
                s.relief.invalidate(applied.affected_chunks());
                s.edit.st.clear_errors();
                if !applied.is_already_applied() {
                    after_edit(s, store);
                }
            }
            Err(errors) => s.edit.st.report(errors),
        },
        EditorAction::Group(cs) => match s.edit.draft.apply_group(cs) {
            Ok(fx) => {
                s.relief.invalidate(&fx.affected_chunks);
                s.edit.st.clear_errors();
                after_edit(s, store);
            }
            Err(DraftError::Invalid { errors, .. }) => s.edit.st.report(errors),
            Err(other) => s.edit.st.report(vec![FieldError::new("changes", other.to_string())]),
        },
        EditorAction::Undo => {
            if let Some(fx) = s.edit.draft.undo() {
                s.relief.invalidate(&fx.affected_chunks);
                after_edit(s, store);
            }
        }
        EditorAction::Redo => {
            if let Some(fx) = s.edit.draft.redo() {
                s.relief.invalidate(&fx.affected_chunks);
                after_edit(s, store);
            }
        }
        EditorAction::SaveRevision { label } => save(s, store, &label),
        EditorAction::OpenRevision(id) => open_revision(s, store, &id),
        EditorAction::OpenBaseline => open_baseline(s),
        EditorAction::CompareWithParent(on) => {
            s.edit.st.compare = on;
            s.edit.refresh();
        }
        EditorAction::DiscardDraft => discard(s, store),
        EditorAction::SelectChange(c) => select_change(s, c),
        EditorAction::JumpToKm(metres) => {
            if let Some(route) = s.edit.draft.current().routes.values().next() {
                s.view.jump_to_chainage(route, metres.saturating_mul(1_000_000));
            }
        }
    }
}

/// Offer "recover the unsaved draft" and take the offer.
pub fn recover_draft(s: &mut ExerciseSession, store: StoreRef<'_>) {
    let Ok(store) = store else { return };
    let Some(offer) = s.edit.recover.clone() else { return };
    let (journal, recovered) = match DraftJournal::open(store, s.id.as_str(), &offer.draft_id) {
        Ok(x) => x,
        Err(e) => {
            s.notice = Some(Notice::error(format!("The unsaved draft cannot be read: {}", store_text(&e))));
            return;
        }
    };
    // The revision it continued from (its commands are the first ones of the journal).
    let parent_rev = match &recovered.parent {
        None => None,
        Some(id) => match gor_cli::worlds::open_stored_revision(store, s.id.as_str(), id.as_str()) {
            Ok(l) => Some(l.revision),
            Err(e) => {
                s.notice = Some(Notice::error(format!("The draft continued from revision {id}, which cannot be opened: {e}")));
                return;
            }
        },
    };
    if let Err(e) = install(s, Ok(store), parent_rev.as_ref()) {
        s.notice = Some(Notice::error(e));
        return;
    }
    // Replay the journal on top of the open revision (its first commands are already applied).
    let already = s.edit.open_commands.len();
    let mut failed = None;
    for (i, c) in recovered.commands.iter().enumerate() {
        if let Err(errors) = s.edit.draft.apply(c.clone()) {
            failed = Some((i, gor_scenario::error::join_errors(errors.as_slice())));
            break;
        }
    }
    let applied = s.edit.draft.command_count();
    reset_editor_view(s);
    s.edit.journal = Some(journal);
    s.edit.recover = None;
    s.edit.refresh();
    journal_sync(s, Ok(store));
    s.notice = Some(match failed {
        None => Notice::info(format!(
            "Recovered the unsaved draft: {} edit(s) on top of {}",
            applied.saturating_sub(already),
            s.edit.parent_label()
        )),
        Some((i, why)) => Notice::error(format!("Recovered {} of the draft's edits; edit {} does not apply: {why}", applied.saturating_sub(already), i + 1)),
    });
}

/// Throw the offered unsaved draft away.
pub fn discard_recoverable(s: &mut ExerciseSession, store: StoreRef<'_>) {
    let Ok(store) = store else { return };
    let Some(offer) = s.edit.recover.take() else { return };
    match store.discard_draft(s.id.as_str(), &offer.draft_id) {
        Ok(()) => s.notice = Some(Notice::info("Discarded the unsaved draft that was found")),
        Err(e) => s.notice = Some(Notice::error(store_text(&e))),
    }
}

impl AppCore {
    fn store_result(&self) -> Result<&Store, &str> {
        self.store.as_ref().map_err(String::as_str)
    }

    /// Apply one action of the editor screen.
    pub fn apply_editor(&mut self, action: EditorAction) {
        let store = self.store.as_ref().map_err(String::as_str);
        if let Some(s) = self.session.as_mut() {
            handle(s, store, action);
        }
    }

    /// Take the "recover the unsaved draft" offer.
    pub fn recover_draft(&mut self) {
        let store = self.store.as_ref().map_err(String::as_str);
        if let Some(s) = self.session.as_mut() {
            recover_draft(s, store);
        }
    }

    /// Refuse the "recover the unsaved draft" offer (the draft is deleted).
    pub fn discard_recoverable_draft(&mut self) {
        let store = self.store.as_ref().map_err(String::as_str);
        if let Some(s) = self.session.as_mut() {
            discard_recoverable(s, store);
        }
    }

    /// "Save as branch" after a save conflict.
    pub fn save_as_branch(&mut self) {
        let store = self.store.as_ref().map_err(String::as_str);
        if let Some(s) = self.session.as_mut() {
            save_as_branch(s, store);
        }
    }

    /// The store, or why there is none.
    pub fn store_ref(&self) -> Result<&Store, String> {
        self.store_result().map_err(str::to_owned)
    }
}
