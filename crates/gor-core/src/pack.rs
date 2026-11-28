//! Pack manifests and integrity checking.
//!
//! There are two independent pack types with independent loaders:
//!
//! * an **atlas pack** (`pack_type = "atlas"`): projection, bounds,
//!   attribution, acquisition/version and the hashes of its assets;
//! * an **exercise pack** (`pack_type = "exercise"`): chunked terrain, world
//!   content and a stable ID. An authored exercise contains **no** geographic
//!   transformation.
//!
//! Both list every asset with its size and SHA-256, and a `content_hash` over
//! that list. Verification never modifies the pack; every failure names the
//! asset and the remedy.

use crate::canon::sha256_hex;
use serde::{Deserialize, Serialize};
use std::fmt;

/// One file of a pack.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AssetEntry {
    /// Path relative to the pack root, `/`-separated, no `..`.
    pub path: String,
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
}

/// The content hash of a pack: SHA-256 over lines `"<sha256>  <path>\n"`
/// (two spaces, like `sha256sum`), assets sorted by path.
pub fn content_hash(assets: &[AssetEntry]) -> String {
    let mut sorted: Vec<&AssetEntry> = assets.iter().collect();
    sorted.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut text = String::new();
    for a in sorted {
        text.push_str(&a.sha256);
        text.push_str("  ");
        text.push_str(&a.path);
        text.push('\n');
    }
    sha256_hex(text.as_bytes())
}

/// Whether an asset path is safe to join onto a pack root.
pub fn is_safe_relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Which pack a problem was found in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackLabel {
    pub pack_type: String,
    pub pack_id: String,
    pub root: String,
}

impl fmt::Display for PackLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} pack '{}' at {}", self.pack_type, self.pack_id, self.root)
    }
}

/// A pack problem: what failed, where, and what the user can do about it.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum PackError {
    #[error("{pack}: manifest.json is missing. Remedy: {remedy}")]
    ManifestMissing { pack: PackLabel, remedy: String },
    #[error("{pack}: manifest.json is unreadable: {detail}. Remedy: {remedy}")]
    ManifestInvalid { pack: PackLabel, detail: String, remedy: String },
    #[error("{pack}: schema version {found} is not supported (this build reads {supported}). Remedy: {remedy}")]
    UnsupportedSchema { pack: PackLabel, found: u32, supported: String, remedy: String },
    #[error("{pack}: expected a pack of type '{expected}' but found '{found}'. Remedy: {remedy}")]
    WrongPackType { pack: PackLabel, expected: String, found: String, remedy: String },
    #[error("{pack}: asset '{asset}' is missing. Remedy: {remedy}")]
    MissingAsset { pack: PackLabel, asset: String, remedy: String },
    #[error("{pack}: asset '{asset}' is corrupt ({detail}). Remedy: {remedy}")]
    CorruptAsset { pack: PackLabel, asset: String, detail: String, remedy: String },
    #[error("{pack}: asset path '{asset}' is not allowed. Remedy: {remedy}")]
    UnsafePath { pack: PackLabel, asset: String, remedy: String },
    #[error("{pack}: content hash mismatch (manifest says {expected}, assets give {actual}). Remedy: {remedy}")]
    ContentHashMismatch { pack: PackLabel, expected: String, actual: String, remedy: String },
    #[error("{pack}: {detail}. Remedy: {remedy}")]
    Invalid { pack: PackLabel, detail: String, remedy: String },
}

impl PackError {
    /// The asset this error is about, if it is about one asset.
    pub fn asset(&self) -> Option<&str> {
        match self {
            PackError::MissingAsset { asset, .. }
            | PackError::CorruptAsset { asset, .. }
            | PackError::UnsafePath { asset, .. } => Some(asset),
            _ => None,
        }
    }
    /// The suggested remedy.
    pub fn remedy(&self) -> &str {
        match self {
            PackError::ManifestMissing { remedy, .. }
            | PackError::ManifestInvalid { remedy, .. }
            | PackError::UnsupportedSchema { remedy, .. }
            | PackError::WrongPackType { remedy, .. }
            | PackError::MissingAsset { remedy, .. }
            | PackError::CorruptAsset { remedy, .. }
            | PackError::UnsafePath { remedy, .. }
            | PackError::ContentHashMismatch { remedy, .. }
            | PackError::Invalid { remedy, .. } => remedy,
        }
    }
}

