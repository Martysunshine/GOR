//! Record checks: acceptance rows at level `L1 (record)` whose evidence is a
//! document. Each test is named after its row and reads the document(s) the
//! row's requirement names, asserting the specific content the requirement
//! asks for. Nothing here measures anything; where a document quotes a value
//! that lives in code or in a pack manifest, the test compares the two.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// A repository file as text, with line endings normalised to `\n`.
fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display())).replace("\r\n", "\n")
}

/// All whitespace runs collapsed to one space, so a phrase wrapped over two
/// lines of a document still matches.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text from the line that starts with `heading` up to the next heading of
/// the same or a higher level. Panics when the heading is absent.
fn section<'a>(doc: &'a str, heading: &str) -> &'a str {
    let level = heading.chars().take_while(|c| *c == '#').count();
    let mut start = None;
    let mut offset = 0;
    let mut fenced = false;
    for line in doc.split_inclusive('\n') {
        if line.starts_with("```") {
            fenced = !fenced;
        }
        if fenced {
            offset += line.len();
            continue;
        }
        match start {
            None if line.starts_with(heading) => start = Some(offset + line.len()),
            Some(s) => {
                let hashes = line.chars().take_while(|c| *c == '#').count();
                if hashes > 0 && hashes <= level && line[hashes..].starts_with(' ') {
                    return &doc[s..offset];
                }
            }
            None => {}
        }
        offset += line.len();
    }
    match start {
        Some(s) => &doc[s..],
        None => panic!("heading {heading:?} not found"),
    }
}

fn assert_has(what: &str, text: &str, needles: &[&str]) {
    let hay = squash(text);
    for n in needles {
        assert!(hay.contains(&squash(n)), "{what}: missing {n:?}");
    }
}

/// `text` contains a number followed by ` s` (a duration in seconds).
fn mentions_seconds(text: &str) -> bool {
    let b: Vec<char> = text.chars().collect();
    (0..b.len().saturating_sub(2)).any(|i| b[i].is_ascii_digit() && b[i + 1] == ' ' && b[i + 2] == 's' && !b.get(i + 3).is_some_and(|c| c.is_alphanumeric()))
}

fn json(rel: &str) -> serde_json::Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel} is not JSON: {e}"))
}

/// Every real-terrain pack, found from its summary under `fixtures/real-terrain`
/// (a new pack with a summary is covered without editing this file).
fn real_terrain_packs() -> Vec<String> {
    let dir = root().join("fixtures").join("real-terrain");
    let mut ids: Vec<String> = std::fs::read_dir(&dir)
        .expect("fixtures/real-terrain")
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".summary.json")).map(str::to_owned))
        .collect();
    ids.sort();
    assert!(!ids.is_empty(), "no real-terrain summaries found");
    ids
}

// ---------------------------------------------------------------------------
// Brief 01
// ---------------------------------------------------------------------------

#[test]
fn a1_4c_native_3d_is_verified_only_where_it_ran_and_unverified_elsewhere() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Platforms actually verified");
    assert_has(
        "STATUS.md platforms",
        s,
        &[
            "Windows 11 Home build 26300",
            "i7-1260P",
            "Intel Iris Xe",
            "Native 3D on any other host is `unverified`",
            "the 2D views are the verified fallback",
        ],
    );
    // The same statement in the user-facing limits sheet.
    assert_has("KNOWN_LIMITS.md", &read("docs/KNOWN_LIMITS.md"), &["The package is verified only on one Windows 11 x64 laptop", "No other Windows version, GPU or OS has been tested"]);
}

#[test]
fn a1_6d_stage1_test_output_is_recorded_in_the_handoff_report() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Commands, exactly as run");
    assert_has("STATUS.md commands", s, &["pwsh scripts/test.ps1", "clippy -D warnings clean", "pack verify, smoke, golden check OK"]);
    // "<N> tests passed, 0 failed" with a real number N.
    let squashed = squash(s);
    let at = squashed.find(" tests passed, 0 failed").expect("a '<N> tests passed, 0 failed' line");
    let n: String = squashed[..at].chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    assert!(n.parse::<u32>().unwrap_or(0) > 0, "the recorded test count is not a positive number: {n:?}");
    assert_has("STATUS.md evidence", &status, &["out/full-test.log", "release/test-summary.json"]);
}

