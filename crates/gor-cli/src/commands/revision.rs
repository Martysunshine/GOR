//! `revision list | show | diff | create-after-storm`.
//!
//! A revision file holds the full command list from the installed baseline
//! (decision D-25). Opening one replays it on the baseline; the installed
//! pack is never changed. Opening always reports migration notices.

use super::fail;
use crate::assets::AssetRoot;
use crate::fmt::{km, short};
use crate::home::{open_store, store_message};
use crate::storm::{AFTER_STORM_LABEL, AFTER_STORM_REVISION_ID, build_after_storm};
use crate::worlds::{load_baseline, open_stored_revision, open_with_revision, print_notices, revision_error_message};
use gor_core::ids::RevisionId;
use gor_exercise::ridge_road;
use gor_scenario::{ChangeKind, ChangeSet, Draft, diff};
use gor_store::Store;
use std::io::Write;
use std::path::Path;

/// The exercise the revision commands use unless `--exercise` says otherwise.
pub const DEFAULT_EXERCISE: &str = ridge_road::EXERCISE_ID;

/// Print a change set: one line per added, changed or removed entry, with IDs
/// and route distance, then the short summary.
pub fn print_changes(changes: &ChangeSet, out: &mut dyn Write) {
    if changes.is_empty() {
        let _ = writeln!(out, "no changes");
        return;
    }
    for e in &changes.entities {
        let at = e.route_distance_um.map_or_else(String::new, |d| format!("  at {}", km(d)));
        let detail = if e.changes.is_empty() {
            String::new()
        } else {
            format!(
                "  {}",
                e.changes
                    .iter()
                    .map(|c| format!("{}: {} -> {}", c.field, c.before, c.after))
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        };
        let _ = writeln!(
            out,
            "{:<8}{}  {}  \"{}\"{at}{detail}",
            e.kind.label(),
            e.entity_id,
            e.entity_kind.key(),
            e.name
        );
    }
    for c in &changes.closures {
        let verb = match c.kind {
            ChangeKind::Added => "closed",
            ChangeKind::Removed => "reopened",
            ChangeKind::Changed => "changed",
        };
        let span = c.span.as_ref().map_or_else(String::new, |s| {
            format!("  on {} {} to {}", s.route_id, km(s.start_um), km(s.end_um))
        });
        let _ = writeln!(out, "{verb:<8}{}{span}", c.segment_id);
    }
    if let Some(t) = &changes.terrain {
        let what = match (t.raised, t.lowered) {
            (_, 0) => "raised",
            (0, _) => "lowered",
            _ => "reshaped",
        };
        let chunks: Vec<String> = t.chunks.iter().map(|c| c.file_stem()).collect();
        let near = t.route_distance_um.map_or_else(String::new, |d| format!("  near {}", km(d)));
        let _ = writeln!(
            out,
            "{what:<8}terrain  {} samples ({} raised, {} lowered)  height change {} to {} mm  chunks {}{near}",
            t.samples_changed,
            t.raised,
            t.lowered,
            t.min_delta_mm,
            t.max_delta_mm,
            chunks.join(", ")
        );
    }
    for line in changes.summary_lines() {
        let _ = writeln!(out, "summary  {line}");
    }
}

fn open_store_or(home: &Path, err: &mut dyn Write) -> Result<Store, i32> {
    open_store(home).map_err(|e| fail(err, e))
}

/// `revision list [--exercise ID]`
pub fn list(home: &Path, exercise: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let store = match open_store_or(home, err) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let list = match store.list_revisions(exercise) {
        Ok(l) => l,
        Err(e) => return fail(err, store_message(&e)),
    };
    if list.revisions.is_empty() && list.unreadable.is_empty() {
        let _ = writeln!(
            out,
            "no revisions of '{exercise}' in {} (run `gor-headless revision create-after-storm` to make the reference one)",
            home.display()
        );
        return 0;
    }
    for r in &list.revisions {
        let _ = writeln!(
            out,
            "{}  parent {}  {} command{}  \"{}\"{}{}",
            r.revision_id,
            r.parent.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string),
            r.command_count,
            if r.command_count == 1 { "" } else { "s" },
            r.label,
            if r.is_head { "  [HEAD]" } else { "" },
            if r.legacy { "  [legacy schema, migrated in memory]" } else { "" }
        );
    }
    for u in &list.unreadable {
        let _ = writeln!(
            err,
            "warning: {} cannot be read: {}. Remedy: the file was left as it is; restore it from a backup",
            u.path.display(),
            u.error
        );
    }
    0
}

/// `revision show <id>`: the record, its notices, its commands and the
/// canonical state hash of the edited world.
pub fn show(
    assets: &AssetRoot,
    home: &Path,
    exercise: &str,
    id: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let store = match open_store_or(home, err) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let loaded = match open_stored_revision(&store, exercise, id) {
        Ok(l) => l,
        Err(e) => return fail(err, e),
    };
    let rev = &loaded.revision;
    let _ = writeln!(out, "revision {}  \"{}\"", rev.revision_id, rev.label);
    let _ = writeln!(
        out,
        "exercise {exercise}  base {}  parent {}  schema {}  {} command{}",
        short(&rev.base_hash),
        rev.parent.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string),
        loaded.source_schema,
        rev.commands.len(),
        if rev.commands.len() == 1 { "" } else { "s" }
    );
    let _ = writeln!(out, "file     {}  sha256 {}", loaded.path.display(), loaded.file_sha256);
    print_notices(&loaded, out);

    // Replay on the installed baseline, command by command, for readable lines.
    let baseline = match load_baseline(assets, exercise) {
        Ok(b) => b,
        Err(e) => return fail(err, e),
    };
    let mut draft = Draft::new(baseline.clone(), rev.parent.clone());
    let mut replayable = baseline.exercise.base_hash == rev.base_hash;
    if replayable {
        for cmd in &rev.commands {
            if draft.apply(cmd.clone()).is_err() {
                replayable = false;
                break;
            }
        }
    }
    if replayable {
        for h in draft.history() {
            let _ = writeln!(out, "  {:>2}. {}  ({})", h.index + 1, h.summary, h.command_id);
        }
        match rev.replay(&baseline) {
            Ok(world) => {
                let _ = writeln!(out, "state_hash {}", world.state_hash());
            }
            Err(e) => return fail(err, revision_error_message(exercise, id, &e)),
        }
    } else {
        for (i, cmd) in rev.commands.iter().enumerate() {
            let _ = writeln!(out, "  {:>2}. {}  ({})", i + 1, cmd.type_name(), cmd.command_id());
        }
        match rev.replay(&baseline) {
            Ok(_) => {}
            Err(e) => {
                let _ = writeln!(
                    out,
                    "not replayable on the installed pack ({}): {}",
                    short(&baseline.exercise.base_hash),
                    revision_error_message(exercise, id, &e)
                );
            }
        }
    }
    0
}

