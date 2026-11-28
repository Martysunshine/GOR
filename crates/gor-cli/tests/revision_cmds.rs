//! `revision list | show | diff | create-after-storm`, including the
//! persistence tie-in: a created revision reopens identically in a new
//! `Store`, and the installed baseline is byte for byte unchanged.

mod common;

use common::*;
use gor_core::ids::RevisionId;
use gor_exercise::ExercisePack;
use gor_scenario::EditCommand;
use gor_store::Store;
use std::path::Path;

fn after_storm_file(home: &Path) -> std::path::PathBuf {
    home.join("revisions").join("ridge-road").join("after-storm.json")
}

#[test]
fn create_after_storm_builds_the_reference_revision() {
    let home = temp_home();
    let out = gor(home.path(), &["revision", "create-after-storm"]).ok();
    let text = &out.out;

    // The five edits, in order, by the IDs the briefs name.
    for needle in [
        "Topple utility tower vy-tower",
        "Remove building vy-vacant-house",
        "Add debris debris-1",
        "Close segment seg-041",
        "Raise terrain",
    ] {
        assert!(text.contains(needle), "missing '{needle}' in:\n{text}");
    }
    // The terrain patch touches the two chunks either side of the seam.
    assert!(text.contains("c+0028_+0017") && text.contains("c+0029_+0017"), "{text}");
    // The change summary (the `diff` lines) and the canonical state hash.
    assert!(text.contains("added   debris-1"), "{text}");
    assert!(text.contains("status: standing -> fallen"), "{text}");
    assert!(text.contains("removed vy-vacant-house"), "{text}");
    assert!(text.contains("closed  seg-041  on ridge-road 41.000 km to 42.000 km"), "{text}");
    assert!(text.contains("summary  1 object toppled, 1 removed, 1 added"), "{text}");
    let hash_line = text.lines().find(|l| l.starts_with("state_hash ")).expect("state_hash line");
    assert_eq!(hash_line.len(), "state_hash ".len() + 64);

    // The stored record: label, base, five commands in the specified order.
    let store = Store::open(home.path()).unwrap();
    let loaded = store.open_revision("ridge-road", "after-storm").unwrap();
    let rev = &loaded.revision;
    assert_eq!(rev.label, "After storm");
    assert_eq!(rev.parent, None);
    let kinds: Vec<&str> = rev.commands.iter().map(EditCommand::type_name).collect();
    assert_eq!(kinds, ["set_entity_status", "remove_entity", "add_entity", "close_segment", "terrain_patch"]);
    match &rev.commands[2] {
        EditCommand::AddEntity { entity, .. } => assert_eq!(entity.id.as_str(), "debris-1"),
        other => panic!("{other:?}"),
    }
    match &rev.commands[4] {
        EditCommand::TerrainPatch { changes, .. } => assert!(!changes.is_empty()),
        other => panic!("{other:?}"),
    }
    assert!(loaded.notices.is_empty(), "a current revision needs no migration");
    assert_eq!(store.head("ridge-road").unwrap().unwrap().as_str(), "after-storm");
}