#[test]
fn a1_6e_measured_startup_and_viewer_status_are_recorded() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Evidence in hand");
    let perf = s.lines().find(|l| l.contains("Release performance")).expect("a 'Release performance' bullet");
    assert!(perf.contains("cached startup to first frame"), "{perf}");
    assert!(mentions_seconds(perf), "startup is recorded in seconds: {perf}");
    assert!(perf.contains("<= 30 s"), "the 30 s target is stated: {perf}");
    let viewer = squash(s);
    assert!(viewer.contains("3D status ready, matches_snapshot true, max_delta_mm 0"), "viewer status of the packaged build");
    assert!(viewer.contains("3D MuJoCo read-back"), "viewer read-back of the first milestone");
    assert_has("PERFORMANCE.md", &read("docs/PERFORMANCE.md"), &["Cached startup: process start to first frame"]);
}

#[test]
fn b1_d3e_native_viewer_proof_records_os_hardware_command_and_result() {
    let status = read("docs/STATUS.md");
    assert_has(
        "STATUS.md native viewer proof",
        &status,
        &[
            "Windows 11 Home build 26300",         // OS
            "i7-1260P, Intel Iris Xe",             // hardware
            "crates/gor-app/scripts/run_first_milestone.ps1", // launch command
            "gor.exe --probe-3d",
            "29647192 / 17976818 / 224000 mm (delta 0 mm)", // observed result
        ],
    );
    // The spike's own report, kept in the repository.
    let spike = json("spikes/g0-view3d/out/g0_report_smoke.json");
    assert!(spike["command_line"].as_array().is_some_and(|a| a.len() >= 2), "spike report records its launch command");
    let s = spike["drone_position_sent_vs_read_back"].clone();
    assert!(s["frames_compared"].as_u64().unwrap_or(0) > 0, "{s}");
    assert_eq!(s["frames_compared"], s["frames_bit_identical"], "read-back identical to what was sent");
}

#[test]
fn b1_2h_relief_redistribution_notices_are_in_attribution() {
    let attr = read("assets/atlas/ukraine-region/ATTRIBUTION.md");
    assert_has(
        "atlas ATTRIBUTION.md",
        &attr,
        &[
            "produced using Copernicus WorldDEM™-90 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved",
            "The organisations in charge of the Copernicus programme by law or by delegation do not incur any liability for any use of the Copernicus WorldDEM™-90",
            "Article 6(b)",
            "Article 6(c)",
            "Article 6(e)",
            "Licence for the use of the Copernicus WorldDEM™-90",
        ],
    );
    let third = read("THIRD_PARTY.md");
    assert_has("THIRD_PARTY.md", &third, &["Copernicus DEM GLO-90", "attribution and modified-data notice required"]);
    // The open owner question is recorded, not hidden.
    assert_has("STATUS.md", &read("docs/STATUS.md"), &["Copernicus GLO-30 via AWS Open Data", "is redistribution"]);
}

#[test]
fn b1_2i_overview_resolution_is_documented_and_matches_the_manifest() {
    let attr = read("assets/atlas/ukraine-region/ATTRIBUTION.md");
    assert_has("atlas ATTRIBUTION.md", &attr, &["60 arc-second overview", "1920 × 840 cells", "1.9 km north–south"]);
    let m = json("assets/atlas/ukraine-region/manifest.json");
    assert_eq!(m["relief"]["cols"], 1920);
    assert_eq!(m["relief"]["rows"], 840);
    assert_eq!(m["relief"]["cell_arcsec"], 60);
    // 60 arc-seconds of latitude is 1.85 km; the documents say so.
    assert_has("KNOWN_LIMITS.md", &read("docs/KNOWN_LIMITS.md"), &["60-arcsecond relief overview", "about 1.85 km in latitude"]);
}

