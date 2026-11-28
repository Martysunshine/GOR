//! Opening, verifying and listing exercise packs, and writing generated ones.
//!
//! An installed pack is **immutable**: nothing in this file writes to a pack
//! except [`write_pack`], which only the generator binary calls. Every failure
//! is a [`PackError`] that names the pack, the asset and the remedy.

use gor_core::ids::ExerciseId;
use gor_core::pack::{
    EXERCISE_SCHEMA_VERSION, ExerciseManifest, PackError, PackLabel, PackSource, WORLD_ASSET_PATH, chunk_asset_path,
    is_safe_relative_path, reinstall_remedy, verify_assets,
};
use gor_core::terrain::{Chunk, Terrain};
use gor_core::world::{ExerciseKind, ExerciseRef, World, WorldData};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `pack_type` of an exercise pack's manifest.
pub const EXERCISE_PACK_TYPE: &str = "exercise";
/// Name of the manifest inside a pack.
pub const MANIFEST_FILE: &str = "manifest.json";

/// The standard remedy for a damaged installed exercise pack, naming where it lives in a checkout.
pub fn pack_remedy(pack_id: &str) -> String {
    reinstall_remedy(&format!("assets/exercises/{pack_id}"))
}

/// Reads files of a pack directory. Never writes.
#[derive(Clone, Debug)]
struct DirSource {
    root: PathBuf,
}

impl PackSource for DirSource {
    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        if !is_safe_relative_path(path) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("unsafe path '{path}'")));
        }
        let full = path.split('/').fold(self.root.clone(), |p, part| p.join(part));
        let bytes = match std::fs::read(&full) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // The platform found *a* file. Make sure it is the one named: on a
        // case-insensitive or alias-happy file system `WORLD.JSON` or
        // `WORLD~1.JSO` opens `world.json`, which would let a manifest verify
        // on Windows and fail on Linux.
        if self.has_exact_name(&full, path)? { Ok(Some(bytes)) } else { Ok(None) }
    }
}

impl DirSource {
    /// Whether the canonical (real, on-disk) path of `full` is the pack root
    /// followed by exactly the components of `path`.
    fn has_exact_name(&self, full: &std::path::Path, path: &str) -> std::io::Result<bool> {
        let missing = |e: std::io::Error| if e.kind() == std::io::ErrorKind::NotFound { Ok(false) } else { Err(e) };
        let (root, real) = match (std::fs::canonicalize(&self.root), std::fs::canonicalize(full)) {
            (Ok(root), Ok(real)) => (root, real),
            (Err(e), _) | (_, Err(e)) => return missing(e),
        };
        let Ok(relative) = real.strip_prefix(&root) else { return Ok(false) };
        let mut on_disk = relative.components();
        for part in path.split('/') {
            match on_disk.next() {
                Some(std::path::Component::Normal(name)) if name.to_str() == Some(part) => {}
                _ => return Ok(false),
            }
        }
        Ok(on_disk.next().is_none())
    }
}

/// Keeps every file read, so the bytes that are parsed are exactly the bytes
/// that were verified and each file is read from disk once.
struct Recording<'a> {
    inner: &'a dyn PackSource,
    seen: RefCell<BTreeMap<String, Vec<u8>>>,
}

impl PackSource for Recording<'_> {
    fn describe(&self) -> String {
        self.inner.describe()
    }

    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        let got = self.inner.read(path)?;
        if let Some(bytes) = &got {
            self.seen.borrow_mut().insert(path.to_string(), bytes.clone());
        }
        Ok(got)
    }
}

/// An opened exercise pack. Holds the manifest; reads nothing else until asked.
#[derive(Clone, Debug)]
pub struct ExercisePack {
    root: PathBuf,
    manifest: ExerciseManifest,
    label: PackLabel,
    remedy: String,
}

fn label_for(root: &Path, pack_id: String) -> PackLabel {
    PackLabel { pack_type: EXERCISE_PACK_TYPE.into(), pack_id, root: root.display().to_string() }
}

