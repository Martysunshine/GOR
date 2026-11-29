//! Scope scan (X-25, U-5c): the product must carry no control, field, profile
//! or command for jammer placement, RF emission or propagation, military
//! threat modelling or barrier-breach simulation.
//!
//! Scanned: every string literal in the UI, application, headless-CLI,
//! analysis, bundle, scenario and profile sources; the `gor-headless --help`
//! text of every command; the keys of the schemas (every pack manifest and
//! world file, the built-in vehicle profiles) and the built-in profiles'
//! values; and the user-facing documents.
//!
//! Matching is on whole words, case-insensitive, after splitting on anything
//! that is not a letter or digit (so `rf_power`, "RF" and "RF-propagation" hit,
//! while `perf`, `target_id` and "inspection target" do not). The only text
//! allowed to contain a term is an explicit "outside the scope" sentence,
//! allow-listed below by its exact wording, not by file.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Word sequences that must not occur. Each entry is a list of alternatives per
/// position. `target` alone is legitimate (`target_id`, "inspection target");
/// only "target acquisition" is a scope term.
const TERMS: &[&[&[&str]]] = &[
    &[&["jammer", "jammers", "jamming", "jammed"]],
    &[&["rf"]],
    &[&["emitter", "emitters", "emission", "emissions"]],
    &[&["propagation"]],
    &[&["threat", "threats"]],
    &[&["breach", "breaches", "breached", "breaching"]],
    &[&["weapon", "weapons", "weaponry"]],
    &[&["countermeasure", "countermeasures"]],
    &[&["counter"], &["measure", "measures"]],
    &[&["target", "targets"], &["acquisition"]],
    &[&["military"], &["platform", "platforms", "vehicle", "vehicles", "unit", "units", "asset", "assets", "target", "targets", "threat"]],
];