#[test]
fn b1_6a_readme_gives_the_launch_and_headless_smoke_commands() {
    let readme = read("README.md");
    assert_has(
        "README.md",
        &readme,
        &[
            "dev                # build what changed and launch the desktop app",
            "dev -Smoke         # headless smoke test instead of the GUI",
            "Launch (from a build tree or the unzipped package): `gor.exe`, `gor.exe --no-3d`, `gor.exe --probe-3d`, `gor-headless.exe smoke`",
        ],
    );
    // The scripts the README names exist.
    for f in ["dev.cmd", "scripts/dev.ps1", "scripts/setup.ps1", "scripts/build.ps1", "scripts/test.ps1"] {
        assert!(root().join(f).is_file(), "README names {f}, which does not exist");
    }
}

#[test]
fn b1_6b_readme_records_pinned_model_fixture_and_asset_versions() {
    let readme = read("README.md");
    let pinned = section(&readme, "## Pinned versions");

    // Toolchain and MuJoCo, from their own pins.
    let toolchain = read("rust-toolchain.toml");
    let channel = toolchain.lines().find_map(|l| l.trim().strip_prefix("channel = ")).expect("channel").trim_matches('"').to_owned();
    assert_has("README pinned", pinned, &[&format!("Rust toolchain | {channel}")]);
    let setup = read("scripts/setup.ps1");
    assert!(setup.contains("$Version = '3.17.0'"), "setup.ps1 no longer pins MuJoCo 3.17.0");
    assert_has("README pinned", pinned, &["MuJoCo | 3.17.0"]);

    // The simulation model version, from the contract crate.
    assert_has("README pinned", pinned, &[&format!("`{}`", gor_core::MODEL_VERSION)]);

    // Fixtures.
    let counts = json("fixtures/golden/stage3/counts.json");
    assert_eq!(counts["model_version"], gor_core::MODEL_VERSION, "golden fixture was written by a different model version");
    let golden = counts["fixture"].as_str().expect("fixture name");
    assert_has("README pinned", pinned, &[&format!("`{golden}`")]);
    let orientation = json("fixtures/orientation/valley-yard.json");
    let fv = orientation["fixture_version"].as_u64().expect("fixture_version");
    assert_has("README pinned", pinned, &[&format!("`fixture_version` {fv}")]);

    // Assets: the atlas pack and the fictional exercise pack, plus Natural Earth.
    let atlas = json("assets/atlas/ukraine-region/manifest.json");
    let av = atlas["pack_version"].as_str().expect("atlas pack_version");
    assert_has("README pinned", pinned, &[&format!("`ukraine-region` {av}"), "Natural Earth 5.1.2"]);
    for id in ["ridge-road", "ukraine-fastiv-power"] {
        let m = json(&format!("assets/exercises/{id}/manifest.json"));
        let v = m["pack_version"].as_str().expect("pack_version");
        assert_has("README pinned", pinned, &[&format!("`{id}` {v}")]);
    }
}

// ---------------------------------------------------------------------------
// Brief 02
// ---------------------------------------------------------------------------

#[test]
fn b2_1e_coordinate_precision_and_route_length_tolerance_are_recorded() {
    let decisions = read("docs/DECISIONS.md");
    let row = decisions.lines().find(|l| l.starts_with("| D-06 |")).expect("decision D-06");
    assert_has("DECISIONS.md D-06", row, &["Route-length tolerance", "within **1 mm** of 80,000 m", "`route_length_tolerance_um = 1000`", "Coordinate precision 1 mm", "B2-1e"]);
    // The recorded tolerance is the one the code uses: 1000 micrometres = 1 mm.
    let loader = read("crates/gor-exercise/src/loader.rs");
    assert!(loader.contains("route_length_tolerance_um: 1_000"), "the exercise loader no longer uses the recorded 1 mm tolerance");
}

// ---------------------------------------------------------------------------
// Brief 04: install, walkthrough, limits, release notes
// ---------------------------------------------------------------------------

#[test]
fn a4_12c_install_docs_separate_initial_requirements_from_offline_use() {
    let install = read("docs/INSTALL.md");
    let initial = section(&install, "## 1. Initial install requirements");
    assert_has(
        "INSTALL.md initial requirements",
        initial,
        &["Windows 11, x64", "Visual C++ Redistributable 2015-2022 (x64), **14.40 or newer**", "Rust via `rustup`", "pwsh scripts/setup.ps1"],
    );
    let offline = section(&install, "## 5. Offline use");
    assert_has("INSTALL.md offline use", offline, &["Everything works with the network disconnected", "GOR_HOME", "no network client and no telemetry"]);
    // The two sections are distinct: the offline section does not repeat the install requirements.
    assert!(!offline.contains("Redistributable"), "offline section mixes in install requirements");
    assert!(install.find("## 1. Initial install requirements") < install.find("## 5. Offline use"));
}

