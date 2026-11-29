//! Opening, verifying and listing exercise packs, and writing generated ones.
//!
//! An installed pack is **immutable**: nothing in this file writes to a pack
//! except [`write_pack`], which only the generator binary calls. Every failure
//! is a [`PackError`] that names the pack, the asset and the remedy.

use gor_core::geom::RectMm;
use gor_core::ids::ExerciseId;
use gor_core::imagery::{Imagery, ImageryInfo};
use gor_core::layers::MapLayers;
use gor_core::pack::{
    EXERCISE_SCHEMA_VERSION, ExerciseManifest, IMAGERY_JSON_ASSET_PATH, IMAGERY_PNG_ASSET_PATH, LAYERS_ASSET_PATH,
    PackError, PackLabel, PackSource, WORLD_ASSET_PATH, chunk_asset_path, is_safe_relative_path, reinstall_remedy,
    verify_assets,
};
use gor_core::terrain::{Chunk, Terrain};
use gor_core::world::{ExerciseKind, ExerciseRef, World, WorldData};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
        match (by_path.contains_key(IMAGERY_PNG_ASSET_PATH), by_path.contains_key(IMAGERY_JSON_ASSET_PATH)) {
            (true, false) => {
                return Err(self.invalid(format!(
                    "manifest.json: '{IMAGERY_PNG_ASSET_PATH}' is listed without '{IMAGERY_JSON_ASSET_PATH}' (a pack has both or neither)"
                )));
            }
            (false, true) => {
                return Err(self.invalid(format!(
                    "manifest.json: '{IMAGERY_JSON_ASSET_PATH}' is listed without '{IMAGERY_PNG_ASSET_PATH}' (a pack has both or neither)"
                )));
            }
            _ => {}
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

    /// Whether the manifest lists map layers (`layers.json`).
    pub fn has_layers(&self) -> bool {
        self.manifest.assets.iter().any(|a| a.path == LAYERS_ASSET_PATH)
    }

    /// Whether the manifest lists satellite imagery (`imagery.png` and `imagery.json`; a valid pack has both or
    /// neither, see [`ExercisePack::verify`]).
    pub fn has_imagery(&self) -> bool {
        self.manifest.assets.iter().any(|a| a.path == IMAGERY_PNG_ASSET_PATH)
            && self.manifest.assets.iter().any(|a| a.path == IMAGERY_JSON_ASSET_PATH)
    }

    /// Parse and check `imagery.json`, then decode `imagery.png` (8-bit RGB, exactly the size the JSON states).
    fn parse_imagery(&self, json: &[u8], png_bytes: &[u8], terrain: RectMm) -> Result<Imagery, PackError> {
        let info: ImageryInfo = serde_json::from_slice(json)
            .map_err(|e| self.corrupt(IMAGERY_JSON_ASSET_PATH, format!("cannot be parsed: {e}")))?;
        info.validate(terrain).map_err(|e| self.corrupt(IMAGERY_JSON_ASSET_PATH, e.to_string()))?;
        let corrupt_png = |detail: String| self.corrupt(IMAGERY_PNG_ASSET_PATH, detail);
        let mut reader = png::Decoder::new(std::io::Cursor::new(png_bytes))
            .read_info()
            .map_err(|e| corrupt_png(format!("is not a readable PNG: {e}")))?;
        let (w, h, color, depth) = {
            let i = reader.info();
            (i.width, i.height, i.color_type, i.bit_depth)
        };
        if (w, h) != (info.width_px, info.height_px) {
            return Err(corrupt_png(format!(
                "is {w} x {h} pixels but '{IMAGERY_JSON_ASSET_PATH}' says {} x {}",
                info.width_px, info.height_px
            )));
        }
        if color != png::ColorType::Rgb || depth != png::BitDepth::Eight {
            return Err(corrupt_png(format!("is {color:?} at {depth:?} bits; an 8-bit RGB image is required")));
        }
        let mut rgb = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut rgb).map_err(|e| corrupt_png(format!("cannot be decoded: {e}")))?;
        rgb.truncate(frame.buffer_size());
        let imagery = Imagery::from_info(info, rgb);
        imagery.validate(terrain).map_err(|e| corrupt_png(e.to_string()))?;
        Ok(imagery)
    }

    /// Verify, then build the baseline [`World`]: revision `None`, base hash =
    /// the pack's content hash. Every file is read once and the bytes parsed
    /// are the bytes verified. When the manifest lists `layers.json`, the map
    /// layers are parsed, checked against the terrain bounds and attached as
    /// [`World::layers`]; otherwise the world has no layers. Likewise, when it lists `imagery.png` and
    /// `imagery.json`, the image is decoded, checked against the description and the terrain bounds and attached
    /// as [`World::imagery`]; otherwise that is `None`.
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
        let layers = if self.has_layers() {
            let bytes = files.remove(LAYERS_ASSET_PATH).ok_or_else(|| self.missing(LAYERS_ASSET_PATH))?;
            let layers: MapLayers = serde_json::from_slice(&bytes)
                .map_err(|e| self.corrupt(LAYERS_ASSET_PATH, format!("cannot be parsed: {e}")))?;
            let Some(bounds) = terrain.bounds() else {
                return Err(self.invalid(format!("manifest.json: '{LAYERS_ASSET_PATH}' is listed but the pack has no terrain")));
            };
            layers.validate(bounds).map_err(|e| self.corrupt(LAYERS_ASSET_PATH, e.to_string()))?;
            Some(layers)
        } else {
            None
        };
        let imagery = if self.has_imagery() {
            let json = files.remove(IMAGERY_JSON_ASSET_PATH).ok_or_else(|| self.missing(IMAGERY_JSON_ASSET_PATH))?;
            let png_bytes = files.remove(IMAGERY_PNG_ASSET_PATH).ok_or_else(|| self.missing(IMAGERY_PNG_ASSET_PATH))?;
            let Some(bounds) = terrain.bounds() else {
                return Err(self.invalid(format!("manifest.json: '{IMAGERY_PNG_ASSET_PATH}' is listed but the pack has no terrain")));
            };
            Some(self.parse_imagery(&json, &png_bytes, bounds)?)
        } else {
            None
        };

        let mut world = World::from_parts(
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
        .map_err(|e| self.invalid(format!("world.json: {e}")))?;
        if let Some(layers) = layers {
            world.layers = Arc::new(layers);
        }
        world.imagery = imagery.map(Arc::new);
        Ok(world)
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

    fn tiny_layers() -> MapLayers {
        use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass};
        // The tiny terrain covers x 0..128 m, y 0..64 m.
        MapLayers {
            areas: vec![LayerArea {
                id: "r7".into(),
                class: AreaClass::Park,
                name: "Little park".into(),
                outer: vec![PointMm::from_m(0, 0), PointMm::from_m(40, 0), PointMm::from_m(40, 30), PointMm::from_m(0, 30)],
                holes: vec![vec![PointMm::from_m(10, 10), PointMm::from_m(20, 10), PointMm::from_m(20, 20)]],
            }],
            lines: vec![LayerLine {
                id: "w5".into(),
                class: LineClass::Residential,
                name: String::new(),
                points: vec![PointMm::from_m(0, 40), PointMm::from_m(128, 40)],
                width_mm: 7_000,
            }],
            trees: vec![PointMm::from_m(64, 64)],
        }
    }

    fn files_with_layers(layers_bytes: Vec<u8>) -> BTreeMap<String, Vec<u8>> {
        let mut files = tiny_files(&TWO, &world_data());
        files.insert(LAYERS_ASSET_PATH.into(), layers_bytes);
        files
    }

    #[test]
    fn layers_json_is_verified_parsed_and_attached_outside_the_world_data() {
        let layers = tiny_layers();
        let bytes = gor_core::canon::to_canonical_bytes(&layers).unwrap();
        let with = assemble(files_with_layers(bytes), &TWO, spec());
        let dir = installed(&with);
        let pack = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        assert!(pack.has_layers());
        pack.verify().unwrap();
        let world = pack.load_world().unwrap();
        assert_eq!(*world.layers, layers);

        // The same pack without layers: the same world content and no layers.
        let plain_dir = installed(&tiny_pack());
        let plain_pack = ExercisePack::open(&plain_dir.path().join("tiny")).unwrap();
        assert!(!plain_pack.has_layers());
        let plain = plain_pack.load_world().unwrap();
        assert!(plain.layers.is_empty());
        assert_eq!(plain.to_data(), world.to_data());
        // Only the base hash (the pack content hash, which covers layers.json) differs.
        let mut rebased = plain.clone();
        rebased.exercise.base_hash = world.exercise.base_hash.clone();
        assert_eq!(rebased.state_hash(), world.state_hash(), "layers are not hashed as state");
    }

    #[test]
    fn a_missing_corrupt_or_out_of_bounds_layers_file_names_the_asset_and_the_remedy() {
        let good = gor_core::canon::to_canonical_bytes(&tiny_layers()).unwrap();

        // Listed in the manifest but not on disk.
        let pack = assemble(files_with_layers(good.clone()), &TWO, spec());
        let dir = installed(&pack);
        let root = dir.path().join("tiny");
        std::fs::remove_file(root.join(LAYERS_ASSET_PATH)).unwrap();
        let err = ExercisePack::open(&root).unwrap().load_world().unwrap_err();
        assert!(matches!(&err, PackError::MissingAsset { asset, .. } if asset == LAYERS_ASSET_PATH), "{err}");
        assert_eq!(err.remedy(), pack_remedy("tiny"));

        // Changed after the manifest was written: the hash check names it.
        let dir = installed(&pack);
        let root = dir.path().join("tiny");
        let mut changed = good.clone();
        changed[good.len() / 2] ^= 0x01;
        std::fs::write(root.join(LAYERS_ASSET_PATH), &changed).unwrap();
        let err = ExercisePack::open(&root).unwrap().verify().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == LAYERS_ASSET_PATH && detail.contains("SHA-256")), "{err}");

        // Consistent hashes but not valid layers JSON.
        let dir = installed(&assemble(files_with_layers(b"{\"areas\": 7}".to_vec()), &TWO, spec()));
        let pack = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        pack.verify().unwrap();
        let err = pack.load_world().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == LAYERS_ASSET_PATH && detail.contains("cannot be parsed")), "{err}");
        assert!(err.to_string().contains("Remedy: restore the pack"), "{err}");

        // Valid JSON, but a line leaves the terrain: the item is named.
        let mut off = tiny_layers();
        off.lines[0].points[1] = PointMm::from_m(129, 40);
        let dir = installed(&assemble(files_with_layers(gor_core::canon::to_canonical_bytes(&off).unwrap()), &TWO, spec()));
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().load_world().unwrap_err();
        assert!(
            matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == LAYERS_ASSET_PATH && detail.contains("line 'w5'") && detail.contains("outside the terrain")),
            "{err}"
        );

        // A ring with too few points is named too.
        let mut short = tiny_layers();
        short.areas[0].holes[0].truncate(2);
        let dir = installed(&assemble(files_with_layers(gor_core::canon::to_canonical_bytes(&short).unwrap()), &TWO, spec()));
        let err = ExercisePack::open(&dir.path().join("tiny")).unwrap().load_world().unwrap_err();
        assert!(matches!(&err, PackError::CorruptAsset { detail, .. } if detail.contains("area 'r7'") && detail.contains("hole 0")), "{err}");

        // A layers file that is present on disk but not listed is ignored (it is not part of the pack).
        let dir = installed(&tiny_pack());
        let root = dir.path().join("tiny");
        std::fs::write(root.join(LAYERS_ASSET_PATH), b"not even json").unwrap();
        assert!(ExercisePack::open(&root).unwrap().load_world().unwrap().layers.is_empty());
    }

    fn tiny_imagery_info(w: u32, h: u32) -> ImageryInfo {
        use gor_core::imagery::ImageryMeta;
        // The tiny terrain covers x 0..128 m, y 0..64 m.
        ImageryInfo {
            bounds: RectMm { min: PointMm::new(0, 0), max: PointMm::from_m(128, 64) },
            width_px: w,
            height_px: h,
            meta: ImageryMeta {
                source: "Sentinel-2 L2A true colour (TCI, 10 m)".into(),
                scene_id: "S2A_36UYA_20250704_0_L2A".into(),
                acquired: "2025-07-04".into(),
                cloud_cover_pct: 1,
                gsd_mm: 8_000,
            },
        }
    }

    fn encode_png(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            let mut wr = enc.write_header().unwrap();
            wr.write_image_data(data).unwrap();
        }
        out
    }

    /// 16 x 8 px over the tiny terrain (8 m pixels): pixel (col, row) = (16 * col, 32 * row, 200).
    fn tiny_rgb() -> Vec<u8> {
        let mut rgb = Vec::new();
        for row in 0..8u8 {
            for col in 0..16u8 {
                rgb.extend_from_slice(&[16 * col, 32 * row, 200]);
            }
        }
        rgb
    }

    fn files_with_imagery(info: &ImageryInfo, png_bytes: Vec<u8>) -> BTreeMap<String, Vec<u8>> {
        let mut files = tiny_files(&TWO, &world_data());
        files.insert(IMAGERY_JSON_ASSET_PATH.into(), gor_core::canon::to_canonical_bytes(info).unwrap());
        files.insert(IMAGERY_PNG_ASSET_PATH.into(), png_bytes);
        files
    }

    #[test]
    fn imagery_is_verified_decoded_and_attached_outside_the_world_data() {
        let info = tiny_imagery_info(16, 8);
        let png_bytes = encode_png(16, 8, png::ColorType::Rgb, &tiny_rgb());
        let dir = installed(&assemble(files_with_imagery(&info, png_bytes), &TWO, spec()));
        let pack = ExercisePack::open(&dir.path().join("tiny")).unwrap();
        assert!(pack.has_imagery() && !pack.has_layers());
        pack.verify().unwrap();
        let world = pack.load_world().unwrap();
        let im = world.imagery.as_deref().expect("imagery attached");
        assert_eq!(im.info(), info);
        assert_eq!(im.rgb, tiny_rgb());
        // North row first: the pixel at the north-west corner is (0, 0); the south-east one is (15, 7).
        assert_eq!(im.pixel_at(PointMm::from_m(1, 63)), Some((0, 0)));
        assert_eq!(im.rgb_at(15, 7), Some([240, 224, 200]));
        assert_eq!(im.pixel_center_mm(15, 7), Some(PointMm::new(124_000, 4_000)));

        // The same pack without imagery: the same world content and no image; only the base hash differs.
        let plain = ExercisePack::open(&installed(&tiny_pack()).path().join("tiny")).unwrap().load_world().unwrap();
        assert!(plain.imagery.is_none() && !ExercisePack::open(&installed(&tiny_pack()).path().join("tiny")).unwrap().has_imagery());
        assert_eq!(plain.to_data(), world.to_data());
        let mut rebased = plain.clone();
        rebased.exercise.base_hash = world.exercise.base_hash.clone();
        assert_eq!(rebased.state_hash(), world.state_hash(), "imagery is not hashed as state");
    }

    #[test]
    fn broken_imagery_names_the_asset_and_the_remedy() {
        let info = tiny_imagery_info(16, 8);
        let good_png = encode_png(16, 8, png::ColorType::Rgb, &tiny_rgb());
        let load_err = |files: BTreeMap<String, Vec<u8>>| {
            let dir = installed(&assemble(files, &TWO, spec()));
            ExercisePack::open(&dir.path().join("tiny")).unwrap().load_world().unwrap_err()
        };

        // Only one of the two files listed.
        let mut files = files_with_imagery(&info, good_png.clone());
        files.remove(IMAGERY_JSON_ASSET_PATH);
        let err = load_err(files);
        assert!(matches!(&err, PackError::Invalid { detail, .. } if detail.contains("'imagery.png' is listed without 'imagery.json'")), "{err}");
        let mut files = files_with_imagery(&info, good_png.clone());
        files.remove(IMAGERY_PNG_ASSET_PATH);
        assert!(matches!(load_err(files), PackError::Invalid { .. }));

        // Listed but deleted from disk.
        let dir = installed(&assemble(files_with_imagery(&info, good_png.clone()), &TWO, spec()));
        let root = dir.path().join("tiny");
        std::fs::remove_file(root.join(IMAGERY_PNG_ASSET_PATH)).unwrap();
        let err = ExercisePack::open(&root).unwrap().load_world().unwrap_err();
        assert!(matches!(&err, PackError::MissingAsset { asset, .. } if asset == IMAGERY_PNG_ASSET_PATH), "{err}");
        assert_eq!(err.remedy(), pack_remedy("tiny"));

        // A PNG of another size than the description.
        let err = load_err(files_with_imagery(&info, encode_png(8, 8, png::ColorType::Rgb, &tiny_rgb()[..8 * 8 * 3])));
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_PNG_ASSET_PATH && detail.contains("8 x 8") && detail.contains("16 x 8")), "{err}");
        // Not RGB.
        let err = load_err(files_with_imagery(&info, encode_png(16, 8, png::ColorType::Grayscale, &[9u8; 16 * 8])));
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_PNG_ASSET_PATH && detail.contains("8-bit RGB")), "{err}");
        // Not a PNG at all.
        let err = load_err(files_with_imagery(&info, b"not a png".to_vec()));
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_PNG_ASSET_PATH && detail.contains("readable PNG")), "{err}");
        // A description that leaves the terrain, or is not JSON of the right shape.
        let mut off = info.clone();
        off.bounds.max.x_mm += 1;
        let err = load_err(files_with_imagery(&off, good_png.clone()));
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_JSON_ASSET_PATH && detail.contains("not inside the terrain")), "{err}");
        let mut files = files_with_imagery(&info, good_png.clone());
        files.insert(IMAGERY_JSON_ASSET_PATH.into(), b"{\"bounds\": 1}".to_vec());
        let err = load_err(files);
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_JSON_ASSET_PATH && detail.contains("cannot be parsed")), "{err}");
        assert!(err.to_string().contains("Remedy: restore the pack"), "{err}");
        let mut bad_date = info.clone();
        bad_date.meta.acquired = "last summer".into();
        let err = load_err(files_with_imagery(&bad_date, good_png));
        assert!(matches!(&err, PackError::CorruptAsset { asset, detail, .. } if asset == IMAGERY_JSON_ASSET_PATH && detail.contains("meta.acquired")), "{err}");

        // Files present on disk but not listed are not part of the pack.
        let dir = installed(&tiny_pack());
        let root = dir.path().join("tiny");
        std::fs::write(root.join(IMAGERY_PNG_ASSET_PATH), b"junk").unwrap();
        std::fs::write(root.join(IMAGERY_JSON_ASSET_PATH), b"junk").unwrap();
        assert!(ExercisePack::open(&root).unwrap().load_world().unwrap().imagery.is_none());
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
