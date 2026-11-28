//! Offline data integrity (brief 01): damage a **copy** of the Ridge Road
//! pack and check that the error names the asset and the remedy, and that the
//! installed original is never touched.

mod common;

use common::*;
use gor_core::pack::{PackError, chunk_asset_path, reinstall_remedy};
use gor_core::terrain::ChunkIx;
use gor_exercise::{ExercisePack, list_exercises};
use std::path::PathBuf;

/// A copy of the committed pack in `<tempdir>/ridge-road`.
fn copy_of_the_pack() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ridge-road");
    copy_tree(&pack_dir(), &root);
    (dir, root)
}

fn asset_path(root: &std::path::Path, asset: &str) -> PathBuf {
    asset.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

fn assert_names_pack_and_remedy(err: &PackError) {
    let text = err.to_string();
    assert!(text.contains("ridge-road"), "the message names the pack: {text}");
    assert_eq!(err.remedy(), reinstall_remedy("assets/exercises/ridge-road"));
    assert!(text.contains("restore the pack from the release archive"), "{text}");
    assert!(text.contains("the installed copy was not modified"), "{text}");
}

#[test]
fn a_missing_terrain_chunk_is_named_with_the_remedy_and_the_original_is_untouched() {
    let original_before = hash_tree(&pack_dir());
    let (_keep, copy) = copy_of_the_pack();

    // Delete one chunk from the copy.
    let victim = pack().manifest().chunks[pack().manifest().chunks.len() / 2];
    let asset = chunk_asset_path(victim);
    std::fs::remove_file(asset_path(&copy, &asset)).unwrap();
    let copy_before = hash_tree(&copy);

    // `open` reads only the manifest, so it still succeeds; verify and load_world name the file.
    let damaged = ExercisePack::open(&copy).expect("the manifest is intact");
    for err in [damaged.verify().unwrap_err(), damaged.load_world().unwrap_err()] {
        match &err {
            PackError::MissingAsset { asset: named, .. } => {
                assert_eq!(named, &asset, "names exactly the deleted chunk")
            }
            other => panic!("expected MissingAsset, got {other}"),
        }
        assert_eq!(err.asset(), Some(asset.as_str()));
        assert_names_pack_and_remedy(&err);
        eprintln!("{err}");
    }

    // Neither the copy nor the original was written to by the failed checks.
    assert_eq!(hash_tree(&copy), copy_before, "the loader does not repair the copy");
    assert_eq!(hash_tree(&pack_dir()), original_before, "the installed original is byte-identical");
}

#[test]
fn a_corrupted_byte_in_world_json_is_reported_as_a_corrupt_asset() {
    let original_before = hash_tree(&pack_dir());
    let (_keep, copy) = copy_of_the_pack();
    let path = copy.join("world.json");
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();

    let damaged = ExercisePack::open(&copy).expect("the manifest is intact");
    for err in [damaged.verify().unwrap_err(), damaged.load_world().unwrap_err()] {
        match &err {
            PackError::CorruptAsset { asset, detail, .. } => {
                assert_eq!(asset, "world.json");
                assert!(detail.contains("SHA-256"), "{detail}");
            }
            other => panic!("expected CorruptAsset, got {other}"),
        }
        assert_names_pack_and_remedy(&err);
    }
    assert_eq!(hash_tree(&pack_dir()), original_before);
}

#[test]
fn a_truncated_terrain_chunk_is_reported_as_corrupt_by_size() {
    let (_keep, copy) = copy_of_the_pack();
    let asset = chunk_asset_path(pack().manifest().chunks[3]);
    let path = asset_path(&copy, &asset);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 2]).unwrap();
    let err = ExercisePack::open(&copy).unwrap().verify().unwrap_err();
    assert!(
        matches!(&err, PackError::CorruptAsset { asset: a, detail, .. } if *a == asset && detail.contains("size")),
        "{err}"
    );
}

#[test]
fn a_missing_manifest_is_reported_as_such() {
    let (_keep, copy) = copy_of_the_pack();
    std::fs::remove_file(copy.join("manifest.json")).unwrap();
    let err = ExercisePack::open(&copy).unwrap_err();
    assert!(matches!(err, PackError::ManifestMissing { .. }), "{err}");
    assert_names_pack_and_remedy(&err);
    assert!(err.to_string().contains("manifest.json"));
}

#[test]
fn schema_version_99_is_unsupported_and_the_error_names_it() {
    let original_before = hash_tree(&pack_dir());
    let (_keep, copy) = copy_of_the_pack();
    let path = copy.join("manifest.json");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"schema_version\": 1,"));
    std::fs::write(&path, text.replace("\"schema_version\": 1,", "\"schema_version\": 99,")).unwrap();
    let err = ExercisePack::open(&copy).unwrap_err();
    assert!(matches!(err, PackError::UnsupportedSchema { found: 99, .. }), "{err}");
    assert!(err.to_string().contains("99"), "{err}");
    assert_names_pack_and_remedy(&err);
    assert_eq!(hash_tree(&pack_dir()), original_before);
}