#[test]
fn a4_12e_install_walkthrough_and_known_limits_are_published_with_the_build() {
    for (file, heading) in [("docs/INSTALL.md", "# Installing GOR"), ("docs/WALKTHROUGH.md", "# Three-minute walkthrough"), ("docs/KNOWN_LIMITS.md", "# Known limits")] {
        let text = read(file);
        assert!(text.starts_with(heading), "{file} should start with {heading:?}");
        assert!(text.len() > 2_000, "{file} is suspiciously short");
    }
    // The package script copies them into the package's docs/ folder.
    let package = read("scripts/package.ps1");
    for d in ["INSTALL.md", "WALKTHROUGH.md", "KNOWN_LIMITS.md", "RELEASE_NOTES.md"] {
        assert!(package.contains(d), "scripts/package.ps1 does not ship docs/{d}");
    }
    assert!(package.contains("selftest"), "package script no longer ships selftest/");
    let walk = read("docs/WALKTHROUGH.md");
    for beat in ["0:00-0:30", "0:30-1:15", "1:15-2:05", "2:05-3:00"] {
        assert!(walk.contains(beat), "walkthrough lacks the beat {beat}");
    }
}

fn release_notes() -> String {
    read("docs/RELEASE_NOTES.md")
}

#[test]
fn a4_19a_release_notes_record_the_actual_commands() {
    let notes = release_notes();
    let s = section(&notes, "## Commands (exactly as run");
    for cmd in ["scripts/setup.ps1", "scripts/build.ps1 -Release", "scripts/test.ps1", "scripts/package.ps1", "scripts/verify_package.ps1", "scripts/offline_check.ps1", "scripts/docker.ps1", "scripts/release_notes.ps1"] {
        assert!(s.contains(cmd), "release notes do not record `{cmd}`");
        let script = cmd.split_whitespace().next().unwrap();
        assert!(root().join(script).is_file(), "recorded command {script} does not exist");
    }
}

#[test]
fn a4_19b_release_notes_record_the_results() {
    let notes = release_notes();
    let suites = section(&notes, "## Automated suites");
    assert_has("release notes suites", suites, &["cargo test --workspace", "cargo clippy -D warnings", "gor-headless golden check", "failed suites:"]);
    assert!(suites.contains("| PASS |") || suites.contains("| FAIL |"), "no suite result recorded");
    let pkg = section(&notes, "## Package verification");
    assert_has("release notes package verification", pkg, &["SHA256SUMS", "gor-headless smoke", "failed checks:"]);
    assert!(pkg.contains("| PASS |") || pkg.contains("| FAIL |"), "no package check result recorded");
}

#[test]
fn a4_19c_release_notes_record_the_supported_hosts() {
    let notes = release_notes();
    let s = section(&notes, "## Host matrix");
    assert_has("release notes host matrix", s, &["Microsoft Windows 11 Home build 26300", "Intel(R) Core(TM) i7-1260P", "Iris(R) Xe", "Linux container", "Debian bookworm-slim", "Evidence level"]);
}

#[test]
fn a4_19d_release_notes_record_the_outstanding_failures() {
    let notes = release_notes();
    let s = section(&notes, "## Outstanding failures");
    let items: Vec<&str> = s.lines().filter(|l| l.starts_with("- ")).collect();
    assert!(!items.is_empty(), "the outstanding-failures section lists nothing (it must list the failures, or say none)");
    // The two failing rows named by the registry are listed.
    assert_has("outstanding failures", s, &["B4-5a / B4-5b", "A4-18"]);
}

