//! `gen-ridge-road`: regenerate the committed Ridge Road exercise pack.
//!
//! ```text
//! cargo run -p gor-exercise --bin gen-ridge-road -- --out assets/exercises/ridge-road
//! ```
//!
//! When `--out` is the committed location (`assets/exercises/ridge-road`, the
//! default) the orientation fixture `fixtures/orientation/valley-yard.json` is
//! regenerated with it; for any other `--out` pass `--fixture <path>` to
//! write it. The output is deterministic, so running this on a clean checkout
//! changes nothing. `--check` writes nothing and fails if the files on disk
//! differ from what the generator produces.

use clap::Parser;
use gor_exercise::{ridge_road, write_pack};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(name = "gen-ridge-road", version, about = "Regenerate the deterministic Ridge Road exercise pack")]
struct Args {
    /// Directory to write the pack into.
    #[arg(long, default_value = ridge_road::PACK_DIR)]
    out: PathBuf,
    /// Where to write the orientation fixture (default: the committed fixture, but only when --out is the
    /// committed pack location).
    #[arg(long)]
    fixture: Option<PathBuf>,
    /// Write nothing; exit with an error if the files on disk differ from the generator's output.
    #[arg(long)]
    check: bool,
}

fn differs(path: &Path, bytes: &[u8]) -> bool {
    std::fs::read(path).ok().as_deref() != Some(bytes)
}

fn main() -> ExitCode {
    let args = Args::parse();
    let fixture_path: Option<PathBuf> = args
        .fixture
        .clone()
        .or_else(|| (args.out == Path::new(ridge_road::PACK_DIR)).then(|| PathBuf::from(ridge_road::FIXTURE_PATH)));
    let output = ridge_road::generate_with_fixture();
    let pack = &output.pack;

    if args.check {
        let mut stale = Vec::new();
        for (path, bytes) in &pack.files {
            let full = path.split('/').fold(args.out.clone(), |p, part| p.join(part));
            if differs(&full, bytes) {
                stale.push(full.display().to_string());
            }
        }
        if let Ok(entries) = std::fs::read_dir(args.out.join("terrain")) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".i16le") && !pack.files.contains_key(&format!("terrain/{name}")) {
                    stale.push(format!("{} (not in the generated pack)", entry.path().display()));
                }
            }
        }
        if let Some(fixture) = &fixture_path
            && differs(fixture, output.orientation_fixture.as_bytes())
        {
            stale.push(fixture.display().to_string());
        }
        if stale.is_empty() {
            println!("up to date: {} pack files match the generator", pack.files.len());
            return ExitCode::SUCCESS;
        }
        eprintln!("out of date ({} files differ):", stale.len());
        for path in stale.iter().take(10) {
            eprintln!("  {path}");
        }
        return ExitCode::FAILURE;
    }

    if let Err(e) = write_pack(&args.out, pack) {
        eprintln!("cannot write the pack to {}: {e}", args.out.display());
        return ExitCode::FAILURE;
    }
    if let Some(fixture) = &fixture_path {
        if let Some(parent) = fixture.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            eprintln!("cannot create {}: {e}", parent.display());
            return ExitCode::FAILURE;
        }
        if differs(fixture, output.orientation_fixture.as_bytes())
            && let Err(e) = std::fs::write(fixture, output.orientation_fixture.as_bytes())
        {
            eprintln!("cannot write {}: {e}", fixture.display());
            return ExitCode::FAILURE;
        }
        println!("orientation fixture: {}", fixture.display());
    }
    let total: u64 = pack.manifest.assets.iter().map(|a| a.bytes).sum();
    println!(
        "wrote {} to {}: {} chunks, {} bytes of assets, content hash {}",
        pack.manifest.title,
        args.out.display(),
        pack.manifest.chunks.len(),
        total,
        pack.manifest.content_hash
    );
    ExitCode::SUCCESS
}