impl ExercisePack {
    /// Open a pack from its directory. Reads **only** `manifest.json`: it must
    /// exist, parse, be an exercise pack of a supported schema version and
    /// carry a valid chunk spec. Use [`ExercisePack::verify`] to check the
    /// rest.
    pub fn open(root: &Path) -> Result<ExercisePack, PackError> {
        let dir_name =
            root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let mut label = label_for(root, dir_name.clone());
        let mut remedy = pack_remedy(&dir_name);
        let manifest_invalid = |label: &PackLabel, remedy: &str, detail: String| PackError::ManifestInvalid {
            pack: label.clone(),
            detail,
            remedy: remedy.to_string(),
        };

        let source = DirSource { root: root.to_path_buf() };
        let bytes = match source.read(MANIFEST_FILE) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err(PackError::ManifestMissing { pack: label, remedy }),
            Err(e) => return Err(manifest_invalid(&label, &remedy, format!("cannot be read: {e}"))),
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| manifest_invalid(&label, &remedy, format!("not valid JSON: {e}")))?;
        if let Some(id) = value.get("exercise_id").and_then(serde_json::Value::as_str) {
            label.pack_id = id.to_string();
            remedy = pack_remedy(id);
        }

        let Some(found) = value.get("schema_version").and_then(serde_json::Value::as_u64) else {
            return Err(manifest_invalid(&label, &remedy, "schema_version is missing or not a whole number".into()));
        };
        if found != u64::from(EXERCISE_SCHEMA_VERSION) {
            return Err(PackError::UnsupportedSchema {
                pack: label,
                found: u32::try_from(found).unwrap_or(u32::MAX),
                supported: EXERCISE_SCHEMA_VERSION.to_string(),
                remedy,
            });
        }
        let pack_type = value.get("pack_type").and_then(serde_json::Value::as_str);
        if pack_type != Some(EXERCISE_PACK_TYPE) {
            return Err(PackError::WrongPackType {
                pack: label,
                expected: EXERCISE_PACK_TYPE.into(),
                found: pack_type.unwrap_or("(missing)").to_string(),
                remedy,
            });
        }
        let manifest: ExerciseManifest =
            serde_json::from_value(value).map_err(|e| manifest_invalid(&label, &remedy, e.to_string()))?;
        manifest.chunk_spec.validate().map_err(|e| PackError::Invalid {
            pack: label.clone(),
            detail: format!("manifest.json: {e}"),
            remedy: remedy.clone(),
        })?;
        Ok(ExercisePack { root: root.to_path_buf(), manifest, label, remedy })
    }

    pub fn manifest(&self) -> &ExerciseManifest {
        &self.manifest
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn invalid(&self, detail: impl Into<String>) -> PackError {
        PackError::Invalid { pack: self.label.clone(), detail: detail.into(), remedy: self.remedy.clone() }
    }

    fn corrupt(&self, asset: &str, detail: impl Into<String>) -> PackError {
        PackError::CorruptAsset {
            pack: self.label.clone(),
            asset: asset.to_string(),
            detail: detail.into(),
            remedy: self.remedy.clone(),
        }
    }

    fn missing(&self, asset: &str) -> PackError {
        PackError::MissingAsset { pack: self.label.clone(), asset: asset.to_string(), remedy: self.remedy.clone() }
    }

    /// Check what the manifest says about itself before touching any file.
    fn check_manifest(&self) -> Result<(), PackError> {
        let m = &self.manifest;
        if m.kind == ExerciseKind::Authored && m.geo_source.is_some() {
            return Err(self.invalid("manifest.json: an authored exercise must not carry a geographic source"));
        }
        for w in m.chunks.windows(2) {
            if w[0] >= w[1] {
                return Err(self.invalid(format!(
                    "manifest.json: chunk list is not strictly ascending at {} then {}",
                    w[0].file_stem(),
                    w[1].file_stem()
                )));
            }
        }
        for w in m.assets.windows(2) {
            if w[0].path == w[1].path {
                return Err(self.invalid(format!("manifest.json: asset '{}' is listed more than once", w[0].path)));
            }
        }
        let by_path: BTreeMap<&str, u64> = m.assets.iter().map(|a| (a.path.as_str(), a.bytes)).collect();
        if !by_path.contains_key(WORLD_ASSET_PATH) {
            return Err(self.invalid(format!("manifest.json: no asset entry for '{WORLD_ASSET_PATH}'")));
        }
        let chunk_bytes = m.chunk_spec.samples_per_chunk() as u64 * 2;
        for ix in &m.chunks {
            let path = chunk_asset_path(*ix);
            match by_path.get(path.as_str()) {
                None => {
                    return Err(
                        self.invalid(format!("manifest.json: chunk {} has no asset entry '{path}'", ix.file_stem()))
                    );
                }
                Some(&bytes) if bytes != chunk_bytes => {
                    return Err(self.corrupt(
                        &path,
                        format!(
                            "manifest.json lists {bytes} bytes but a {}-sample chunk needs {chunk_bytes}",
                            m.chunk_spec.samples_per_chunk()
                        ),
                    ));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    fn verify_source(&self, source: &dyn PackSource) -> Result<(), PackError> {
        self.check_manifest()?;
        verify_assets(source, &self.label, &self.manifest.assets, &self.manifest.content_hash, &self.remedy)
    }

    /// Check every asset: presence, size, SHA-256 and the content hash.
    /// Read-only; returns the first problem in path order.
    pub fn verify(&self) -> Result<(), PackError> {
        self.verify_source(&DirSource { root: self.root.clone() })
    }

    /// Verify, then build the baseline [`World`]: revision `None`, base hash =
    /// the pack's content hash. Every file is read once and the bytes parsed
    /// are the bytes verified.
    pub fn load_world(&self) -> Result<World, PackError> {
        let dir = DirSource { root: self.root.clone() };
        let recording = Recording { inner: &dir, seen: RefCell::new(BTreeMap::new()) };
        self.verify_source(&recording)?;
        let mut files = recording.seen.into_inner();

        let spec = self.manifest.chunk_spec;
        let world_bytes = files.remove(WORLD_ASSET_PATH).ok_or_else(|| self.missing(WORLD_ASSET_PATH))?;
        let data: WorldData = serde_json::from_slice(&world_bytes)
            .map_err(|e| self.corrupt(WORLD_ASSET_PATH, format!("cannot be parsed: {e}")))?;

        let mut terrain = Terrain::new(spec).map_err(|e| self.invalid(format!("manifest.json: {e}")))?;
        for ix in &self.manifest.chunks {
            let path = chunk_asset_path(*ix);
            let bytes = files.remove(&path).ok_or_else(|| self.missing(&path))?;
            let chunk = Chunk::from_le_bytes(&spec, *ix, &bytes).map_err(|e| self.corrupt(&path, e.to_string()))?;
            terrain.insert_chunk(*ix, chunk).map_err(|e| self.corrupt(&path, e.to_string()))?;
        }
        terrain.verify_seams().map_err(|e| {
            let asset = match &e {
                gor_core::terrain::TerrainError::SeamMismatch { a, .. } => chunk_asset_path(*a),
                _ => "terrain".to_string(),
            };
            self.corrupt(&asset, e.to_string())
        })?;

        World::from_parts(
            ExerciseRef {
                exercise_id: self.manifest.exercise_id.clone(),
                base_hash: self.manifest.content_hash.clone(),
                revision_id: None,
            },
            self.manifest.title.clone(),
            self.manifest.kind,
            terrain,
            data,
        )
        .map_err(|e| self.invalid(format!("world.json: {e}")))
    }
}

/// One installed exercise, as shown on the start screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExerciseListing {
    pub exercise_id: ExerciseId,
    pub title: String,
    pub kind: ExerciseKind,
    pub root: PathBuf,
    pub content_hash: String,
}

/// List the exercise packs under `exercises_root` (one sub-directory per
/// pack), sorted by exercise ID. A pack whose manifest cannot be read is
/// returned as an error entry, not skipped, so the start screen can show it.
/// Only manifests are read; use [`ExercisePack::verify`] before relying on a
/// pack. Hidden directories and plain files are ignored; a missing root lists
/// nothing.
pub fn list_exercises(exercises_root: &Path) -> Vec<Result<ExerciseListing, PackError>> {
    let Ok(read_dir) = std::fs::read_dir(exercises_root) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = read_dir
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    dirs.sort();
    let mut entries: Vec<(String, String, Result<ExerciseListing, PackError>)> = dirs
        .into_iter()
        .map(|(dir_name, path)| {
            let result = ExercisePack::open(&path).map(|pack| ExerciseListing {
                exercise_id: pack.manifest.exercise_id.clone(),
                title: pack.manifest.title.clone(),
                kind: pack.manifest.kind,
                root: path.clone(),
                content_hash: pack.manifest.content_hash.clone(),
            });
            let key = match &result {
                Ok(listing) => listing.exercise_id.to_string(),
                Err(e) => pack_id_of(e).unwrap_or_else(|| dir_name.clone()),
            };
            (key, dir_name, result)
        })
        .collect();
    entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    entries.into_iter().map(|(_, _, r)| r).collect()
}

fn pack_id_of(e: &PackError) -> Option<String> {
    match e {
        PackError::ManifestMissing { pack, .. }
        | PackError::ManifestInvalid { pack, .. }
        | PackError::UnsupportedSchema { pack, .. }
        | PackError::WrongPackType { pack, .. }
        | PackError::MissingAsset { pack, .. }
        | PackError::CorruptAsset { pack, .. }
        | PackError::UnsafePath { pack, .. }
        | PackError::ContentHashMismatch { pack, .. }
        | PackError::Invalid { pack, .. } => Some(pack.pack_id.clone()),
    }
}

/// A pack built in memory: its manifest and every file, keyed by relative path
/// (`manifest.json` included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedPack {
    pub manifest: ExerciseManifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Write a generated pack into `dir`, creating directories as needed and
/// leaving files whose bytes already match untouched. Stale terrain chunks
/// (`terrain/*.i16le` not in the pack) are removed so a regenerated pack
/// never keeps chunks from an earlier layout. Used by the generator binary
/// only; loaders never call it.
pub fn write_pack(dir: &Path, pack: &GeneratedPack) -> std::io::Result<()> {
    for (path, bytes) in &pack.files {
        if !is_safe_relative_path(path) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("unsafe pack path '{path}'")));
        }
        let full = path.split('/').fold(dir.to_path_buf(), |p, part| p.join(part));
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::read(&full).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&full, bytes)?;
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir.join("terrain")) {
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".i16le") && !pack.files.contains_key(&format!("terrain/{name}")) {
                std::fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Loader behaviour on a tiny synthetic pack, independent of Ridge Road.

    use super::*;
    use gor_core::canon::sha256_hex;
    use gor_core::geom::{PointMm, PosMm};
    use gor_core::ids::{AirPathId, LandmarkId, RouteId, SegmentId, StopId};
    use gor_core::pack::{AssetEntry, GeoSource, content_hash};
    use gor_core::route::{RouteData, RouteSegment};
    use gor_core::terrain::{ChunkIx, ChunkSpec, SampleIx};
    use gor_core::world::{AirPathData, Landmark, Stop, Waypoint};

    fn spec() -> ChunkSpec {
        ChunkSpec { cells_per_side: 4, cell_mm: 16_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 }
    }

    /// Height of sample `(i, j)` in the synthetic terrain: a plane.
    fn plane(i: i64, j: i64) -> i16 {
        (10 * i + 100 * j) as i16
    }

    fn chunk_bytes(ix: ChunkIx) -> Vec<u8> {
        let o = spec().chunk_origin_sample(ix);
        let mut heights_q = Vec::new();
        for lj in 0..=4 {
            for li in 0..=4 {
                heights_q.push(plane(o.i + li, o.j + lj));
            }
        }
        Chunk { heights_q }.to_le_bytes()
    }

    fn world_data() -> WorldData {
        WorldData {
            routes: vec![RouteData {
                id: RouteId::new("test-road").unwrap(),
                name: "Test road".into(),
                vertices: vec![PointMm::from_m(10, 10), PointMm::from_m(60, 10), PointMm::from_m(110, 20)],
                segments: vec![
                    RouteSegment { id: SegmentId::new("seg-000").unwrap(), first_vertex: 0, last_vertex: 1 },
                    RouteSegment { id: SegmentId::new("seg-001").unwrap(), first_vertex: 1, last_vertex: 2 },
                ],
            }],
            stops: vec![Stop {
                id: StopId::new("mid").unwrap(),
                name: "Mid".into(),
                route_id: RouteId::new("test-road").unwrap(),
                chainage_um: 50_000_000,
                dwell_ticks: 3,
            }],
            landmarks: vec![Landmark {
                id: LandmarkId::new("node").unwrap(),
                name: "Node".into(),
                sample: SampleIx::new(3, 2),
            }],
            ..WorldData::default()
        }
    }

    fn pretty(value: &impl serde::Serialize) -> Vec<u8> {
        let mut text = serde_json::to_string_pretty(value).unwrap();
        text.push('\n');
        text.into_bytes()
    }

    /// Build a pack from raw terrain/world files, computing a consistent manifest.
    fn assemble(mut files: BTreeMap<String, Vec<u8>>, chunks: &[ChunkIx], sp: ChunkSpec) -> GeneratedPack {
        let mut assets: Vec<AssetEntry> = files
            .iter()
            .map(|(p, b)| AssetEntry { path: p.clone(), bytes: b.len() as u64, sha256: sha256_hex(b) })
            .collect();
        assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        let manifest = ExerciseManifest {
            schema_version: EXERCISE_SCHEMA_VERSION,
            pack_type: EXERCISE_PACK_TYPE.into(),
            exercise_id: ExerciseId::new("tiny").unwrap(),
            pack_version: "1".into(),
            title: "Tiny".into(),
            kind: ExerciseKind::Authored,
            description: "A synthetic pack for loader tests.".into(),
            frame: "local metres: x east, y north, z up; no geographic transformation".into(),
            chunk_spec: sp,
            chunks: chunks.to_vec(),
            coordinate_precision_mm: 1,
            route_length_tolerance_um: 1_000,
            generator: "test".into(),
            geo_source: None,
            content_hash: content_hash(&assets),
            assets,
        };
        files.insert(MANIFEST_FILE.into(), pretty(&manifest));
        GeneratedPack { manifest, files }
    }

    fn tiny_files(chunks: &[ChunkIx], data: &WorldData) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        files.insert(WORLD_ASSET_PATH.to_string(), pretty(data));
        for ix in chunks {
            files.insert(chunk_asset_path(*ix), chunk_bytes(*ix));
        }
        files
    }

    const TWO: [ChunkIx; 2] = [ChunkIx::new(0, 0), ChunkIx::new(1, 0)];

    fn tiny_pack() -> GeneratedPack {
        assemble(tiny_files(&TWO, &world_data()), &TWO, spec())
    }

    fn installed(pack: &GeneratedPack) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write_pack(&dir.path().join("tiny"), pack).unwrap();
        dir
    }

    #[test]
    fn a_pack_written_to_disk_opens_verifies_and_loads_as_the_baseline() {
        let pack = tiny_pack();
        let dir = installed(&pack);
        let opened = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        assert_eq!(opened.manifest(), &pack.manifest);
        opened.verify().unwrap();
        let world = opened.load_world().unwrap();
        assert_eq!(world.exercise.revision_id, None);
        assert_eq!(world.exercise.base_hash, pack.manifest.content_hash);
        assert_eq!(world.terrain.chunk_count(), 2);
        assert_eq!(world.terrain.height_q(SampleIx::new(5, 2)), Some(plane(5, 2)));
        world.terrain.verify_seams().unwrap();
        // The state hash depends only on content: loading twice gives the same value.
        assert_eq!(world.state_hash(), opened.load_world().unwrap().state_hash());
    }

    #[test]
    fn rewriting_a_pack_removes_stale_chunks_and_leaves_matching_files_alone() {
        let dir = installed(&tiny_pack());
        let root = dir.path().join("tiny");
        let stale = root.join("terrain").join(format!("{}.i16le", ChunkIx::new(1, 0).file_stem()));
        assert!(stale.exists());
        let one = [ChunkIx::new(0, 0)];
        let smaller = assemble(tiny_files(&one, &world_data()), &one, spec());
        write_pack(&root, &smaller).unwrap();
        assert!(!stale.exists(), "the stale chunk must be pruned");
        ExercisePack::open(&root).unwrap().verify().unwrap();
    }

    #[test]
    fn write_pack_refuses_an_unsafe_path() {
        let mut pack = tiny_pack();
        pack.files.insert("../escape.txt".into(), vec![1]);
        let dir = tempfile::tempdir().unwrap();
        let err = write_pack(&dir.path().join("tiny"), &pack).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }

    fn edit_manifest(root: &Path, f: impl FnOnce(&mut serde_json::Value)) {
        let path = root.join(MANIFEST_FILE);
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        f(&mut v);
        std::fs::write(path, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    }

    #[test]
    fn manifest_problems_are_reported_by_open_with_the_pack_and_remedy() {
        let dir = installed(&tiny_pack());
        let root = dir.path().join("tiny");

        edit_manifest(&root, |v| v["pack_type"] = "atlas".into());
        let err = ExercisePack::open(&root).unwrap_err();
        assert!(matches!(&err, PackError::WrongPackType { found, .. } if found == "atlas"), "{err}");
        assert!(err.to_string().contains("tiny"), "the pack is named: {err}");
        assert_eq!(err.remedy(), pack_remedy("tiny"));

        edit_manifest(&root, |v| {
            v["pack_type"] = "exercise".into();
            v.as_object_mut().unwrap().remove("schema_version");
        });
        assert!(matches!(ExercisePack::open(&root).unwrap_err(), PackError::ManifestInvalid { .. }));

        edit_manifest(&root, |v| v["schema_version"] = 99.into());
        let err = ExercisePack::open(&root).unwrap_err();
        assert!(matches!(&err, PackError::UnsupportedSchema { found: 99, .. }), "{err}");

        edit_manifest(&root, |v| {
            v["schema_version"] = 1.into();
            v["chunk_spec"]["cell_mm"] = 0.into();
        });
        assert!(matches!(ExercisePack::open(&root).unwrap_err(), PackError::Invalid { .. }));

        std::fs::write(root.join(MANIFEST_FILE), b"{ not json").unwrap();
        assert!(matches!(ExercisePack::open(&root).unwrap_err(), PackError::ManifestInvalid { .. }));
        std::fs::remove_file(root.join(MANIFEST_FILE)).unwrap();
        assert!(matches!(ExercisePack::open(&root).unwrap_err(), PackError::ManifestMissing { .. }));
    }

    #[test]
    fn a_chunk_of_the_wrong_size_is_corrupt_and_named() {
        let mut files = tiny_files(&TWO, &world_data());
        let path = chunk_asset_path(TWO[1]);
        files.get_mut(&path).unwrap().truncate(40);
        let dir = installed(&assemble(files, &TWO, spec()));
        let pack = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        let err = pack.verify().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { asset, .. } if *asset == path), "{err}");
    }

    #[test]
    fn terrain_that_disagrees_across_a_chunk_seam_is_corrupt() {
        let mut files = tiny_files(&TWO, &world_data());
        // Sample (4, 1) is the west edge of chunk (1,0) and the east edge of chunk (0,0).
        let path = chunk_asset_path(TWO[1]);
        let idx = spec().local_index(TWO[1], SampleIx::new(4, 1)).unwrap();
        files.get_mut(&path).unwrap()[idx * 2] ^= 0x01;
        let dir = installed(&assemble(files, &TWO, spec()));
        let pack = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        pack.verify().unwrap(); // every hash matches; the disagreement is in the data itself
        let err = pack.load_world().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { detail, .. } if detail.contains("seam")), "{err}");
        assert_eq!(err.asset(), Some(chunk_asset_path(TWO[0]).as_str()));
    }

    #[test]
    fn a_world_with_a_broken_reference_is_invalid_not_a_panic() {
        let mut data = world_data();
        data.air_paths.push(AirPathData {
            id: AirPathId::new("loop").unwrap(),
            name: "Loop".into(),
            waypoints: vec![
                Waypoint {
                    pos: PosMm::from_m(20, 20, 50),
                    stop_id: Some(StopId::new("ghost").unwrap()),
                    dwell_ticks: 1,
                },
                Waypoint { pos: PosMm::from_m(50, 20, 50), stop_id: None, dwell_ticks: 0 },
            ],
            closed: true,
        });
        let dir = installed(&assemble(tiny_files(&TWO, &data), &TWO, spec()));
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().load_world().unwrap_err();
        assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("ghost")), "{err}");

        let mut files = tiny_files(&TWO, &world_data());
        files.insert(WORLD_ASSET_PATH.into(), b"{\"routes\": 7}".to_vec());
        let dir = installed(&assemble(files, &TWO, spec()));
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().load_world().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { asset, .. } if asset == WORLD_ASSET_PATH), "{err}");
    }

    #[test]
    fn a_manifest_that_omits_an_asset_or_lies_about_authoring_is_invalid() {
        let mut pack = tiny_pack();
        pack.manifest.assets.retain(|a| a.path != WORLD_ASSET_PATH);
        pack.files.insert(MANIFEST_FILE.into(), pretty(&pack.manifest));
        let dir = installed(&pack);
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().verify().unwrap_err();
        assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("world.json")), "{err}");

        let mut pack = tiny_pack();
        pack.manifest.geo_source = Some(GeoSource {
            west_e7: 0,
            south_e7: 0,
            east_e7: 1,
            north_e7: 1,
            origin_lon_e7: 0,
            origin_lat_e7: 0,
            elevation_source: "x".into(),
            buildings_source: "x".into(),
            retrieved: "x".into(),
            attribution: "x".into(),
        });
        pack.files.insert(MANIFEST_FILE.into(), pretty(&pack.manifest));
        let dir = installed(&pack);
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().verify().unwrap_err();
        assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("geographic")), "{err}");
    }

    #[test]
    fn an_unsafe_asset_path_in_the_manifest_is_refused() {
        let mut pack = tiny_pack();
        pack.manifest.assets.push(AssetEntry { path: "../escape".into(), bytes: 0, sha256: String::new() });
        pack.manifest.content_hash = content_hash(&pack.manifest.assets);
        pack.files.insert(MANIFEST_FILE.into(), pretty(&pack.manifest));
        let dir = installed(&pack);
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().verify().unwrap_err();
        assert!(matches!(err, PackError::UnsafePath { .. }), "{err}");
    }

    #[test]
    fn listing_is_sorted_by_id_includes_broken_packs_and_ignores_files_and_hidden_dirs() {
        let root = tempfile::tempdir().unwrap();
        write_pack(&root.path().join("tiny"), &tiny_pack()).unwrap();
        std::fs::create_dir_all(root.path().join("aaa-broken")).unwrap(); // no manifest
        std::fs::create_dir_all(root.path().join(".hidden")).unwrap();
        std::fs::write(root.path().join("notes.txt"), b"not a pack").unwrap();
        let listing = list_exercises(root.path());
        assert_eq!(listing.len(), 2);
        let err = listing[0].as_ref().unwrap_err();
        assert!(matches!(err, PackError::ManifestMissing { pack, .. } if pack.pack_id == "aaa-broken"), "{err}");
        let ok = listing[1].as_ref().unwrap();
        assert_eq!((ok.exercise_id.as_str(), ok.title.as_str(), ok.kind), ("tiny", "Tiny", ExerciseKind::Authored));
        assert_eq!(ok.root, root.path().join("tiny"));
        assert!(list_exercises(&root.path().join("nope")).is_empty());
    }
}

#[cfg(test)]
mod dir_source_tests {
    use super::*;

    /// `DirSource` must never let the platform alias one name to another file:
    /// `WORLD.JSON` opens `world.json` on Windows, which would let a manifest
    /// verify there and fail on Linux.
    #[test]
    fn a_name_that_differs_only_by_case_is_not_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("world.json"), b"{}").unwrap();
        let src = DirSource { root: dir.path().to_path_buf() };
        assert_eq!(src.read("world.json").unwrap(), Some(b"{}".to_vec()));
        assert_eq!(src.read("WORLD.JSON").unwrap(), None);
        assert_eq!(src.read("World.Json").unwrap(), None);
        assert_eq!(src.read("missing.json").unwrap(), None);
        assert!(src.read("../x").is_err());
        assert!(src.read("nul").is_err());
    }
}