#[test]
fn a4_19e_release_notes_record_the_package_hashes() {
    let notes = release_notes();
    let line = notes.lines().find(|l| l.starts_with("| Package SHA-256 |")).expect("a Package SHA-256 row");
    let hash = line.split('`').nth(1).expect("hash in backticks");
    assert_eq!(hash.len(), 64, "{hash}");
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{hash}");
    assert!(notes.lines().any(|l| l.starts_with("| Package size |") && l.contains("bytes")), "package size row");
    // STATUS.md quotes the same package hash.
    assert!(read("docs/STATUS.md").contains(hash), "STATUS.md and RELEASE_NOTES.md disagree on the package hash");
}

#[test]
fn a4_21_release_notes_separate_laptop_runs_from_ci_only_checks() {
    let notes = release_notes();
    let s = section(&notes, "## Host matrix");
    assert_has("release notes host matrix", s, &["**physical laptop**", "**automated / container**", "There is no CI service (D-17)"]);
    assert_has("DECISIONS.md D-17", &read("docs/DECISIONS.md"), &["There is no CI service", "*physical laptop* evidence", "*automated / container* evidence"]);
    assert_has("STATUS.md", &read("docs/STATUS.md"), &["L3 = real-window scripted run", "L4 = container run"]);
}

#[test]
fn a4_22_a_2d_fallback_is_stated_beside_every_unverified_3d_platform() {
    assert_has("KNOWN_LIMITS.md", &read("docs/KNOWN_LIMITS.md"), &["Where 3D is unverified, 2D is the verified fallback (A4-22)", "the app shows \"3D unavailable\" and the **2D views keep working**"]);
    assert_has("STATUS.md", &read("docs/STATUS.md"), &["Native 3D on any other host is `unverified`; the 2D views are the verified fallback"]);
    assert_has("RELEASE_NOTES.md", &release_notes(), &["Where 3D is unverified on a platform, the 2D view is the available fallback (A4-22)"]);
    assert_has("INSTALL.md", &read("docs/INSTALL.md"), &["Without it the 2D views work and the app says \"3D unavailable\""]);
}

// ---------------------------------------------------------------------------
// Owner requirements: reporting
// ---------------------------------------------------------------------------

#[test]
fn u_6a_stage_report_gives_the_exact_launch_commands() {
    let status = read("docs/STATUS.md");
    assert_has(
        "STATUS.md launch commands",
        &status,
        &["Launch: `gor.exe`, `gor.exe --no-3d`, `gor.exe --probe-3d`, `gor-headless.exe smoke`", "gor.exe --ui-script crates\\gor-app\\scripts\\first_milestone.script --capture-dir out\\fm", "pwsh scripts/docker.ps1 -StartDaemon"],
    );
}

#[test]
fn u_6b_stage_report_gives_the_exact_test_commands() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Commands, exactly as run");
    assert_has(
        "STATUS.md test commands",
        s,
        &["pwsh scripts/test.ps1", "pwsh scripts/verify_package.ps1", "crates/gor-app/scripts/run_first_milestone.ps1", "crates/gor-app/scripts/run_full_story.ps1", "cargo test -p gor-physics --offline", "cargo test -p gor-cli --offline --test preview_any_exercise"],
    );
}

#[test]
fn u_6c_stage_report_states_what_passed() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Evidence in hand");
    assert_has("STATUS.md what passed", s, &["**Full suite**", "PASSED", "all 8 checks PASS", "PASS"]);
    assert_has("STATUS.md summary", section(&status, "## Acceptance summary"), &["| pass |", "256"]);
}

#[test]
fn u_6d_stage_report_states_what_failed() {
    let status = read("docs/STATUS.md");
    assert_has("STATUS.md failures", section(&status, "## Acceptance summary"), &["**Two rows are `fail`:** `B4-5a` and `B4-5b`"]);
    let defects = section(&status, "## Open defects from the independent validator");
    assert_has("STATUS.md open defects", defects, &["D1-D8", "recorded as **open**", "Startup regression", "UI-authored After storm differs from the reference"]);
}

#[test]
fn u_6e_stage_report_states_which_platforms_were_actually_verified() {
    let status = read("docs/STATUS.md");
    let s = section(&status, "## Platforms actually verified");
    assert_has("STATUS.md platforms", s, &["Windows 11 Home build 26300", "everything marked L3 above", "No other Windows version, GPU or clean machine", "Linux: only the headless container"]);
}

