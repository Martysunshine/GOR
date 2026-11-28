//! The commands that existed before (`smoke`, `pack verify`, `state`), usage
//! errors, and the real `gor-headless` binary end to end.

mod common;

use common::*;
use std::process::Command;

#[test]
fn pack_verify_and_state_still_work() {
    let home = temp_home();
    let verify = gor(home.path(), &["pack", "verify"]).ok();
    assert!(verify.out.contains("pack verify: OK"), "{}", verify.out);
    assert!(verify.out.contains("exercise  ridge-road"), "{}", verify.out);

    let state = gor(home.path(), &["state", "--tick", "100"]).ok();
    assert!(state.out.contains("exercise ridge-road  tick 100"), "{}", state.out);
    assert!(state.out.contains("vehicle drone-1"), "{}", state.out);
    let json = gor(home.path(), &["state", "--tick", "100", "--format", "json"]).ok();
    assert!(json.out.trim_start().starts_with('{'), "{}", json.out);
    let past = gor(home.path(), &["state", "--tick", "100000"]).code(1);
    assert!(past.err.contains("beyond the planned duration"), "{}", past.err);
}

#[test]
fn smoke_creates_after_storm_runs_the_pair_and_checks_parity() {
    let home = temp_home();
    let out = gor(home.path(), &["smoke"]).ok();
    let text = &out.out;
    assert!(text.contains("pack verify: OK"), "{text}");
    assert!(text.contains("run       ridge-road 100 ticks"), "{text}");
    let baseline = text.lines().find(|l| l.starts_with("stage3    baseline")).expect("baseline line");
    let after = text.lines().find(|l| l.starts_with("stage3    after-storm")).expect("after storm line");
    assert!(baseline.contains("1509 events") && baseline.contains("rover not blocked"), "{baseline}");
    assert!(after.contains("1503 events") && after.contains("rover blocked at tick 838 on seg-041"), "{after}");
    assert!(baseline.contains("parity OK") && after.contains("parity OK"), "{text}");
    assert!(text.contains("stage3    compare: 2 missed inspection(s), each traced to a recorded event"), "{text}");
    assert!(text.trim_end().ends_with("SMOKE OK"), "{text}");
    // The temporary profile was not the one the command was given.
    assert!(!home.path().join("revisions").exists(), "smoke must not write into the user's profile");
}

#[test]
fn usage_errors_exit_with_code_2_and_help_with_0() {
    let home = temp_home();
    gor(home.path(), &["frobnicate"]).code(2);
    gor(home.path(), &["run"]).code(2);
    gor(home.path(), &["replay"]).code(2);
    gor(home.path(), &["compare", "only-one"]).code(2);
    gor(home.path(), &["state"]).code(2);
    gor(home.path(), &["plan", "demo", "--variant", "sideways"]).code(2);
    gor(home.path(), &["compare", "a", "b", "--format", "xml"]).code(2);
    let bad = gor(home.path(), &["run"]);
    assert!(bad.err.contains("Usage") && bad.out.is_empty(), "{}", bad.err);

    let help = gor(home.path(), &["--help"]).ok();
    for command in ["profile", "revision", "plan", "run-manifest", "replay", "compare", "golden", "bundle"] {
        assert!(help.out.contains(command), "--help lists {command}: {}", help.out);
    }
    gor(home.path(), &["golden", "--help"]).ok();
    gor(home.path(), &["--version"]).ok();
}

#[test]
fn a_missing_asset_folder_is_one_actionable_error() {
    let home = temp_home();
    let nowhere = home.path().join("no-assets");
    let out = gor_assets(&nowhere, home.path(), &["pack", "verify"]).code(1);
    assert!(out.err.starts_with("error: bundled assets not found"), "{}", out.err);
    assert!(out.err.contains("Remedy") && out.err.contains("--assets"), "{}", out.err);
    // Commands that need no assets do not look for them.
    gor_assets(&nowhere, home.path(), &["profile", "list"]).ok();
}

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_gor-headless"))
}

#[test]
fn the_real_binary_uses_gor_home_and_the_exit_codes() {
    let home = temp_home();
    let run = |args: &[&str]| {
        let out = binary()
            .env("GOR_HOME", home.path())
            .env_remove("GOR_FAULT")
            .arg("--assets")
            .arg(assets_dir())
            .args(args)
            .output()
            .expect("spawn gor-headless");
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    // No --profile-dir: GOR_HOME decides.
    let (code, out, err) = run(&["profile", "install-builtin"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("ridge-camera-v1  v1"), "{out}");
    assert!(home.path().join("profiles").join("valley-rover-v1").is_dir(), "files went to GOR_HOME");
    assert!(home.path().join("store.json").is_file());

    let (code, out, _) = run(&["profile", "list"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 2);

    let (code, _, err) = run(&["profile", "show", "no-such-profile"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("error: "), "{err}");

    let (code, _, err) = run(&["profile", "show"]);
    assert_eq!(code, 2, "{err}");

    let (code, out, _) = run(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("gor-headless"), "{out}");

    // A golden check through the process boundary.
    let (code, out, err) = run(&["golden", "check"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("golden check: OK"), "{out}");
}