#[test]
fn a_manifest_hash_that_no_longer_matches_its_asset_is_reported_against_that_asset() {
    let (_keep, copy) = copy_of_the_pack();
    let path = copy.join("manifest.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let victim = &pack().manifest().assets[0];
    std::fs::write(&path, text.replacen(&victim.sha256, &"0".repeat(64), 1)).unwrap();
    let err = ExercisePack::open(&copy).unwrap().verify().unwrap_err();
    assert!(matches!(&err, PackError::CorruptAsset { asset, .. } if *asset == victim.path), "{err}");
}

#[test]
fn list_exercises_returns_ridge_road_for_the_real_directory() {
    let listing = list_exercises(&exercises_dir());
    let ok: Vec<_> = listing.iter().filter_map(|r| r.as_ref().ok()).collect();
    let ridge = ok.iter().find(|l| l.exercise_id.as_str() == "ridge-road").expect("Ridge Road is installed");
    assert_eq!(ridge.title, "Ridge Road");
    assert_eq!(ridge.kind, gor_core::world::ExerciseKind::Authored);
    assert_eq!(ridge.root, pack_dir());
    assert_eq!(ridge.content_hash, pack().manifest().content_hash);
    assert!(listing.iter().all(Result::is_ok), "no installed pack is broken: {listing:?}");
    let ids: Vec<String> = ok.iter().map(|l| l.exercise_id.to_string()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "sorted by exercise id");
}

#[test]
fn list_exercises_reports_a_broken_pack_as_an_error_entry_instead_of_skipping_it() {
    let root = tempfile::tempdir().unwrap();
    copy_tree(&pack_dir(), &root.path().join("ridge-road"));
    // A broken neighbour: a manifest with an unsupported schema version.
    let broken = root.path().join("aaa-future-pack");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(
        broken.join("manifest.json"),
        "{\"schema_version\": 99, \"pack_type\": \"exercise\", \"exercise_id\": \"aaa-future-pack\"}",
    )
    .unwrap();
    // And a directory with nothing in it.
    std::fs::create_dir_all(root.path().join("zzz-empty")).unwrap();

    let listing = list_exercises(root.path());
    assert_eq!(listing.len(), 3, "every pack directory yields an entry");
    assert!(
        matches!(&listing[0], Err(PackError::UnsupportedSchema { found: 99, pack, .. }) if pack.pack_id == "aaa-future-pack"),
        "{:?}",
        listing[0]
    );
    assert_eq!(listing[1].as_ref().unwrap().exercise_id.as_str(), "ridge-road");
    assert!(
        matches!(&listing[2], Err(PackError::ManifestMissing { pack, .. }) if pack.pack_id == "zzz-empty"),
        "{:?}",
        listing[2]
    );
    for err in listing.iter().filter_map(|r| r.as_ref().err()) {
        assert!(!err.remedy().is_empty() && err.to_string().contains("Remedy"), "{err}");
    }
}

#[test]
fn a_stray_unlisted_terrain_file_is_ignored_because_the_manifest_is_the_source_of_truth() {
    let (_keep, copy) = copy_of_the_pack();
    let stray = copy.join("terrain").join(format!("{}.i16le", ChunkIx::new(900, 900).file_stem()));
    std::fs::write(&stray, [0u8; 8450]).unwrap();
    let pack = ExercisePack::open(&copy).unwrap();
    pack.verify().expect("unlisted files do not affect verification");
    assert!(!pack.load_world().unwrap().terrain.has_chunk(ChunkIx::new(900, 900)));
}

/// On a case-insensitive file system (Windows), a manifest entry written with the
/// wrong case must not verify by accident: the same pack would fail on Linux.
#[test]
fn a_manifest_entry_with_the_wrong_case_does_not_verify() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("world.json"), b"{}").unwrap();
    // `DirSource` is private; exercise it through the public pack API by copying
    // the real pack and renaming a file's case in the manifest.
    let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/exercises/ridge-road");
    let copy = dir.path().join("ridge-road");
    copy_dir(&real, &copy);
    let manifest_path = copy.join("manifest.json");
    let text = std::fs::read_to_string(&manifest_path).unwrap();
    let broken = text.replacen("\"path\": \"world.json\"", "\"path\": \"WORLD.JSON\"", 1);
    assert_ne!(text, broken, "test setup: the manifest must list world.json");
    std::fs::write(&manifest_path, broken).unwrap();
    let pack = gor_exercise::ExercisePack::open(&copy).unwrap();
    let err = pack.verify().unwrap_err();
    assert!(err.to_string().contains("world.json"), "the error must name the file: {err}");
    assert!(err.to_string().contains("Remedy"), "{err}");
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