#[test]
fn u_6f_a_native_3d_viewer_that_could_not_be_tested_is_reported_unverified() {
    let status = read("docs/STATUS.md");
    assert_has("STATUS.md platforms", section(&status, "## Platforms actually verified"), &["Native 3D on any other host is `unverified`"]);
    let unverified = section(&status, "## What is unverified, and why");
    assert_has("STATUS.md unverified", unverified, &["a host without OpenGL (M, C2)", "any non-Windows native run (M, C4)", "a clean-OS install (M, C3)"]);
    assert_has("STATUS.md checklist", section(&status, "## Manual checklist for the owner"), &["record it as `unverified` for 3D"]);
}

// ---------------------------------------------------------------------------
// Realism track
// ---------------------------------------------------------------------------

#[test]
fn r_2b_area_prep_tool_downloads_copernicus_and_osm_and_writes_a_real_terrain_pack() {
    let tool = read("tools/area-prep/prepare_area.py");
    assert_has("prepare_area.py", &tool, &["copernicus-dem-30m.s3.amazonaws.com", "https://overpass-api.de/api/interpreter", "Copernicus DEM GLO-30", "OpenStreetMap"]);
    let readme = read("tools/area-prep/README.md");
    assert!(!readme.trim().is_empty());
    // Each real-terrain pack has a summary, an openable manifest and the data it was written with.
    for id in real_terrain_packs() {
        let summary = json(&format!("fixtures/real-terrain/{id}.summary.json"));
        assert!(summary.is_object(), "{id} summary");
        let manifest = json(&format!("assets/exercises/{id}/manifest.json"));
        assert_eq!(manifest["exercise_id"], id.as_str(), "manifest exercise_id");
        assert_eq!(manifest["pack_type"], "exercise");
        assert!(root().join(format!("assets/exercises/{id}/world.json")).is_file(), "{id} world.json");
        assert!(root().join(format!("assets/exercises/{id}/terrain")).is_dir(), "{id} terrain");
    }
}

#[test]
fn r_2j_real_terrain_attribution_carries_osm_credit_and_the_odbl_share_alike_note() {
    for id in real_terrain_packs() {
        let attr = read(&format!("assets/exercises/{id}/ATTRIBUTION.md"));
        let sq = squash(&attr);
        assert!(sq.contains("© OpenStreetMap contributors"), "{id}: missing '© OpenStreetMap contributors'");
        assert!(sq.contains("Open Database Licence (ODbL) 1.0"), "{id}: missing the ODbL licence name");
        assert!(sq.contains("https://opendatacommons.org/licenses/odbl/1-0/"), "{id}: missing the ODbL URL");
        assert!(sq.contains("The ODbL share-alike and attribution terms apply"), "{id}: missing the ODbL share-alike note");
    }
}

// ---------------------------------------------------------------------------
// Cross-cutting repository rules
// ---------------------------------------------------------------------------

#[test]
fn x_30_repository_contains_no_github_files() {
    assert!(!root().join(".github").exists(), ".github/ exists: no workflows or other GitHub configuration may be added without the owner's approval");
}

/// The git history, or `None` when this is not a git checkout (an unpacked source archive).
fn git_messages() -> Option<Vec<String>> {
    if !root().join(".git").exists() {
        return None;
    }
    let out = Command::new("git").arg("-C").arg(root()).args(["log", "--format=%B%x00"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Some(text.split('\0').map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()).collect())
}

#[test]
fn x_31_every_commit_message_ends_with_the_owner_trailer_and_has_no_claude_attribution() {
    let Some(messages) = git_messages() else {
        println!("SKIPPED: no git history available");
        return;
    };
    assert!(!messages.is_empty());
    for m in &messages {
        let subject = m.lines().next().unwrap_or("");
        assert_eq!(m.lines().last(), Some("Created by martin.matysek"), "commit {subject:?} does not end with the required trailer");
        let lower = m.to_lowercase();
        for banned in ["co-authored-by", "claude", "anthropic", "generated with"] {
            assert!(!lower.contains(banned), "commit {subject:?} carries attribution text {banned:?}");
        }
    }
}