/// The exact sentences in which the product names what it excludes. A text is
/// scanned after these sentences are removed from it.
const ALLOWED_SENTENCES: &[&str] = &[
    // README.md scope statement.
    "Radio propagation, jammer placement, military threat modelling and barrier-breach simulation are outside the scope of this software.",
    // docs/KNOWN_LIMITS.md "Out of scope by design" bullet.
    "**Out of scope by design:** radio propagation, jammer placement, countermeasures, military platforms or threat modelling, and barrier-breach simulation. No such concept is in the product text (X-25).",
    // The map panel's data-selection notices: what the OSM extraction leaves out.
    "Features tagged military (and a 150 m buffer) are left out. This is a civilian infrastructure-inspection sandbox.",
    "Anything tagged military, and a 150 m buffer around it, is excluded. Civilian infrastructure inspection only.",
    // The bundle report's "What is not modelled" bullets (crates/gor-bundle/src/docs.rs).
    "* **No radio propagation.** The telemetry service is simply available or unavailable at each tick, as authored. There is no signal strength, range, terrain shadowing or interference.",
    "* **No countermeasures, adversaries or hostile action** of any kind. Outages are scheduled inputs.",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The first scope term found in `text` (after removing the allowed sentences).
fn hits(text: &str) -> Vec<String> {
    // Markdown block-quote markers are not part of a sentence.
    let unquoted: Vec<&str> = text.lines().map(|l| l.trim_start().trim_start_matches('>')).collect();
    let mut t = squash(&unquoted.join("
"));
    for a in ALLOWED_SENTENCES {
        t = t.replace(&squash(a), " ");
    }
    let w = words(&t);
    let mut found = Vec::new();
    for i in 0..w.len() {
        for term in TERMS {
            if i + term.len() <= w.len() && term.iter().enumerate().all(|(k, alts)| alts.contains(&w[i + k].as_str())) {
                found.push(w[i..i + term.len()].join(" "));
            }
        }
    }
    found
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The contents of every string literal in a Rust source (normal, raw and with
/// `\` line continuations), skipping comments and char literals. Not a full
/// lexer; it is exact for the literal forms used in this repository.
fn string_literals(src: &str) -> Vec<String> {
    let c: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '/' if c.get(i + 1) == Some(&'/') => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if c.get(i + 1) == Some(&'*') => {
                let mut depth = 1;
                i += 2;
                while i < c.len() && depth > 0 {
                    if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                    } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            'r' if matches!(c.get(i + 1), Some('"') | Some('#')) && (i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_')) => {
                let mut j = i + 1;
                let mut hashes = 0;
                while c.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if c.get(j) != Some(&'"') {
                    i += 1;
                    continue;
                }
                j += 1;
                let start = j;
                while j < c.len() {
                    if c[j] == '"' && (0..hashes).all(|k| c.get(j + 1 + k) == Some(&'#')) {
                        break;
                    }
                    j += 1;
                }
                out.push(c[start..j.min(c.len())].iter().collect());
                i = j + 1 + hashes;
            }
            '"' => {
                let mut s = String::new();
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        match c.get(i + 1) {
                            Some('\n') => {
                                i += 2;
                                while c.get(i).is_some_and(|x| x.is_whitespace()) {
                                    i += 1;
                                }
                                continue;
                            }
                            Some('n') | Some('t') => s.push(' '),
                            Some(other) => s.push(*other),
                            None => {}
                        }
                        i += 2;
                    } else {
                        s.push(c[i]);
                        i += 1;
                    }
                }
                out.push(s);
                i += 1;
            }
            '\'' => {
                // A char literal ('"', '\'') must not open a string; a lifetime has no closing quote.
                if c.get(i + 1) == Some(&'\\') && c.get(i + 3) == Some(&'\'') {
                    i += 4;
                } else if c.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn scan_sources(crates: &[&str]) {
    let mut bad = Vec::new();
    let mut literals = 0;
    for krate in crates {
        let mut files = Vec::new();
        rust_files(&root().join("crates").join(krate).join("src"), &mut files);
        assert!(!files.is_empty(), "no sources under crates/{krate}/src");
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
            for lit in string_literals(&src) {
                literals += 1;
                let h = hits(&lit);
                if !h.is_empty() {
                    bad.push(format!("{}: {h:?} in {:?}", f.strip_prefix(root()).unwrap().display(), lit.chars().take(120).collect::<String>()));
                }
            }
        }
    }
    assert!(literals > 500, "the literal extractor found only {literals} literals; it is broken");
    assert!(bad.is_empty(), "scope terms in string literals:\n{}", bad.join("\n"));
}

#[test]
fn x_25_ui_and_application_strings_contain_no_scope_terms() {
    scan_sources(&["gor-ui", "gor-app"]);
}

#[test]
fn x_25_other_product_strings_contain_no_scope_terms() {
    // Everything else that writes text a user sees: the CLI, reports, comparisons, scenario and profile code.
    scan_sources(&["gor-cli", "gor-analysis", "gor-bundle", "gor-scenario", "gor-profiles", "gor-area", "gor-sim"]);
}

#[test]
fn x_25_the_extractor_and_matcher_catch_what_they_should() {
    // The scan is only worth anything if it can fail.
    let lits = string_literals("let a = \"Place a jammer here\"; // \"a comment threat\"\nlet b = r#\"RF \"propagation\" map\"#; let c = '\"'; let d = \"x \\\n      breach\";");
    assert_eq!(lits.len(), 3, "{lits:?}");
    assert!(!hits(&lits[0]).is_empty());
    assert!(!hits(&lits[1]).is_empty());
    assert_eq!(hits(&lits[2]), vec!["breach"]);
    for s in ["jamming", "RF emission", "rf_power_dbm", "threat model", "Barrier breach", "military platform", "target acquisition", "counter-measure", "weapon"] {
        assert!(!hits(s).is_empty(), "{s:?} must be caught");
    }
    // Legitimate vocabulary does not hit.
    for s in ["target_id", "inspection target", "perf.json", "Select the inspection target", "barrier", "performance", "Tagged military features are left out"] {
        assert!(hits(s).is_empty(), "{s:?} must not be flagged: {:?}", hits(s));
    }
    // Only the exact allowed sentence is exempt, not the words around it.
    let allowed = ALLOWED_SENTENCES[0];
    assert!(hits(allowed).is_empty());
    assert!(!hits(&format!("{allowed} Add a jammer.")).is_empty());
    assert!(!hits("Radio propagation is outside the scope of this software.").is_empty());
}

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

fn help_of(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_gor-headless")).args(args).arg("--help").output().expect("run gor-headless");
    assert!(out.status.success(), "{args:?} --help failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Command names listed under a "Commands:" heading of a clap help text.
fn subcommands(help: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut inside = false;
    for line in help.lines() {
        if line.starts_with("Commands:") {
            inside = true;
        } else if inside {
            if !line.starts_with("  ") {
                break;
            }
            if let Some(n) = line.split_whitespace().next().filter(|n| *n != "help") {
                names.push(n.to_owned());
            }
        }
    }
    names
}

fn collect_help(path: &mut Vec<String>, out: &mut Vec<(String, String)>) {
    let args: Vec<&str> = path.iter().map(String::as_str).collect();
    let help = help_of(&args);
    for sub in subcommands(&help) {
        path.push(sub);
        collect_help(path, out);
        path.pop();
    }
    out.push((format!("gor-headless {} --help", path.join(" ")), help));
}

#[test]
fn x_25_gor_headless_help_of_every_command_contains_no_scope_terms() {
    let mut all = Vec::new();
    collect_help(&mut Vec::new(), &mut all);
    assert!(all.len() >= 15, "only {} help texts were collected", all.len());
    let top = &all.last().unwrap().1;
    assert!(top.contains("smoke") && top.contains("compare"), "top-level help is not what was expected:\n{top}");
    let mut bad = Vec::new();
    for (what, text) in &all {
        let h = hits(text);
        if !h.is_empty() {
            bad.push(format!("{what}: {h:?}"));
        }
    }
    assert!(bad.is_empty(), "scope terms in CLI help:\n{}", bad.join("\n"));
}

// ---------------------------------------------------------------------------
// Schema keys and profiles
// ---------------------------------------------------------------------------

fn keys(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                out.insert(k.clone());
                keys(x, out);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| keys(x, out)),
        _ => {}
    }
}

fn strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Object(m) => m.values().for_each(|x| strings(x, out)),
        serde_json::Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        _ => {}
    }
}

#[test]
fn x_25_builtin_vehicle_profiles_have_no_scope_fields_or_values() {
    let profiles = gor_profiles::builtin_profiles();
    assert!(profiles.len() >= 2, "expected the drone and the rover profiles");
    let v = serde_json::to_value(&profiles).unwrap();
    let mut k = std::collections::BTreeSet::new();
    keys(&v, &mut k);
    assert!(k.contains("profile_id") && k.contains("cruise_mm_per_s"), "profile keys not as expected: {k:?}");
    let bad: Vec<_> = k.iter().filter(|k| !hits(k).is_empty()).collect();
    assert!(bad.is_empty(), "scope terms in profile keys: {bad:?}");
    let mut s = Vec::new();
    strings(&v, &mut s);
    let bad: Vec<_> = s.iter().filter(|s| !hits(s).is_empty()).collect();
    assert!(bad.is_empty(), "scope terms in profile values: {bad:?}");
}

#[test]
fn x_25_pack_and_fixture_schema_keys_contain_no_scope_terms() {
    // Keys (not values: OpenStreetMap names are data) of every manifest and world file of every bundled pack,
    // of the orientation fixture and of the golden counts.
    let mut files = Vec::new();
    for group in ["atlas", "exercises"] {
        for e in std::fs::read_dir(root().join("assets").join(group)).unwrap().flatten() {
            for name in ["manifest.json", "world.json"] {
                let f = e.path().join(name);
                if f.is_file() {
                    files.push(f);
                }
            }
        }
    }
    files.push(root().join("fixtures/orientation/valley-yard.json"));
    files.push(root().join("fixtures/golden/stage3/counts.json"));
    assert!(files.len() >= 5, "{files:?}");
    let mut bad = Vec::new();
    for f in files {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let mut k = std::collections::BTreeSet::new();
        keys(&v, &mut k);
        // Entity kinds and tags are values; only keys are schema.
        for key in k {
            if !hits(&key).is_empty() {
                bad.push(format!("{}: key {key:?}", f.strip_prefix(root()).unwrap().display()));
            }
        }
    }
    assert!(bad.is_empty(), "scope terms in schema keys:\n{}", bad.join("\n"));
}

// ---------------------------------------------------------------------------
// User documents
// ---------------------------------------------------------------------------

#[test]
fn x_25_user_documents_mention_scope_terms_only_in_the_allowed_sentences() {
    let mut bad = Vec::new();
    for d in ["README.md", "docs/INSTALL.md", "docs/WALKTHROUGH.md", "docs/KNOWN_LIMITS.md", "docs/RELEASE_NOTES.md", "docs/TICK_SEMANTICS.md", "docs/PERFORMANCE.md"] {
        let text = std::fs::read_to_string(root().join(d)).unwrap().replace("\r\n", "\n");
        let h = hits(&text);
        if !h.is_empty() {
            bad.push(format!("{d}: {h:?}"));
        }
    }
    assert!(bad.is_empty(), "scope terms in user documents outside an allowed sentence:\n{}", bad.join("\n"));
    // The allow-listed sentences really are in the documents they were taken from (so they do not rot).
    let readme = std::fs::read_to_string(root().join("README.md")).unwrap().replace("\r\n", "\n").replace("\n> ", "\n");
    let readme = squash(&readme);
    assert!(readme.contains(&squash(ALLOWED_SENTENCES[0])));
    let limits = squash(&std::fs::read_to_string(root().join("docs/KNOWN_LIMITS.md")).unwrap());
    assert!(limits.contains(&squash(ALLOWED_SENTENCES[1])));
}