/// Standard remedy text for a damaged installed pack.
pub fn reinstall_remedy(pack_dir_hint: &str) -> String {
    format!(
        "restore the pack from the release archive or a clean checkout ({pack_dir_hint}); \
         the installed copy was not modified"
    )
}

/// Read-only access to the files of a pack, so verification works the same
/// for a directory on disk, a bundle, or an in-memory test fixture.
pub trait PackSource {
    /// Human-readable location, for error messages.
    fn describe(&self) -> String;
    /// Read one file by relative path. `Ok(None)` if it does not exist.
    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>>;
}

/// Check every listed asset exists with the right size and hash, and that the
/// content hash matches. Reads every file once; never writes.
///
/// Returns the first problem found, in path order, so the message is
/// deterministic.
pub fn verify_assets(
    source: &dyn PackSource,
    pack: &PackLabel,
    assets: &[AssetEntry],
    expected_content_hash: &str,
    remedy: &str,
) -> Result<(), PackError> {
    let mut sorted: Vec<&AssetEntry> = assets.iter().collect();
    sorted.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    for a in sorted {
        if !is_safe_relative_path(&a.path) {
            return Err(PackError::UnsafePath { pack: pack.clone(), asset: a.path.clone(), remedy: remedy.into() });
        }
        let bytes = source
            .read(&a.path)
            .map_err(|e| PackError::CorruptAsset {
                pack: pack.clone(),
                asset: a.path.clone(),
                detail: format!("cannot be read: {e}"),
                remedy: remedy.into(),
            })?
            .ok_or_else(|| PackError::MissingAsset { pack: pack.clone(), asset: a.path.clone(), remedy: remedy.into() })?;
        if bytes.len() as u64 != a.bytes {
            return Err(PackError::CorruptAsset {
                pack: pack.clone(),
                asset: a.path.clone(),
                detail: format!("size is {} bytes, expected {}", bytes.len(), a.bytes),
                remedy: remedy.into(),
            });
        }
        let actual = sha256_hex(&bytes);
        if actual != a.sha256 {
            return Err(PackError::CorruptAsset {
                pack: pack.clone(),
                asset: a.path.clone(),
                detail: format!("SHA-256 is {actual}, expected {}", a.sha256),
                remedy: remedy.into(),
            });
        }
    }
    let actual = content_hash(assets);
    if actual != expected_content_hash {
        return Err(PackError::ContentHashMismatch {
            pack: pack.clone(),
            expected: expected_content_hash.into(),
            actual,
            remedy: remedy.into(),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Exercise pack manifest
// ---------------------------------------------------------------------------

/// Exercise pack schema versions this build reads.
pub const EXERCISE_SCHEMA_VERSION: u32 = 1;

/// `manifest.json` of an exercise pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExerciseManifest {
    pub schema_version: u32,
    /// Always `"exercise"`.
    pub pack_type: String,
    pub exercise_id: crate::ids::ExerciseId,
    pub pack_version: String,
    pub title: String,
    pub kind: crate::world::ExerciseKind,
    /// One-paragraph statement shown on the exercise screen.
    pub description: String,
    /// Coordinate frame statement, e.g. "local metres: x east, y north, z up; no geographic transformation".
    pub frame: String,
    pub chunk_spec: crate::terrain::ChunkSpec,
    /// Every terrain chunk in the pack, ascending.
    pub chunks: Vec<crate::terrain::ChunkIx>,
    /// Coordinate precision statement.
    pub coordinate_precision_mm: i64,
    /// Route-length tolerance against the analytic definition.
    pub route_length_tolerance_um: i64,
    /// Generator and its version, for authored packs.
    pub generator: String,
    /// For real-terrain packs only: where the data came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geo_source: Option<GeoSource>,
    pub assets: Vec<AssetEntry>,
    pub content_hash: String,
}

/// Provenance of a real-terrain exercise pack (absent for authored packs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoSource {
    /// Area covered, in 1e-7 degree units (integers keep the manifest canonical).
    pub west_e7: i64,
    pub south_e7: i64,
    pub east_e7: i64,
    pub north_e7: i64,
    /// Local origin (south-west corner) in the same units.
    pub origin_lon_e7: i64,
    pub origin_lat_e7: i64,
    pub elevation_source: String,
    pub buildings_source: String,
    pub retrieved: String,
    pub attribution: String,
}

/// File name of the terrain chunk `c` inside an exercise pack.
pub fn chunk_asset_path(c: crate::terrain::ChunkIx) -> String {
    format!("terrain/{}.i16le", c.file_stem())
}

/// File name of the world content inside an exercise pack.
pub const WORLD_ASSET_PATH: &str = "world.json";

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct MemPack(BTreeMap<String, Vec<u8>>);
    impl PackSource for MemPack {
        fn describe(&self) -> String {
            "memory".into()
        }
        fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
            Ok(self.0.get(path).cloned())
        }
    }

    fn label() -> PackLabel {
        PackLabel { pack_type: "exercise".into(), pack_id: "t".into(), root: "memory".into() }
    }

    fn entry(path: &str, bytes: &[u8]) -> AssetEntry {
        AssetEntry { path: path.into(), bytes: bytes.len() as u64, sha256: sha256_hex(bytes) }
    }

    fn pack() -> (MemPack, Vec<AssetEntry>, String) {
        let files: BTreeMap<String, Vec<u8>> =
            [("world.json".to_string(), b"{}".to_vec()), ("terrain/c+0000_+0000.i16le".to_string(), vec![1, 0, 2, 0])].into();
        let assets: Vec<AssetEntry> = files.iter().map(|(p, b)| entry(p, b)).collect();
        let hash = content_hash(&assets);
        (MemPack(files), assets, hash)
    }

    #[test]
    fn content_hash_is_sha256sum_style_and_order_independent() {
        let a = entry("b.bin", b"x");
        let b = entry("a.bin", b"y");
        let expected = sha256_hex(format!("{}  a.bin\n{}  b.bin\n", b.sha256, a.sha256).as_bytes());
        assert_eq!(content_hash(&[a.clone(), b.clone()]), expected);
        assert_eq!(content_hash(&[b, a]), expected);
    }

    #[test]
    fn a_good_pack_verifies() {
        let (src, assets, hash) = pack();
        verify_assets(&src, &label(), &assets, &hash, "reinstall").unwrap();
    }

    #[test]
    fn a_missing_asset_is_named_with_the_remedy() {
        let (mut src, assets, hash) = pack();
        src.0.remove("terrain/c+0000_+0000.i16le");
        let err = verify_assets(&src, &label(), &assets, &hash, "reinstall from the release").unwrap_err();
        assert_eq!(err.asset(), Some("terrain/c+0000_+0000.i16le"));
        assert_eq!(err.remedy(), "reinstall from the release");
        assert!(err.to_string().contains("is missing"), "{err}");
    }

    #[test]
    fn a_changed_byte_is_reported_as_corrupt() {
        let (mut src, assets, hash) = pack();
        src.0.get_mut("world.json").unwrap()[0] = b'[';
        let err = verify_assets(&src, &label(), &assets, &hash, "r").unwrap_err();
        assert!(matches!(err, PackError::CorruptAsset { ref asset, ref detail, .. } if asset == "world.json" && detail.contains("SHA-256")));
        let (mut src, assets, hash) = pack();
        src.0.get_mut("world.json").unwrap().push(b' ');
        let err = verify_assets(&src, &label(), &assets, &hash, "r").unwrap_err();
        assert!(matches!(err, PackError::CorruptAsset { ref detail, .. } if detail.contains("size")));
    }

    #[test]
    fn a_tampered_manifest_list_fails_the_content_hash() {
        let (src, mut assets, hash) = pack();
        assets.pop();
        let err = verify_assets(&src, &label(), &assets, &hash, "r").unwrap_err();
        assert!(matches!(err, PackError::ContentHashMismatch { .. }));
    }

    #[test]
    fn unsafe_paths_are_refused() {
        for bad in ["../x", "/etc/passwd", "a/../b", "C:/x", "a\\b", "", "a//b", "./a"] {
            assert!(!is_safe_relative_path(bad), "{bad}");
        }
        for ok in ["world.json", "terrain/c+0000_+0000.i16le", "a/b/c.bin"] {
            assert!(is_safe_relative_path(ok), "{ok}");
        }
        let (src, mut assets, _) = pack();
        assets.push(AssetEntry { path: "../escape".into(), bytes: 0, sha256: String::new() });
        let hash = content_hash(&assets);
        let err = verify_assets(&src, &label(), &assets, &hash, "r").unwrap_err();
        assert!(matches!(err, PackError::UnsafePath { .. }));
    }

    #[test]
    fn chunk_asset_paths() {
        assert_eq!(chunk_asset_path(crate::terrain::ChunkIx::new(3, -1)), "terrain/c+0003_-0001.i16le");
    }
}