/// `revision diff <id> [--against ID|baseline]`: added, changed and removed,
/// against the parent revision (or the baseline when it has none).
pub fn diff_cmd(
    assets: &AssetRoot,
    home: &Path,
    exercise: &str,
    id: &str,
    against: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let store = match open_store_or(home, err) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let after = match open_with_revision(assets, &store, exercise, Some(id), out) {
        Ok(o) => o,
        Err(e) => return fail(err, e),
    };
    let parent = after.revision.as_ref().and_then(|l| l.revision.parent.as_ref().map(ToString::to_string));
    let (target, label) = match (against, parent) {
        (Some("baseline"), _) | (None, None) => (None, "the installed baseline".to_string()),
        (Some(other), _) => (Some(other.to_string()), format!("revision {other}")),
        (None, Some(p)) => (Some(p.clone()), format!("its parent, revision {p}")),
    };
    let before = match &target {
        None => after.baseline.clone(),
        Some(t) => match open_with_revision(assets, &store, exercise, Some(t), out) {
            Ok(o) => o.world,
            Err(e) => return fail(err, e),
        },
    };
    let _ = writeln!(out, "revision {id} compared with {label}");
    let changes = diff(&before, &after.world);
    print_changes(&changes, out);
    let _ = writeln!(out, "state_hash {}", after.world.state_hash());
    0
}

/// `revision create-after-storm [--id after-storm]`: build the reference
/// "After storm" revision with the editor's commands and save it.
pub fn create_after_storm(
    assets: &AssetRoot,
    home: &Path,
    id: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let id_text = id.unwrap_or(AFTER_STORM_REVISION_ID);
    let rev_id: RevisionId = match id_text.parse() {
        Ok(i) => i,
        Err(e) => {
            return fail(
                err,
                format!("revision id '{id_text}' is not valid: {e}. Remedy: use lowercase letters, digits, '-', '_' or '.'"),
            );
        }
    };
    let baseline = match load_baseline(assets, DEFAULT_EXERCISE) {
        Ok(b) => b,
        Err(e) => return fail(err, e),
    };
    let store = match open_store_or(home, err) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let build = match build_after_storm(&baseline, &rev_id, AFTER_STORM_LABEL) {
        Ok(b) => b,
        Err(e) => return fail(err, e),
    };
    let saved = match store.save_revision(DEFAULT_EXERCISE, &build.revision) {
        Ok(s) => s,
        Err(e) => return fail(err, store_message(&e)),
    };
    // Reopen what was stored, exactly as any later session will.
    let reopened = match store.open_revision(DEFAULT_EXERCISE, rev_id.as_str()) {
        Ok(l) => l,
        Err(e) => return fail(err, store_message(&e)),
    };
    let edited = match reopened.revision.replay(&baseline) {
        Ok(w) => w,
        Err(e) => return fail(err, revision_error_message(DEFAULT_EXERCISE, rev_id.as_str(), &e)),
    };
    let reopened_ok = reopened.revision == build.revision;

    let _ = writeln!(out, "revision {}  \"{}\"", rev_id, build.revision.label);
    let _ = writeln!(
        out,
        "{}  {}",
        if saved.already_stored { "already stored (identical, nothing rewritten)" } else { "saved" },
        saved.path.display()
    );
    let _ = writeln!(
        out,
        "base {}  parent (none)  {} commands from the installed baseline  HEAD {}",
        short(&build.revision.base_hash),
        build.revision.commands.len(),
        saved.head.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string)
    );
    if let Some(c) = &saved.conflict {
        let _ = writeln!(
            out,
            "note: stored, but HEAD was not moved: it is {} and this revision's parent is {}",
            c.expected_head.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string),
            c.found_parent.as_ref().map_or_else(|| "(none)".to_string(), ToString::to_string)
        );
    }
    for h in build.draft.history() {
        let _ = writeln!(out, "  {:>2}. {}  ({})", h.index + 1, h.summary, h.command_id);
    }
    let _ = writeln!(
        out,
        "terrain patch touches chunks {}",
        build.patch_chunks.iter().map(|c| c.file_stem()).collect::<Vec<_>>().join(", ")
    );
    print_changes(&diff(&baseline, &edited), out);
    let _ = writeln!(
        out,
        "reopened from the store: {}",
        if reopened_ok { "identical to what was built" } else { "DIFFERENT from what was built" }
    );
    let _ = writeln!(out, "state_hash {}", edited.state_hash());
    if reopened_ok {
        0
    } else {
        fail(err, "the stored revision differs from the one built. Remedy: report this; the stored file was not modified")
    }
}
