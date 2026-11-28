//! `plan demo | validate`, `run`, `run-manifest`, and the parity requirement
//! of brief 03 (acceptance row 5): the same immutable inputs give the same
//! canonical event digest and the same recording however the run is driven.

mod common;

use common::*;
use gor_cli::demo::{
    STAGE3_DURATION_TICKS, STAGE3_OUTAGE, Stage3Variant, builtin_registry, stage3_manifest, stage3_plan,
};
use gor_cli::parity::{SplitMix64, drive_with_pauses};
use gor_cli::runs::read_run_dir;
use gor_cli::{AssetRoot, storm};
use gor_core::world::World;
use gor_profiles::builtin_profiles;
use gor_sim::{Engine, RunController, RunPlan, RunRecord};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn read_plan(path: &Path) -> RunPlan {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn edit_json(from: &Path, to: &Path, edit: impl FnOnce(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(&std::fs::read_to_string(from).unwrap()).unwrap();
    edit(&mut value);
    std::fs::write(to, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    to.display().to_string()
}

fn baseline_world() -> Arc<World> {
    gor_cli::worlds::load_baseline(&AssetRoot::at(assets_dir()), "ridge-road").unwrap()
}

#[test]
fn plan_demo_writes_the_stage3_plan_for_both_variants() {
    let f = fixture();
    let baseline = read_plan(&f.baseline_plan);
    let after = read_plan(&f.after_plan);

    // What the brief and the task ask for.
    assert_eq!(baseline.plan_id.as_str(), "stage3-baseline");
    assert_eq!(after.plan_id.as_str(), "stage3-after-storm");
    assert_eq!((baseline.seed, baseline.tick_ms, baseline.duration_ticks), (1, 1000, STAGE3_DURATION_TICKS));
    assert_eq!(STAGE3_DURATION_TICKS, 2_400, "long enough: the rover finishes at tick 1,853");
    assert_eq!(baseline.events.len(), 1);
    assert_eq!((baseline.events[0].start_tick, baseline.events[0].end_tick), STAGE3_OUTAGE);
    assert_eq!(STAGE3_OUTAGE, (200, 420));
    assert_eq!(baseline.vehicles.len(), 2);
    let json = serde_json::to_value(&baseline).unwrap();
    assert_eq!(json["vehicles"][1]["vehicle_id"], "rover-1");
    assert_eq!(json["vehicles"][1]["profile_id"], "valley-rover-v1");
    assert_eq!(
        json["vehicles"][1]["task"],
        json!({
            "type": "road", "route_id": "ridge-road",
            "start_um": 36_000_000_000_i64, "end_um": 47_000_000_000_i64,
            "stops": ["mast-hill", "valley-yard", "ridge-pumping"]
        })
    );
    assert_eq!(json["vehicles"][0]["profile_id"], "ridge-camera-v1");
    assert_eq!(json["vehicles"][0]["task"], json!({"type": "air_path", "path_id": "valley-yard-loop", "laps": 1}));
    // Profile versions are the builtin ones, pinned by content hash (buffer 20 for the camera).
    let builtin = builtin_profiles();
    assert_eq!(builtin[0].buffer_limit, 20);
    assert_eq!(baseline.vehicles[0].profile_hash, builtin[0].content_hash());
    assert_eq!(baseline.vehicles[1].profile_hash, builtin[1].content_hash());

    // The pair differs in exactly the revision (and its name and title).
    assert_eq!(baseline.exercise.revision_id, None);
    assert_eq!(after.exercise.revision_id.as_ref().map(|r| r.as_str()), Some("after-storm"));
    let mut normalised = after.clone();
    normalised.exercise.revision_id = None;
    normalised.plan_id = baseline.plan_id.clone();
    normalised.title = baseline.title.clone();
    assert_eq!(normalised, baseline);

    // The library function other crates call builds the very same plan the CLI wrote.
    let world = baseline_world();
    let registry = builtin_registry();
    assert_eq!(stage3_plan(&world, &registry, Stage3Variant::Baseline).unwrap(), baseline);
    assert_eq!(stage3_plan(&world, &registry, Stage3Variant::AfterStorm).unwrap(), after);
    // Without --out the same JSON goes to stdout.
    let printed = gor(&f.home, &["plan", "demo"]).ok();
    assert_eq!(printed.out, std::fs::read_to_string(&f.baseline_plan).unwrap());
}

#[test]
fn plan_validate_accepts_the_demo_plans() {
    let f = fixture();
    for plan in [&f.baseline_plan, &f.after_plan] {
        let out = gor(&f.home, &["plan", "validate", plan.to_str().unwrap()]).ok();
        assert!(out.out.starts_with("OK  plan stage3-"), "{}", out.out);
        assert!(out.out.contains("2 vehicles") && out.out.contains("2400 ticks"), "{}", out.out);
    }
}

#[test]
fn plan_validate_prints_every_field_path() {
    let f = fixture();
    let dir = temp_home();
    let bad = dir.path().join("bad.plan.json");
    let file = edit_json(&f.baseline_plan, &bad, |v| {
        v["vehicles"][0]["profile_hash"] = json!("0".repeat(64));
        v["vehicles"][1]["task"]["stops"] = json!(["mast-hill", "no-such-stop"]);
        v["events"][0]["end_tick"] = json!(150);
        v["tick_ms"] = json!(0);
    });
    let out = gor(&f.home, &["plan", "validate", &file]).code(1);
    for field in [
        "vehicles[0].profile_hash",
        "vehicles[1].task.stops[1]",
        "events[0].end_tick",
        "tick_ms",
    ] {
        assert!(out.err.contains(field), "missing {field}:\n{}", out.err);
    }
    assert!(out.err.contains("4 problems"), "{}", out.err);
    assert!(out.err.contains("install-builtin"), "an unknown profile version says how to get it: {}", out.err);
    assert!(out.err.contains(&file), "{}", out.err);
}

#[test]
fn run_and_plan_inputs_that_cannot_be_read_name_the_file() {
    let f = fixture();
    let dir = temp_home();
    let missing = dir.path().join("missing.plan.json").display().to_string();
    for cmd in [&["run", missing.as_str(), "--no-store"][..], &["plan", "validate", missing.as_str()][..]] {
        let out = gor(&f.home, cmd).code(1);
        assert!(out.err.contains(&missing) && out.err.contains("Remedy"), "{}", out.err);
    }

    let garbage = dir.path().join("garbage.plan.json");
    std::fs::write(&garbage, "{ nope").unwrap();
    let garbage = garbage.display().to_string();
    let out = gor(&f.home, &["run", &garbage, "--no-store"]).code(1);
    assert!(out.err.contains(&garbage) && out.err.contains("not a valid run plan"), "{}", out.err);

    // An unknown property is refused, not ignored.
    let extra = dir.path().join("extra.plan.json");
    let extra = edit_json(&f.baseline_plan, &extra, |v| v["turbo"] = json!(true));
    let out = gor(&f.home, &["run", &extra, "--no-store"]).code(1);
    assert!(out.err.contains(&extra) && out.err.contains("turbo"), "{}", out.err);
}

#[test]
fn a_plan_for_another_base_is_refused_naming_both_hashes() {
    let f = fixture();
    let dir = temp_home();
    let wrong = dir.path().join("wrong-base.plan.json");
    let file = edit_json(&f.baseline_plan, &wrong, |v| v["exercise"]["base_hash"] = json!("ab".repeat(32)));
    let real = f.baseline.manifest.plan.exercise.base_hash.clone();
    for cmd in ["run", "plan"] {
        let args: Vec<&str> =
            if cmd == "run" { vec!["run", &file, "--no-store"] } else { vec!["plan", "validate", &file] };
        let out = gor(&f.home, &args).code(1);
        assert!(out.err.contains("exercise.base_hash"), "{}", out.err);
        assert!(out.err.contains("abababababab") && out.err.contains(&real[..12]), "both hashes: {}", out.err);
        assert!(out.err.contains(&file) && out.err.contains("Remedy"), "{}", out.err);
    }
    // And a plan for an exercise that is not installed.
    let other = dir.path().join("other.plan.json");
    let file = edit_json(&f.baseline_plan, &other, |v| v["exercise"]["exercise_id"] = json!("elsewhere"));
    let out = gor(&f.home, &["run", &file, "--no-store"]).code(1);
    assert!(out.err.contains("'elsewhere'") && out.err.contains("not installed") && out.err.contains("ridge-road"), "{}", out.err);
}

#[test]
fn run_baseline_proceeds_and_records_the_five_files() {
    let f = fixture();
    let home = temp_home();
    // The baseline plan needs no stored revision and no stored profile (builtins resolve).
    let out = gor(home.path(), &["run", f.baseline_plan.to_str().unwrap()]).ok();
    let text = &out.out;
    assert!(text.contains("plan         stage3-baseline"), "{text}");
    assert!(text.contains("revision     baseline (no revision)"), "{text}");
    assert!(text.contains("ticks        2400 of 2400 planned"), "{text}");
    assert!(text.contains(&format!("event digest {}", f.baseline.summary.event_digest)), "{text}");
    assert!(text.contains("observations captured 241  delivered 241  delayed 22  overflow 0  undelivered 0"), "{text}");
    assert!(text.contains("stops        completed 3/3 [mast-hill, ridge-pumping, valley-yard]  unfinished []"), "{text}");
    assert!(text.contains("never blocked"), "{text}");
    assert!(text.contains(gor_core::INDICATIVE_LABEL), "{text}");

    // Stored through the store, as five files.
    let run_dir = home.path().join("runs").join(f.baseline.manifest.plan.plan_id.as_str().to_string() + "-" + &f.baseline.summary.manifest_hash[..12]);
    for name in ["manifest.json", "events.jsonl", "observations.jsonl", "states.jsonl", "summary.json"] {
        assert!(run_dir.join(name).is_file(), "{name} missing in {}", run_dir.display());
    }
    // The same run again is "already stored", not a second copy.
    let again = gor(home.path(), &["run", f.baseline_plan.to_str().unwrap()]).ok();
    assert!(again.out.contains("already stored, identical"), "{}", again.out);
}

#[test]
fn run_after_storm_stops_at_the_closure_and_records_the_segment() {
    let f = fixture();
    let text = gor(&f.home, &["run", f.after_plan.to_str().unwrap(), "--no-store"]).ok().out;
    assert!(text.contains("revision     after-storm"), "{text}");
    assert!(text.contains("first blocked at tick 838 on segment seg-041"), "{text}");
    assert!(text.contains("stops        completed 1/3 [mast-hill]  unfinished [ridge-pumping, valley-yard]"), "{text}");
    // The drone is unaffected by the road closure.
    assert!(text.contains("stops        completed 1/1 [valley-yard]"), "{text}");
    assert!(text.contains("run id       stage3-after-storm-") && text.contains("not saved (--no-store)"), "{text}");
    assert_ne!(f.after.summary.event_digest, f.baseline.summary.event_digest);
}

#[test]
fn run_on_a_revision_that_is_not_stored_says_how_to_create_it() {
    let f = fixture();
    let home = temp_home();
    let out = gor(home.path(), &["run", f.after_plan.to_str().unwrap(), "--no-store"]).code(1);
    assert!(out.err.contains("revision 'after-storm'") && out.err.contains("create-after-storm"), "{}", out.err);
    assert!(out.err.contains(&home.path().display().to_string()), "names the profile directory: {}", out.err);
}

#[test]
fn the_revision_option_overrides_the_plans_own() {
    let f = fixture();
    // The baseline plan run on the stored After storm gives the same run as the After storm plan.
    let dir = temp_home();
    let out_dir = dir.path().join("run");
    gor(&f.home, &["run", f.baseline_plan.to_str().unwrap(), "--revision", "after-storm", "--out", out_dir.to_str().unwrap()])
        .ok();
    let record = read_run_dir(&out_dir).unwrap();
    assert_eq!(record.summary.event_digest, f.after.summary.event_digest);
    assert_eq!(record.manifest.plan.exercise.revision_id.as_ref().map(|r| r.as_str()), Some("after-storm"));

    let bad = gor(&f.home, &["run", f.baseline_plan.to_str().unwrap(), "--revision", "Not Valid", "--no-store"]).code(1);
    assert!(bad.err.contains("--revision 'Not Valid'"), "{}", bad.err);
}

#[test]
fn out_writes_a_folder_and_conflicting_options_are_a_usage_error() {
    let f = fixture();
    let dir = temp_home();
    let out_dir = dir.path().join("record");
    let ok = gor(&f.home, &["run", f.baseline_plan.to_str().unwrap(), "--out", out_dir.to_str().unwrap()]).ok();
    assert!(ok.out.contains("written to"), "{}", ok.out);
    let record = read_run_dir(&out_dir).unwrap();
    assert_eq!(record, f.baseline);

    // Re-running into the same folder is fine (identical bytes); a different run is refused.
    gor(&f.home, &["run", f.baseline_plan.to_str().unwrap(), "--out", out_dir.to_str().unwrap()]).ok();
    let clash = gor(&f.home, &["run", f.after_plan.to_str().unwrap(), "--out", out_dir.to_str().unwrap()]).code(1);
    assert!(clash.err.contains("already exists and differs") && clash.err.contains("Remedy"), "{}", clash.err);
    assert_eq!(read_run_dir(&out_dir).unwrap(), f.baseline, "the first record was not overwritten");

    let usage = gor(
        &f.home,
        &["run", f.baseline_plan.to_str().unwrap(), "--out", out_dir.to_str().unwrap(), "--no-store"],
    )
    .code(2);
    assert!(usage.err.contains("--no-store and --out"), "{}", usage.err);
}

// ---------------------------------------------------------------------------
// Parity (brief 03 acceptance row 5)
// ---------------------------------------------------------------------------

/// Identical inputs, three ways: (a) `run`, (b) a `RunController` driven with
/// random pauses, single steps and `frame(n)` for several n, (c) `run-manifest`
/// on the manifest file (a) wrote. Digests and whole recordings must be identical.
#[test]
fn parity_run_controller_and_run_manifest_agree_for_both_variants() {
    let f = fixture();
    let baseline = baseline_world();
    let registry = builtin_registry();
    let worlds = [
        (Stage3Variant::Baseline, Arc::clone(&baseline), &f.baseline),
        (Stage3Variant::AfterStorm, storm::after_storm_world(&baseline).unwrap(), &f.after),
    ];
    for (variant, world, via_run) in worlds {
        let manifest = stage3_manifest(&world, &registry, variant).unwrap();
        // The manifest `run` wrote is the manifest the library compiles.
        assert_eq!(&via_run.manifest, &manifest, "{}", variant.key());
        let digest = via_run.summary.event_digest.clone();

        // (b) random drives, several seeds; some with a mid-run reset.
        let mut sizes_used_total = 0;
        for (i, seed) in [1u64, 2, 3, 0xDEAD_BEEF, 20_261_128].into_iter().enumerate() {
            let engine = Engine::new(Arc::clone(&world), manifest.clone()).unwrap();
            let mut controller = RunController::new(engine);
            let mut rng = SplitMix64::new(seed);
            let stats = drive_with_pauses(&mut controller, &mut rng, u32::from(i % 2 == 1)).unwrap();
            assert!(stats.pauses > 0 && stats.steps > 0 && stats.frames > 0, "seed {seed}: {stats:?}");
            sizes_used_total += stats.frame_sizes;
            let driven = RunRecord::from_engine(controller.engine());
            assert_eq!(driven.summary.event_digest, digest, "{} seed {seed}", variant.key());
            assert_eq!(&driven, via_run, "identical recordings, {} seed {seed}", variant.key());
        }
        assert!(sizes_used_total >= 8, "several different frame sizes were used ({sizes_used_total})");

        // (c) run-manifest on the file (a) stored.
        let manifest_file = if variant == Stage3Variant::Baseline {
            f.baseline_dir.join("manifest.json")
        } else {
            f.after_dir.join("manifest.json")
        };
        let dir = temp_home();
        let out_dir = dir.path().join("rerun");
        let out = gor(&f.home, &["run-manifest", manifest_file.to_str().unwrap(), "--out", out_dir.to_str().unwrap()]).ok();
        assert!(out.out.contains(&format!("event digest {digest}")), "{}", out.out);
        let rerun = read_run_dir(&out_dir).unwrap();
        assert_eq!(&rerun, via_run);
        // Byte for byte, all five files.
        assert_eq!(hash_tree(&out_dir), hash_tree(if variant == Stage3Variant::Baseline { &f.baseline_dir } else { &f.after_dir }));
    }
}

#[test]
fn run_manifest_refuses_a_manifest_for_another_pack_or_world() {
    let f = fixture();
    let dir = temp_home();
    let real = f.baseline_dir.join("manifest.json");

    // Another base hash: refused up front, naming the mismatch.
    let wrong_base = dir.path().join("wrong-base.manifest.json");
    let file = edit_json(&real, &wrong_base, |v| v["plan"]["exercise"]["base_hash"] = json!("cd".repeat(32)));
    let out = gor(&f.home, &["run-manifest", &file, "--no-store"]).code(1);
    assert!(out.err.contains("exercise.base_hash") && out.err.contains("cdcdcdcdcdcd"), "{}", out.err);
    assert!(out.err.contains(&file) && out.err.contains("Remedy"), "{}", out.err);

    // Another exercise.
    let other = dir.path().join("other.manifest.json");
    let file = edit_json(&real, &other, |v| v["plan"]["exercise"]["exercise_id"] = json!("elsewhere"));
    let out = gor(&f.home, &["run-manifest", &file, "--no-store"]).code(1);
    assert!(out.err.contains("'elsewhere'") && out.err.contains("not installed"), "{}", out.err);

    // The After storm manifest with no stored revision: names the revision and the remedy.
    let empty = temp_home();
    let out = gor(empty.path(), &["run-manifest", f.after_dir.join("manifest.json").to_str().unwrap(), "--no-store"]).code(1);
    assert!(out.err.contains("revision 'after-storm'") && out.err.contains("Remedy"), "{}", out.err);

    // A manifest whose recorded world hash is wrong.
    let wrong_world = dir.path().join("wrong-world.manifest.json");
    let file = edit_json(&real, &wrong_world, |v| v["world_hash"] = json!("ef".repeat(32)));
    let out = gor(&f.home, &["run-manifest", &file, "--no-store"]).code(1);
    assert!(out.err.contains("efefefefefef") && out.err.contains("state hash"), "{}", out.err);

    // Unreadable and unparsable files.
    let missing = dir.path().join("none.json").display().to_string();
    let out = gor(&f.home, &["run-manifest", &missing, "--no-store"]).code(1);
    assert!(out.err.contains(&missing), "{}", out.err);
    let junk = dir.path().join("junk.json");
    std::fs::write(&junk, "[1, 2").unwrap();
    let junk = junk.display().to_string();
    let out = gor(&f.home, &["run-manifest", &junk, "--no-store"]).code(1);
    assert!(out.err.contains(&junk) && out.err.contains("not a valid run manifest"), "{}", out.err);
    gor(&f.home, &["run-manifest", real.to_str().unwrap(), "--revision", "x"]).code(2);
}

#[test]
fn an_old_runs_profile_hash_still_resolves_after_new_versions_are_saved() {
    let f = fixture();
    let home = temp_home();
    gor(home.path(), &["profile", "install-builtin"]).ok();
    gor(home.path(), &["run", f.baseline_plan.to_str().unwrap(), "--run-id", "before"]).ok();
    let rover_hash = f.baseline.manifest.plan.vehicles[1].profile_hash.clone();

    // A new, faster rover version (same ID) and a duplicate under another ID.
    let faster = home.path().join("rover.json");
    let text = gor(home.path(), &["profile", "show", "valley-rover-v1", "--json"]).ok().out;
    std::fs::write(&faster, text.replace("\"cruise_m_per_s\": 6", "\"cruise_m_per_s\": 7")).unwrap();
    let saved = gor(home.path(), &["profile", "save", faster.to_str().unwrap()]).ok();
    assert!(saved.out.starts_with("v2 "), "{}", saved.out);
    gor(home.path(), &["profile", "duplicate", "valley-rover-v1", "valley-rover-copy"]).ok();

    // The old run's profile hash resolves, and the run replays and re-runs identically.
    let store = gor_store::Store::open(home.path()).unwrap();
    let old = store.load_profile_by_hash(&rover_hash).unwrap();
    assert_eq!(old.version_ref.version, 1);
    let replayed = gor(home.path(), &["replay", "before"]).ok();
    assert!(replayed.out.contains(&f.baseline.summary.event_digest), "{}", replayed.out);
    let rerun = gor(home.path(), &["run", f.baseline_plan.to_str().unwrap(), "--no-store"]).ok();
    assert!(rerun.out.contains(&f.baseline.summary.event_digest), "the plan still pins the original profile: {}", rerun.out);
    let manifest = home.path().join("runs").join("before").join("manifest.json");
    let again = gor(home.path(), &["run-manifest", manifest.to_str().unwrap(), "--no-store"]).ok();
    assert!(again.out.contains(&f.baseline.summary.event_digest), "{}", again.out);
}