#[test]
fn a_created_revision_reopens_identically_and_the_baseline_pack_is_untouched() {
    let pack_dir = assets_dir().join("exercises").join("ridge-road");
    let before = hash_tree(&pack_dir);
    let pack_before = ExercisePack::open(&pack_dir).unwrap();
    let base_hash = pack_before.manifest().content_hash.clone();
    let baseline = pack_before.load_world().unwrap();

    let home = temp_home();
    let created = gor(home.path(), &["revision", "create-after-storm"]).ok();
    let printed_hash = created.out.lines().find_map(|l| l.strip_prefix("state_hash ")).unwrap().to_string();
    let file = after_storm_file(home.path());
    let bytes = std::fs::read(&file).unwrap();

    // A second creation is "already stored" and rewrites nothing.
    let again = gor(home.path(), &["revision", "create-after-storm"]).ok();
    assert!(again.out.contains("already stored"), "{}", again.out);
    assert_eq!(std::fs::read(&file).unwrap(), bytes);

    // A brand-new Store handle reopens it and reconstructs the edited state exactly.
    let store = Store::open(home.path()).unwrap();
    let loaded = store.open_revision("ridge-road", "after-storm").unwrap();
    assert_eq!(loaded.revision.base_hash, base_hash);
    let edited = loaded.revision.replay(&baseline).unwrap();
    assert_eq!(edited.state_hash(), printed_hash);
    assert_ne!(edited.state_hash(), baseline.state_hash(), "the edits changed the canonical state");
    assert!(edited.is_segment_closed(&"seg-041".parse().unwrap()));
    assert!(!baseline.is_segment_closed(&"seg-041".parse().unwrap()), "the baseline is unchanged");

    // `revision show` agrees, and so does `revision diff`.
    let shown = gor(home.path(), &["revision", "show", "after-storm"]).ok();
    assert!(shown.out.contains(&format!("state_hash {printed_hash}")), "{}", shown.out);
    assert!(shown.out.contains("5 commands"), "{}", shown.out);

    // The installed pack: every file, byte for byte, and its recorded hash.
    assert_eq!(hash_tree(&pack_dir), before, "the installed exercise pack was modified");
    let pack_after = ExercisePack::open(&pack_dir).unwrap();
    pack_after.verify().unwrap();
    assert_eq!(pack_after.manifest().content_hash, base_hash);
    assert_eq!(pack_after.load_world().unwrap().state_hash(), baseline.state_hash());
}

#[test]
fn list_show_and_diff_describe_the_revision_with_ids_and_route_distance() {
    let home = temp_home();
    let empty = gor(home.path(), &["revision", "list"]).ok();
    assert!(empty.out.contains("no revisions") && empty.out.contains("create-after-storm"), "{}", empty.out);
    gor(home.path(), &["revision", "create-after-storm"]).ok();

    let list = gor(home.path(), &["revision", "list"]).ok();
    assert_eq!(list.out.lines().count(), 1, "{}", list.out);
    assert!(list.out.contains("after-storm  parent (none)  5 commands  \"After storm\"  [HEAD]"), "{}", list.out);

    let show = gor(home.path(), &["revision", "show", "after-storm"]).ok();
    assert!(show.out.starts_with("revision after-storm  \"After storm\""), "{}", show.out);
    assert!(show.out.contains("(after-storm-04-close-segment)"), "{}", show.out);

    let diff = gor(home.path(), &["revision", "diff", "after-storm"]).ok();
    assert!(diff.out.contains("compared with the installed baseline"), "{}", diff.out);
    let at_lines: Vec<&str> = diff.out.lines().filter(|l| l.contains("  at 41.")).collect();
    assert_eq!(at_lines.len(), 3, "route distance on every object entry:\n{}", diff.out);
    assert!(diff.out.contains("height change 100 to 1500 mm") && diff.out.contains("near 41.507 km"), "{}", diff.out);
    assert!(diff.out.contains("added   debris-1  debris"), "{}", diff.out);
    assert!(diff.out.contains("removed vy-vacant-house  building"), "{}", diff.out);
    assert!(diff.out.contains("changed vy-tower  utility_tower"), "{}", diff.out);
    assert!(diff.out.contains("89 samples") && diff.out.contains("c+0028_+0017, c+0029_+0017"), "{}", diff.out);

    // Compared with itself there is nothing to report.
    let none = gor(home.path(), &["revision", "diff", "after-storm", "--against", "after-storm"]).ok();
    assert!(none.out.contains("no changes"), "{}", none.out);
}

#[test]
fn revision_list_is_sorted_by_id() {
    let home = temp_home();
    // Three revisions made from the same commands under different IDs.
    let baseline = gor_cli::worlds::load_baseline(&gor_cli::AssetRoot::at(assets_dir()), "ridge-road").unwrap();
    let store = Store::open(home.path()).unwrap();
    for id in ["zeta", "alpha", "mid"] {
        let rid: RevisionId = id.parse().unwrap();
        let built = gor_cli::storm::build_after_storm(&baseline, &rid, id).unwrap();
        store.save_revision("ridge-road", &built.revision).unwrap();
    }
    let list = gor(home.path(), &["revision", "list"]).ok();
    let ids: Vec<&str> = list.out.lines().map(|l| l.split_whitespace().next().unwrap()).collect();
    assert_eq!(ids, ["alpha", "mid", "zeta"], "{}", list.out);
}

