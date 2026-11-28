//! Shared helpers for the CLI integration tests. Every test runs the commands
//! in-process through `gor_cli::cli::run` (the same code `gor-headless` runs),
//! against the real packs in the repository's `assets/` and a temporary
//! profile directory. Nothing here reads or writes the user's real profile.

#![allow(dead_code)]

use gor_cli::cli;
use gor_core::canon::sha256_hex;
use gor_sim::RunRecord;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// The repository's bundled assets.
pub fn assets_dir() -> PathBuf {
    repo_root().join("assets")
}

/// The committed golden fixture folder.
pub fn golden_dir() -> PathBuf {
    repo_root().join("fixtures").join("golden").join("stage3")
}

/// What a command printed and returned.
#[derive(Debug)]
pub struct Out {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Out {
    /// Panic with everything printed unless the command succeeded.
    pub fn ok(self) -> Out {
        assert_eq!(self.code, 0, "expected success\nstdout:\n{}\nstderr:\n{}", self.out, self.err);
        self
    }
    /// Panic unless the command returned `code`.
    pub fn code(self, code: i32) -> Out {
        assert_eq!(self.code, code, "expected exit code {code}\nstdout:\n{}\nstderr:\n{}", self.out, self.err);
        self
    }
}

/// Run `gor-headless --assets <repo assets> --profile-dir <home> <args...>`.
pub fn gor(home: &Path, args: &[&str]) -> Out {
    gor_assets(&assets_dir(), home, args)
}

/// [`gor`] with another asset root.
pub fn gor_assets(assets: &Path, home: &Path, args: &[&str]) -> Out {
    let mut argv: Vec<String> = vec![
        "gor-headless".into(),
        "--assets".into(),
        assets.display().to_string(),
        "--profile-dir".into(),
        home.display().to_string(),
    ];
    argv.extend(args.iter().map(ToString::to_string));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli::run(argv, &mut out, &mut err);
    Out { code, out: String::from_utf8_lossy(&out).into_owned(), err: String::from_utf8_lossy(&err).into_owned() }
}

/// A fresh temporary profile directory.
pub fn temp_home() -> tempfile::TempDir {
    tempfile::tempdir().expect("temp dir")
}

/// SHA-256 of every file under `dir`, keyed by relative path (sorted).
pub fn hash_tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).expect("inside root").to_string_lossy().replace('\\', "/");
                out.insert(rel, sha256_hex(&std::fs::read(&path).expect("read file")));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Copy a directory tree.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create dir");
    for entry in std::fs::read_dir(from).expect("read dir") {
        let path = entry.expect("entry").path();
        let target = to.join(path.file_name().expect("name"));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("copy");
        }
    }
}

/// The Stage 3 pair, run once per test binary through the CLI and kept in a
/// scratch profile directory under the target folder.
pub struct Fixture {
    pub home: PathBuf,
    pub baseline_plan: PathBuf,
    pub after_plan: PathBuf,
    /// Run directories inside `home/runs`.
    pub baseline_dir: PathBuf,
    pub after_dir: PathBuf,
    pub baseline: RunRecord,
    pub after: RunRecord,
}

pub const BASELINE_RUN_ID: &str = "stage3-baseline";
pub const AFTER_RUN_ID: &str = "stage3-after-storm";

pub fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let exe = std::env::current_exe().expect("test exe");
        let stem = exe.file_stem().expect("stem").to_string_lossy().into_owned();
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fixture-{stem}"));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("profile");
        std::fs::create_dir_all(&home).expect("create fixture dir");
        gor(&home, &["revision", "create-after-storm"]).ok();
        let baseline_plan = root.join("baseline.plan.json");
        let after_plan = root.join("after-storm.plan.json");
        gor(&home, &["plan", "demo", "--out", baseline_plan.to_str().unwrap()]).ok();
        gor(&home, &["plan", "demo", "--variant", "after-storm", "--out", after_plan.to_str().unwrap()]).ok();
        gor(&home, &["run", baseline_plan.to_str().unwrap(), "--run-id", BASELINE_RUN_ID]).ok();
        gor(&home, &["run", after_plan.to_str().unwrap(), "--run-id", AFTER_RUN_ID]).ok();
        let baseline_dir = home.join("runs").join(BASELINE_RUN_ID);
        let after_dir = home.join("runs").join(AFTER_RUN_ID);
        let baseline = gor_cli::runs::read_run_dir(&baseline_dir).expect("baseline run reads back");
        let after = gor_cli::runs::read_run_dir(&after_dir).expect("after storm run reads back");
        Fixture { home, baseline_plan, after_plan, baseline_dir, after_dir, baseline, after }
    })
}
