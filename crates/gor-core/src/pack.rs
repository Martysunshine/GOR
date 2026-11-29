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
///
/// The text is unambiguous only for paths accepted by [`is_safe_relative_path`]
/// (no newline or other control character can occur in a path), which
/// [`verify_assets`] enforces before it compares this hash.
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

/// Whether `name` (one path component or an ID) is a Windows reserved device
/// name: `CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9` (also the
/// superscript-digit forms and `CONIN$` / `CONOUT$`), case-insensitively, with
/// or without an extension (`nul.txt` is still the NUL device).
pub fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ').to_lowercase();
    match stem.as_str() {
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" => true,
        _ => {
            let mut chars = stem.chars();
            let head: String = chars.by_ref().take(3).collect();
            matches!(head.as_str(), "com" | "lpt")
                && matches!(chars.next(), Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'))
                && chars.next().is_none()
        }
    }
}

/// Whether an asset path is safe to join onto a pack root on **every**
/// platform. It must be non-empty and `/`-separated, with no empty, `.` or `..`
/// component, and no control character (including newline, tab and NUL) or any
/// of `\ : < > " | ? *`. A component must also not end in `.` or a space and
/// must not be a reserved device name (see [`is_reserved_device_name`]),
/// because on Windows those names alias other files or devices.
pub fn is_safe_relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !is_reserved_device_name(part)
        })
}

/// The first pair of paths, in the order given, that name the same file on a
/// case-insensitive file system (equal after lower-casing; includes exact
/// duplicates). Windows and macOS would otherwise let one file satisfy two
/// entries, or let two entries overwrite each other.
pub fn find_case_collision<'a>(paths: impl IntoIterator<Item = &'a str>) -> Option<(&'a str, &'a str)> {
    let mut seen: std::collections::BTreeMap<String, &'a str> = std::collections::BTreeMap::new();
    for p in paths {
        if let Some(first) = seen.insert(p.to_lowercase(), p) {
            return Some((first, p));
        }
    }
    None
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
    if let Some((first, second)) = find_case_collision(sorted.iter().map(|a| a.path.as_str())) {
        return Err(PackError::Invalid {
            pack: pack.clone(),
            detail: format!("assets '{first}' and '{second}' differ only by letter case (or are listed twice)"),
            remedy: remedy.into(),
        });
    }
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

/// File name of the optional map layers of an exercise pack
/// ([`crate::layers::MapLayers`], canonical JSON). Packs without it have no
/// layers.
pub const LAYERS_ASSET_PATH: &str = "layers.json";

/// File name of the optional satellite image of an exercise pack: an 8-bit RGB
/// PNG, north row first ([`crate::imagery::Imagery`]). It comes with
/// [`IMAGERY_JSON_ASSET_PATH`]; a pack lists both or neither.
pub const IMAGERY_PNG_ASSET_PATH: &str = "imagery.png";

/// File name of the description of the satellite image (bounds, size and
/// provenance: [`crate::imagery::ImageryInfo`], canonical JSON).
pub const IMAGERY_JSON_ASSET_PATH: &str = "imagery.json";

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
    fn windows_aliases_and_control_characters_are_unsafe_paths() {
        let bad = [
            "con", "CON.txt", "nul", "NUL.txt", "aux.json", "prn", "com1", "COM9.bin", "lpt1.bin", "LPT9", "a/con/b",
            "terrain/nul.i16le", "com\u{b9}", "conin$", "a.", "a /b", "a/b.", "a/b ", "a\nb", "a\tb", "a\0b", "a\rb",
            "a\u{7f}b", "terrain/..", "a/./b", "a//b", "//server/share", "C:foo", "a:b", "a:b:$DATA", "a/b/", "...",
            "a/.../b", "a<b", "a>b", "a|b", "a?b", "a*b", "a\"b", "a\\b", "", "/", " ", ".", "..",
        ];
        for b in bad {
            assert!(!is_safe_relative_path(b), "{b:?} must be unsafe");
        }
        for ok in [
            "world.json", "ATTRIBUTION.md", "terrain/c+0000_+0000.i16le", "terrain/c-0003_-0001.i16le", "a/b/c.bin",
            "console.txt", "com10.bin", "com.txt", "lpt.txt", "nullable", "a b", "x.con", "relief_60s.i16le.bin",
        ] {
            assert!(is_safe_relative_path(ok), "{ok:?} must be safe");
        }
        assert!(is_reserved_device_name("Nul.TXT") && is_reserved_device_name("com5") && !is_reserved_device_name("com0"));
    }

    #[test]
    fn a_path_with_a_newline_cannot_forge_another_asset_list() {
        // "a\n<sha of b>  b" hashes like the two honest entries "a" and "b" ...
        let (d1, d2) = (b"one".as_slice(), b"two".as_slice());
        let (s1, s2) = (sha256_hex(d1), sha256_hex(d2));
        let honest = vec![entry("a", d1), entry("b", d2)];
        let forged = vec![AssetEntry { path: format!("a\n{s2}  b"), bytes: d1.len() as u64, sha256: s1 }];
        assert_eq!(content_hash(&honest), content_hash(&forged), "the text form is ambiguous for such paths");
        // ... which is why such a path is not a legal asset path, and verification refuses it
        // before the hash is ever compared.
        assert!(!is_safe_relative_path(&forged[0].path));
        let (src, _, _) = pack();
        let err = verify_assets(&src, &label(), &forged, &content_hash(&honest), "r").unwrap_err();
        assert!(matches!(err, PackError::UnsafePath { .. }), "{err:?}");
    }

    #[test]
    fn paths_that_differ_only_by_case_are_rejected() {
        let (src, mut assets, _) = pack();
        assets.push(entry("WORLD.JSON", b"{}"));
        let hash = content_hash(&assets);
        let err = verify_assets(&src, &label(), &assets, &hash, "r").unwrap_err();
        assert!(
            matches!(&err, PackError::Invalid { detail, .. } if detail.contains("WORLD.JSON") && detail.contains("world.json")),
            "{err:?}"
        );
        // A path listed twice is the same collision.
        let (src, mut assets, _) = pack();
        assets.push(assets[0].clone());
        let hash = content_hash(&assets);
        assert!(matches!(verify_assets(&src, &label(), &assets, &hash, "r"), Err(PackError::Invalid { .. })));
        assert_eq!(find_case_collision(["a/b", "a/c", "A/B"]), Some(("a/b", "A/B")));
        assert_eq!(find_case_collision(["a/b", "a/c"]), None);
    }

    #[test]
    fn chunk_asset_paths() {
        assert_eq!(chunk_asset_path(crate::terrain::ChunkIx::new(3, -1)), "terrain/c+0003_-0001.i16le");
    }
}
