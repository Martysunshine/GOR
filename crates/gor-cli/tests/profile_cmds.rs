//! `profile list | show | validate | duplicate | save | install-builtin`.

mod common;

use common::*;
use gor_profiles::{BRIEF_SAMPLE_JSON, OutageBehaviour, builtin_profiles};
use gor_store::Store;

fn write(dir: &std::path::Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

fn hash12(line: &str) -> String {
    line.split_whitespace().nth(1).unwrap().to_string()
}

#[test]
fn install_builtin_then_list_and_show() {
    let home = temp_home();
    let installed = gor(home.path(), &["profile", "install-builtin"]).ok();
    assert_eq!(installed.out.lines().count(), 2, "{}", installed.out);
    assert!(installed.out.contains("ridge-camera-v1  v1  "), "{}", installed.out);
    assert!(installed.out.contains("valley-rover-v1  v1  "), "{}", installed.out);

    // Idempotent: installing again changes nothing and prints the same lines.
    let again = gor(home.path(), &["profile", "install-builtin"]).ok();
    assert_eq!(again.out, installed.out);

    let list = gor(home.path(), &["profile", "list"]).ok();
    let lines: Vec<&str> = list.out.lines().collect();
    assert_eq!(lines.len(), 2, "{}", list.out);
    // Sorted by profile id: ridge-camera-v1 before valley-rover-v1.
    assert!(lines[0].starts_with("ridge-camera-v1  v1  "), "{}", list.out);
    assert!(lines[1].starts_with("valley-rover-v1  v1  "), "{}", list.out);
    assert!(lines[0].contains("aerial_waypoints") && lines[1].contains("ground_road"), "{}", list.out);

    // `show` prints a header with the full content hash and the profile file.
    let show = gor(home.path(), &["profile", "show", "ridge-camera-v1"]).ok();
    let first = show.out.lines().next().unwrap();
    let expected_hash = builtin_profiles()[0].content_hash();
    assert_eq!(first, format!("profile ridge-camera-v1  v1  hash {expected_hash}"));
    // `--json` is exactly the brief's sample file, byte for byte.
    let json = gor(home.path(), &["profile", "show", "ridge-camera-v1", "--json"]).ok();
    assert_eq!(json.out, BRIEF_SAMPLE_JSON);
    // An older version can be asked for by number.
    gor(home.path(), &["profile", "show", "ridge-camera-v1", "--version", "1"]).ok();
}

#[test]
fn an_empty_profile_directory_says_how_to_fill_it() {
    let home = temp_home();
    let list = gor(home.path(), &["profile", "list"]).ok();
    assert!(list.out.contains("no profiles stored") && list.out.contains("install-builtin"), "{}", list.out);
}

#[test]
fn validate_accepts_the_brief_sample() {
    let dir = temp_home();
    let file = write(dir.path(), "camera.json", BRIEF_SAMPLE_JSON);
    let out = gor(dir.path(), &["profile", "validate", &file]).ok();
    assert!(out.out.starts_with("OK  ridge-camera-v1"), "{}", out.out);
}

#[test]
fn validate_reports_a_blank_battery_as_a_field_error_and_exits_1() {
    let dir = temp_home();
    let text = BRIEF_SAMPLE_JSON.replace("\"battery_wh\": 120", "\"battery_wh\": null");
    let file = write(dir.path(), "blank-battery.json", &text);
    let out = gor(dir.path(), &["profile", "validate", &file]).code(1);
    assert!(out.err.contains("battery_wh: "), "{}", out.err);
    assert!(out.err.contains("unknown"), "a blank number is labelled unknown: {}", out.err);
    assert!(out.err.contains(&file), "the error names the file: {}", out.err);
    assert!(out.err.contains("Remedy"), "{}", out.err);
    assert!(out.out.is_empty(), "{}", out.out);
}

#[test]
fn validate_prints_every_error_at_once_and_names_unsupported_properties() {
    let dir = temp_home();
    let text = BRIEF_SAMPLE_JSON
        .replace("\"cruise_m_per_s\": 8", "\"cruise_m_per_s\": -3")
        .replace("\"buffer_limit\": 20", "\"buffer_limit\": 20000")
        .replace("\"provenance\"", "\"turbo_mode\": true,\n  \"provenance\"");
    let file = write(dir.path(), "several.json", &text);
    let out = gor(dir.path(), &["profile", "validate", &file]).code(1);
    for field in ["cruise_m_per_s: ", "buffer_limit: ", "turbo_mode: "] {
        assert!(out.err.contains(field), "missing {field} in:\n{}", out.err);
    }
    assert!(out.err.contains("not a supported profile property"), "{}", out.err);
    assert!(out.err.contains("3 problems"), "{}", out.err);
}

#[test]
fn validate_names_the_file_for_missing_and_unreadable_input() {
    let dir = temp_home();
    let missing = dir.path().join("nope.json").display().to_string();
    let out = gor(dir.path(), &["profile", "validate", &missing]).code(1);
    assert!(out.err.contains(&missing) && out.err.contains("Remedy"), "{}", out.err);

    let bad = write(dir.path(), "bad.json", "{ not json");
    let out = gor(dir.path(), &["profile", "validate", &bad]).code(1);
    assert!(out.err.contains(&bad) && out.err.contains("not readable JSON"), "{}", out.err);
}

#[test]
fn save_stores_immutable_versions_and_prints_version_and_hash12() {
    let dir = temp_home();
    let home = dir.path().join("profile");
    let first = write(dir.path(), "camera.json", BRIEF_SAMPLE_JSON);
    let saved = gor(&home, &["profile", "save", &first]).ok();
    let line = saved.out.trim();
    assert!(line.starts_with("v1 "), "{line}");
    let digits = hash12(line);
    assert_eq!(digits.len(), 12);
    assert!(digits.bytes().all(|b| b.is_ascii_hexdigit()), "{line}");
    assert_eq!(digits, builtin_profiles()[0].content_hash()[..12]);

    // The same content again is the same version, not a new one.
    assert_eq!(gor(&home, &["profile", "save", &first]).ok().out.trim(), line);

    // Changed content is the next version; the first is still there.
    let faster = write(dir.path(), "faster.json", &BRIEF_SAMPLE_JSON.replace("\"cruise_m_per_s\": 8", "\"cruise_m_per_s\": 9.5"));
    let second = gor(&home, &["profile", "save", &faster]).ok();
    assert!(second.out.trim().starts_with("v2 "), "{}", second.out);
    let list = gor(&home, &["profile", "list"]).ok();
    assert_eq!(list.out.lines().count(), 2, "{}", list.out);

    // An invalid file saves nothing.
    let bad = write(dir.path(), "bad.json", &BRIEF_SAMPLE_JSON.replace("\"battery_wh\": 120", "\"battery_wh\": 0"));
    let out = gor(&home, &["profile", "save", &bad]).code(1);
    assert!(out.err.contains("battery_wh") && out.err.contains("nothing was saved"), "{}", out.err);
    assert_eq!(gor(&home, &["profile", "list"]).ok().out.lines().count(), 2);
}

#[test]
fn duplicate_creates_a_new_version_in_the_store_and_the_original_still_resolves() {
    let home = temp_home();
    gor(home.path(), &["profile", "install-builtin"]).ok();
    let original = builtin_profiles().remove(0);

    let dup = gor(
        home.path(),
        &[
            "profile",
            "duplicate",
            "ridge-camera-v1",
            "ridge-camera-pause",
            "--name",
            "Ridge camera inspector (pause on outage)",
            "--outage",
            "pause_until_restored",
        ],
    )
    .ok();
    assert!(dup.out.trim().starts_with("v1 "), "{}", dup.out);

    // The new version is in the store, with the chosen behaviour and name.
    let store = Store::open(home.path()).unwrap();
    let copy = store.load_profile("ridge-camera-pause", 1).unwrap();
    assert_eq!(copy.profile.on_service_outage, OutageBehaviour::PauseUntilRestored);
    assert_eq!(copy.profile.display_name, "Ridge camera inspector (pause on outage)");
    assert_eq!(copy.profile.cruise_mm_per_s, original.cruise_mm_per_s, "everything else is copied");
    assert_eq!(hash12(dup.out.trim()), copy.version_ref.hash[..12]);

    // The original version is untouched and its hash still resolves.
    let resolved = store.load_profile_by_hash(&original.content_hash()).unwrap();
    assert_eq!(resolved.profile, original);
    let list = gor(home.path(), &["profile", "list"]).ok();
    assert_eq!(list.out.lines().count(), 3, "{}", list.out);
}

#[test]
fn duplicate_without_options_copies_a_builtin_that_is_not_stored_yet() {
    let home = temp_home();
    let dup = gor(home.path(), &["profile", "duplicate", "valley-rover-v1", "valley-rover-slow"]).ok();
    assert!(dup.out.trim().starts_with("v1 "), "{}", dup.out);
    let store = Store::open(home.path()).unwrap();
    let copy = store.load_profile("valley-rover-slow", 1).unwrap();
    assert_eq!(copy.profile.display_name, "Valley maintenance rover (copy)");
}

#[test]
fn duplicate_errors_name_the_field_and_a_remedy() {
    let home = temp_home();
    let unknown = gor(home.path(), &["profile", "duplicate", "no-such-profile", "copy-1"]).code(1);
    assert!(unknown.err.contains("no-such-profile") && unknown.err.contains("ridge-camera-v1"), "{}", unknown.err);
    assert!(unknown.err.contains("Remedy"), "{}", unknown.err);

    let same = gor(home.path(), &["profile", "duplicate", "ridge-camera-v1", "ridge-camera-v1"]).code(1);
    assert!(same.err.contains("same as the source") && same.err.contains("Remedy"), "{}", same.err);

    let bad_id = gor(home.path(), &["profile", "duplicate", "ridge-camera-v1", "Not A Valid Id"]).code(1);
    assert!(bad_id.err.contains("'Not A Valid Id'") && bad_id.err.contains("Remedy"), "{}", bad_id.err);

    let bad_outage =
        gor(home.path(), &["profile", "duplicate", "ridge-camera-v1", "copy-2", "--outage", "hover"]).code(1);
    assert!(bad_outage.err.contains("--outage 'hover'") && bad_outage.err.contains("pause_until_restored"), "{}", bad_outage.err);
    // Nothing was stored by any of the refusals.
    assert!(gor(home.path(), &["profile", "list"]).ok().out.contains("no profiles stored"));
}

#[test]
fn show_of_an_unknown_profile_or_version_is_an_actionable_error() {
    let home = temp_home();
    let none = gor(home.path(), &["profile", "show", "ridge-camera-v1"]).code(1);
    assert!(none.err.contains("ridge-camera-v1") && none.err.contains("install-builtin"), "{}", none.err);
    gor(home.path(), &["profile", "install-builtin"]).ok();
    let v9 = gor(home.path(), &["profile", "show", "ridge-camera-v1", "--version", "9"]).code(1);
    assert!(v9.err.contains("version 9") && v9.err.contains("Remedy"), "{}", v9.err);
}

#[test]
fn a_profile_file_changed_after_it_was_saved_is_reported_and_left_alone() {
    let home = temp_home();
    gor(home.path(), &["profile", "install-builtin"]).ok();
    let dir = home.path().join("profiles").join("ridge-camera-v1");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    let original = std::fs::read_to_string(&file).unwrap();
    let edited = original.replace("\"cruise_m_per_s\": 8", "\"cruise_m_per_s\": 80");
    assert_ne!(edited, original);
    std::fs::write(&file, &edited).unwrap();
    let out = gor(home.path(), &["profile", "list"]).code(1);
    assert!(out.err.contains(&file.file_name().unwrap().to_string_lossy().into_owned()), "{}", out.err);
    assert!(out.err.contains("changed after it was saved") && out.err.contains("Remedy"), "{}", out.err);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited, "the file was not touched");
}

#[test]
fn missing_arguments_are_usage_errors_with_exit_code_2() {
    let home = temp_home();
    gor(home.path(), &["profile", "show"]).code(2);
    gor(home.path(), &["profile", "duplicate", "only-one"]).code(2);
    gor(home.path(), &["profile", "frobnicate"]).code(2);
    let out = gor(home.path(), &["profile", "show"]);
    assert!(out.err.contains("Usage"), "{}", out.err);
}