#[test]
fn a_legacy_revision_reports_its_migration_and_is_not_changed() {
    let home = temp_home();
    let dir = home.path().join("revisions").join("ridge-road");
    std::fs::create_dir_all(&dir).unwrap();
    let legacy = repo_root().join("fixtures").join("legacy").join("revision-v0-after-storm.json");
    let target = dir.join("after-storm.json");
    std::fs::copy(&legacy, &target).unwrap();
    let before = std::fs::read(&target).unwrap();

    let list = gor(home.path(), &["revision", "list"]).ok();
    assert!(list.out.contains("[legacy schema, migrated in memory]"), "{}", list.out);

    let show = gor(home.path(), &["revision", "show", "after-storm"]).ok();
    let notice = show.out.lines().find(|l| l.starts_with("notice:")).expect("a migration notice");
    assert!(notice.contains("schema 0 to 1"), "{notice}");
    assert!(show.out.contains("schema 0"), "the file's own schema is shown: {}", show.out);
    // It was made on a different base, which is said plainly rather than hidden.
    assert!(show.out.contains("not replayable on the installed pack"), "{}", show.out);

    let diff = gor(home.path(), &["revision", "diff", "after-storm"]).code(1);
    assert!(diff.out.contains("notice:"), "notices are reported even when the replay fails: {}", diff.out);
    assert!(diff.err.contains("different version of the exercise pack") && diff.err.contains("Remedy"), "{}", diff.err);
    assert_eq!(std::fs::read(&target).unwrap(), before, "opening never rewrites the legacy file");

    // Creating After storm over a different stored revision of that ID is refused, nothing overwritten.
    let create = gor(home.path(), &["revision", "create-after-storm"]).code(1);
    assert!(create.err.contains("after-storm") && create.err.contains("nothing was overwritten"), "{}", create.err);
    assert_eq!(std::fs::read(&target).unwrap(), before);
}

#[test]
fn errors_name_the_record_and_say_what_to_do() {
    let home = temp_home();
    let unknown = gor(home.path(), &["revision", "show", "after-storm"]).code(1);
    assert!(unknown.err.contains("'after-storm'") && unknown.err.contains("create-after-storm"), "{}", unknown.err);

    let bad_id = gor(home.path(), &["revision", "show", "Not Valid"]).code(1);
    assert!(bad_id.err.contains("'Not Valid'"), "{}", bad_id.err);

    let bad_new = gor(home.path(), &["revision", "create-after-storm", "--id", "Not Valid"]).code(1);
    assert!(bad_new.err.contains("'Not Valid'") && bad_new.err.contains("Remedy"), "{}", bad_new.err);

    let bad_exercise = gor(home.path(), &["revision", "show", "x", "--exercise", "nowhere"]).code(1);
    assert!(bad_exercise.err.contains("nowhere"), "{}", bad_exercise.err);

    // A damaged revision file is named, left as it is, and does not hide the others.
    gor(home.path(), &["revision", "create-after-storm"]).ok();
    let broken = home.path().join("revisions").join("ridge-road").join("broken.json");
    std::fs::write(&broken, b"{ this is not a revision").unwrap();
    let show = gor(home.path(), &["revision", "show", "broken"]).code(1);
    assert!(show.err.contains("broken.json") && show.err.contains("Remedy"), "{}", show.err);
    assert_eq!(std::fs::read(&broken).unwrap(), b"{ this is not a revision");
    let list = gor(home.path(), &["revision", "list"]).ok();
    assert!(list.out.contains("after-storm"), "{}", list.out);
    assert!(list.err.contains("broken.json") && list.err.contains("left as it is"), "{}", list.err);
}

#[test]
fn a_wrong_assets_folder_is_refused_with_a_remedy() {
    let home = temp_home();
    let empty = temp_home();
    std::fs::create_dir_all(empty.path().join("exercises")).unwrap();
    let out = gor_assets(empty.path(), home.path(), &["revision", "create-after-storm"]).code(1);
    assert!(out.err.contains("ridge-road") && out.err.contains("not installed"), "{}", out.err);
    assert!(out.err.contains("--assets"), "{}", out.err);
    // And the profile directory got no revision.
    assert!(!after_storm_file(home.path()).exists());
}
