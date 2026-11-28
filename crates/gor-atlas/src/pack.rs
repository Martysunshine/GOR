//! Opening an atlas pack: verify every byte, then parse.

use crate::layers::{AnyLayer, LineLayer, PointFeature, PointLayer, PolygonFeature, PolygonLayer, parse_layer};
use crate::manifest::{AtlasManifest, Geometry};
use crate::projection::{LonLat, Projection};
use crate::relief::{Relief, ReliefGeoref};
use crate::{
    ATLAS_PACK_TYPE, ATLAS_SCHEMA_VERSION, DEFAULT_PACK_DIR, LAKES_LAYER, MANIFEST_FILE, PLACES_LAYER, RIVERS_LAYER,
};
use gor_core::pack::{PackError, PackLabel, PackSource, is_safe_relative_path, reinstall_remedy, verify_assets};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Reads a pack from a directory. Never writes.
///
/// A file is returned only when its **exact** name (case included) exists in
/// the pack: a name that the platform would alias to a different file (a
/// case-insensitive match, a Windows short name, a trailing dot or space, a
/// device such as `nul`) yields an error for an unsafe path or `Ok(None)`,
/// never that other file's bytes.
#[derive(Clone, Debug)]
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    pub fn new(root: impl Into<PathBuf>) -> DirSource {
        DirSource { root: root.into() }
    }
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
        // `WORLD~1.JSO` opens `world.json`.
        if self.has_exact_name(&full, path)? { Ok(Some(bytes)) } else { Ok(None) }
    }
}

impl DirSource {
    /// Whether the canonical (real, on-disk) path of `full` is the pack root
    /// followed by exactly the components of `path`.
    fn has_exact_name(&self, full: &Path, path: &str) -> std::io::Result<bool> {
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

/// Keeps a copy of every file read, so the bytes that are parsed are exactly
/// the bytes that were verified, and each file is read from disk once.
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

/// An opened, fully verified atlas pack. Read-only.
#[derive(Clone, Debug)]
pub struct AtlasPack {
    root: PathBuf,
    manifest: AtlasManifest,
    projection: Projection,
    relief: Relief,
    countries: BTreeMap<String, PolygonLayer>,
    lakes: PolygonLayer,
    rivers: LineLayer,
    places: PointLayer,
    attribution_text: Option<String>,
}

/// Builds errors that carry the pack label and remedy.
struct Ctx {
    label: PackLabel,
    remedy: String,
}

impl Ctx {
    fn corrupt(&self, asset: &str, detail: impl Into<String>) -> PackError {
        PackError::CorruptAsset {
            pack: self.label.clone(),
            asset: asset.to_string(),
            detail: detail.into(),
            remedy: self.remedy.clone(),
        }
    }
    fn invalid(&self, detail: impl Into<String>) -> PackError {
        PackError::Invalid { pack: self.label.clone(), detail: detail.into(), remedy: self.remedy.clone() }
    }
    fn manifest_invalid(&self, detail: impl Into<String>) -> PackError {
        PackError::ManifestInvalid { pack: self.label.clone(), detail: detail.into(), remedy: self.remedy.clone() }
    }
    fn missing(&self, asset: &str) -> PackError {
        PackError::MissingAsset { pack: self.label.clone(), asset: asset.to_string(), remedy: self.remedy.clone() }
    }
}

impl AtlasPack {
    /// Open and fully verify (every asset's presence, size, SHA-256, content
    /// hash) then parse. Read-only: nothing under `root` is ever written.
    pub fn open(root: &Path) -> Result<AtlasPack, PackError> {
        let mut pack = AtlasPack::open_source(&DirSource::new(root))?;
        pack.root = root.to_path_buf();
        Ok(pack)
    }

    /// [`AtlasPack::open`] over any [`PackSource`] (a bundle, an in-memory
    /// fixture). [`AtlasPack::root`] is then the source's description.
    pub fn open_source(source: &dyn PackSource) -> Result<AtlasPack, PackError> {
        let root = source.describe();
        let dir_name = Path::new(&root).file_name().map_or_else(|| root.clone(), |n| n.to_string_lossy().into_owned());
        let mut ctx = Ctx {
            label: PackLabel { pack_type: ATLAS_PACK_TYPE.into(), pack_id: dir_name.clone(), root: root.clone() },
            remedy: reinstall_remedy(DEFAULT_PACK_DIR),
        };

        let manifest_bytes = match source.read(MANIFEST_FILE) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Err(PackError::ManifestMissing { pack: ctx.label, remedy: ctx.remedy }),
            Err(e) => return Err(ctx.manifest_invalid(format!("cannot be read: {e}"))),
        };
        let manifest = parse_manifest(&manifest_bytes, &mut ctx)?;
        validate_manifest(&manifest).map_err(|d| ctx.invalid(format!("manifest.json: {d}")))?;
        // A pack installed under a known pack's directory name must be that pack: renaming
        // `pack_id` in the manifest must not switch off the known-extent check.
        if let Some(known) = known_pack(&dir_name)
            && manifest.pack_id != known.pack_id
        {
            return Err(ctx.invalid(format!(
                "manifest.json: pack_id is '{}' but this is the '{}' pack directory",
                manifest.pack_id, known.pack_id
            )));
        }
        let projection = Projection::from_manifest(&manifest);

        // Size of the grids against their declared shape, before hashing.
        let relief_spec = &manifest.relief;
        let cells = u64::from(relief_spec.cols) * u64::from(relief_spec.rows);
        for (asset, per_cell, what) in
            [(&relief_spec.asset, 2, "int16 samples"), (&relief_spec.mask_asset, 1, "mask bytes")]
        {
            let entry = manifest
                .asset(asset)
                .ok_or_else(|| ctx.invalid(format!("manifest.json: '{asset}' is not listed in assets")))?;
            if entry.bytes != cells * per_cell {
                return Err(ctx.corrupt(
                    asset,
                    format!(
                        "size is {} bytes, but {} × {} {what} need {} bytes",
                        entry.bytes,
                        relief_spec.cols,
                        relief_spec.rows,
                        cells * per_cell
                    ),
                ));
            }
        }

        let recording = Recording { inner: source, seen: RefCell::new(BTreeMap::new()) };
        verify_assets(&recording, &ctx.label, &manifest.assets, &manifest.content_hash, &ctx.remedy)?;
        let mut files = recording.seen.into_inner();
        let mut take = |path: &str| files.remove(path).ok_or_else(|| ctx.missing(path));

        // Relief and mask.
        let relief_bytes = take(&relief_spec.asset)?;
        let mask = take(&relief_spec.mask_asset)?;
        if relief_bytes.len() as u64 != cells * 2 || mask.len() as u64 != cells {
            let asset =
                if relief_bytes.len() as u64 != cells * 2 { &relief_spec.asset } else { &relief_spec.mask_asset };
            return Err(ctx.corrupt(asset, "size does not match the grid shape"));
        }
        let samples: Vec<i16> = relief_bytes.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)).collect();
        drop(relief_bytes);
        let nodata = i16::try_from(relief_spec.nodata)
            .map_err(|_| ctx.invalid("manifest.json: relief nodata is not an int16"))?;
        let georef = ReliefGeoref {
            west_deg: manifest.bounds.west_deg,
            north_deg: manifest.bounds.north_deg,
            cell_deg: f64::from(relief_spec.cell_arcsec) / 3600.0,
        };
        let relief = Relief::from_parts(
            relief_spec.cols,
            relief_spec.rows,
            georef,
            nodata,
            samples,
            mask,
            relief_spec.label.clone(),
        )
        .ok_or_else(|| ctx.corrupt(&relief_spec.asset, "size does not match the grid shape"))?;

        // Vector layers.
        let mut countries = BTreeMap::new();
        let (mut lakes, mut rivers, mut places) = (None, None, None);
        for spec in &manifest.layers {
            let bytes = take(&spec.asset)?;
            let (header, layer) = parse_layer(&bytes, &projection).map_err(|d| ctx.corrupt(&spec.asset, d))?;
            if header.layer_id != spec.id {
                return Err(
                    ctx.corrupt(&spec.asset, format!("layer_id is '{}', manifest says '{}'", header.layer_id, spec.id))
                );
            }
            if header.geometry != spec.geometry {
                return Err(ctx.corrupt(
                    &spec.asset,
                    format!("geometry is '{}', manifest says '{}'", header.geometry.as_str(), spec.geometry.as_str()),
                ));
            }
            if layer.feature_count() != spec.feature_count as usize {
                return Err(ctx.corrupt(
                    &spec.asset,
                    format!("has {} features, manifest says {}", layer.feature_count(), spec.feature_count),
                ));
            }
            match (layer, spec.variant.as_deref(), spec.id.as_str()) {
                (AnyLayer::Polygon(l), Some(variant), _) => {
                    countries.insert(variant.to_string(), l);
                }
                (AnyLayer::Polygon(l), None, LAKES_LAYER) => lakes = Some(l),
                (AnyLayer::Line(l), _, RIVERS_LAYER) => rivers = Some(l),
                (AnyLayer::Point(l), _, PLACES_LAYER) => places = Some(l),
                // Other layers are verified and parsed but not exposed yet.
                _ => {}
            }
        }
        let required = |id: &str| ctx.invalid(format!("manifest.json: required layer '{id}' is not listed"));
        let lakes = lakes.ok_or_else(|| required(LAKES_LAYER))?;
        let rivers = rivers.ok_or_else(|| required(RIVERS_LAYER))?;
        let places = places.ok_or_else(|| required(PLACES_LAYER))?;

        let attribution_text = files.remove("ATTRIBUTION.md").map(|b| String::from_utf8_lossy(&b).into_owned());

        Ok(AtlasPack {
            root: PathBuf::from(root),
            manifest,
            projection,
            relief,
            countries,
            lakes,
            rivers,
            places,
            attribution_text,
        })
    }

    /// Where the pack was opened from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Label for messages about this pack.
    pub fn label(&self) -> PackLabel {
        PackLabel {
            pack_type: ATLAS_PACK_TYPE.into(),
            pack_id: self.manifest.pack_id.clone(),
            root: self.root.display().to_string(),
        }
    }

    pub fn manifest(&self) -> &AtlasManifest {
        &self.manifest
    }

    /// The projection every `_km` field of this pack is in.
    pub fn projection(&self) -> &Projection {
        &self.projection
    }

    pub fn relief(&self) -> &Relief {
        &self.relief
    }

    /// Country outlines under one boundary convention: `"ukr"`, `"pol"`,
    /// `"defacto"` (see [`AtlasPack::variants`]).
    pub fn countries(&self, variant: &str) -> Option<&PolygonLayer> {
        self.countries.get(variant)
    }

    /// The boundary convention shown first.
    pub fn default_variant(&self) -> &str {
        &self.manifest.boundary_convention.default_variant
    }

    /// `(variant, convention statement)`, sorted by variant.
    pub fn variants(&self) -> Vec<(String, String)> {
        self.manifest.boundary_convention.variants.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn lakes(&self) -> &PolygonLayer {
        &self.lakes
    }

    pub fn rivers(&self) -> &LineLayer {
        &self.rivers
    }

    pub fn places(&self) -> &PointLayer {
        &self.places
    }

    /// The country containing `lonlat` under `variant` (holes respected);
    /// `None` at sea, outside the outlines, or for an unknown variant.
    pub fn country_at(&self, variant: &str, lonlat: LonLat) -> Option<&PolygonFeature> {
        self.countries(variant)?.feature_at(lonlat)
    }

    /// The nearest populated place within `max_km` (great-circle).
    pub fn nearest_place(&self, lonlat: LonLat, max_km: f64) -> Option<&PointFeature> {
        self.places.nearest(lonlat, max_km)
    }

    /// The country a place lies in under `variant`, by point-in-polygon.
    /// Use this, never the place's `adm0name` property (which follows the
    /// source's de facto layer whatever convention is shown). `None` when the
    /// place is outside every outline (e.g. a generalised coast) or the
    /// variant is unknown.
    pub fn place_country(&self, variant: &str, place: &PointFeature) -> Option<&PolygonFeature> {
        self.country_at(variant, place.at)
    }

    /// Lines for the on-screen attribution panel: for each source in manifest
    /// order, its credit line and then its notice, verbatim; a source with
    /// neither contributes `"<title> (<licence>)"`.
    pub fn attribution_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for s in &self.manifest.sources {
            let before = lines.len();
            lines.extend(s.credit.iter().chain(s.notice.iter()).filter(|t| !t.trim().is_empty()).cloned());
            if lines.len() == before {
                lines.push(format!("{} ({})", s.title, s.licence));
            }
        }
        lines
    }

    /// The pack's `ATTRIBUTION.md`, when it lists one.
    pub fn attribution_text(&self) -> Option<&str> {
        self.attribution_text.as_deref()
    }
}

/// Type and schema first (so an exercise pack or a newer atlas gets the
/// precise error), then the typed parse.
fn parse_manifest(bytes: &[u8], ctx: &mut Ctx) -> Result<AtlasManifest, PackError> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| ctx.manifest_invalid(format!("not valid JSON: {e}")))?;
    if let Some(id) = value.get("pack_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        ctx.label.pack_id = id.to_string();
    }
    let pack_type = value
        .get("pack_type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ctx.manifest_invalid("'pack_type' is missing or not a string"))?;
    if pack_type != ATLAS_PACK_TYPE {
        return Err(PackError::WrongPackType {
            pack: ctx.label.clone(),
            expected: ATLAS_PACK_TYPE.into(),
            found: pack_type.into(),
            remedy: ctx.remedy.clone(),
        });
    }
    let schema = value
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| ctx.manifest_invalid("'schema_version' is missing or not a non-negative integer"))?;
    if schema != u64::from(ATLAS_SCHEMA_VERSION) {
        return Err(PackError::UnsupportedSchema {
            pack: ctx.label.clone(),
            found: u32::try_from(schema).unwrap_or(u32::MAX),
            supported: ATLAS_SCHEMA_VERSION.to_string(),
            remedy: ctx.remedy.clone(),
        });
    }
    serde_json::from_value(value).map_err(|e| ctx.manifest_invalid(e.to_string()))
}

/// The fixed extent of a pack this build knows. `manifest.json` is not covered
/// by the content hash, so for a known pack the bounds are checked against
/// these constants: an edit that shifts the extent would silently
/// mis-georeference the relief. A new pack adds a row.
struct KnownPack {
    pack_id: &'static str,
    west_deg: f64,
    east_deg: f64,
    south_deg: f64,
    north_deg: f64,
}

const KNOWN_PACKS: &[KnownPack] =
    &[KnownPack { pack_id: "ukraine-region", west_deg: 13.0, east_deg: 45.0, south_deg: 43.0, north_deg: 57.0 }];

fn known_pack(pack_id: &str) -> Option<&'static KnownPack> {
    KNOWN_PACKS.iter().find(|k| k.pack_id == pack_id)
}

/// Sources whose licence requires a credit line (and, where `true`, a notice)
/// to be shown. Removing them from the manifest must not silently drop the
/// attribution, so the pack does not open without them.
const REQUIRED_ATTRIBUTION: &[(&str, bool)] = &[("natural-earth", false), ("copernicus-dem-glo90", true)];

/// Consistency of the manifest with itself. Returns the problem.
fn validate_manifest(m: &AtlasManifest) -> Result<(), String> {
    let p = &m.projection;
    if p.kind != "equirectangular" {
        return Err(format!("projection '{}' is not supported (only 'equirectangular')", p.kind));
    }
    if !(p.standard_parallel_deg.abs() < 85.0 && p.central_meridian_deg.abs() <= 180.0) {
        return Err("projection parameters are out of range".into());
    }
    let b = &m.bounds;
    let ok_lon = |v: f64| (-180.0..=180.0).contains(&v);
    let ok_lat = |v: f64| (-90.0..=90.0).contains(&v);
    if !(ok_lon(b.west_deg) && ok_lon(b.east_deg) && ok_lat(b.south_deg) && ok_lat(b.north_deg))
        || b.west_deg >= b.east_deg
        || b.south_deg >= b.north_deg
    {
        return Err("bounds are empty or out of range".into());
    }

    let r = &m.relief;
    if r.cols == 0 || r.rows == 0 || r.cell_arcsec == 0 {
        return Err("relief grid has zero size".into());
    }
    if r.row_order != "north_to_south" {
        return Err(format!("relief row_order '{}' is not supported (only 'north_to_south')", r.row_order));
    }
    if r.sample_type != "int16_le" {
        return Err(format!("relief sample_type '{}' is not supported (only 'int16_le')", r.sample_type));
    }
    if i16::try_from(r.nodata).is_err() {
        return Err(format!("relief nodata {} is not an int16", r.nodata));
    }
    let cell = f64::from(r.cell_arcsec) / 3600.0;
    let (span_cols, span_rows) = ((b.east_deg - b.west_deg) / cell, (b.north_deg - b.south_deg) / cell);
    if (span_cols - f64::from(r.cols)).abs() > 1e-6 || (span_rows - f64::from(r.rows)).abs() > 1e-6 {
        return Err(format!(
            "relief grid {} × {} at {}″ does not cover the bounds ({span_cols} × {span_rows} cells)",
            r.cols, r.rows, r.cell_arcsec
        ));
    }

    if let Some(known) = known_pack(&m.pack_id) {
        let same = |a: f64, b: f64| a.to_bits() == b.to_bits();
        if !(same(b.west_deg, known.west_deg)
            && same(b.east_deg, known.east_deg)
            && same(b.south_deg, known.south_deg)
            && same(b.north_deg, known.north_deg))
        {
            return Err(format!(
                "bounds W {} E {} S {} N {} do not match pack '{}' (W {} E {} S {} N {}); the relief would be mis-georeferenced",
                b.west_deg,
                b.east_deg,
                b.south_deg,
                b.north_deg,
                known.pack_id,
                known.west_deg,
                known.east_deg,
                known.south_deg,
                known.north_deg
            ));
        }
    }

    for (id, needs_notice) in REQUIRED_ATTRIBUTION {
        let Some(source) = m.source(id) else {
            return Err(format!("required source '{id}' is not listed, so its attribution would be dropped"));
        };
        let blank = |t: &Option<String>| t.as_deref().is_none_or(|t| t.trim().is_empty());
        if blank(&source.credit) {
            return Err(format!("source '{id}' has no credit line, which its licence requires"));
        }
        if *needs_notice && blank(&source.notice) {
            return Err(format!("source '{id}' has no notice, which its licence requires"));
        }
    }

    let listed = |path: &str| m.asset(path).is_some();
    let mut ids = std::collections::BTreeSet::new();
    for l in &m.layers {
        if !ids.insert(l.id.as_str()) {
            return Err(format!("layer id '{}' is listed twice", l.id));
        }
        if !listed(&l.asset) {
            return Err(format!("layer asset '{}' is not listed in assets", l.asset));
        }
        if l.variant.is_some() && l.geometry != Geometry::Polygon {
            return Err(format!("layer '{}' has a boundary variant but is not a polygon layer", l.id));
        }
    }
    let bc = &m.boundary_convention;
    if !bc.variants.contains_key(&bc.default_variant) {
        return Err(format!("default boundary variant '{}' is not among the variants", bc.default_variant));
    }
    for variant in bc.variants.keys() {
        let n = m.layers.iter().filter(|l| l.variant.as_deref() == Some(variant.as_str())).count();
        if n != 1 {
            return Err(format!("boundary variant '{variant}' must have exactly one country layer, found {n}"));
        }
    }
    for l in &m.layers {
        if let Some(v) = &l.variant
            && !bc.variants.contains_key(v)
        {
            return Err(format!("layer '{}' uses boundary variant '{v}', which has no convention statement", l.id));
        }
    }
    for (id, geometry) in
        [(LAKES_LAYER, Geometry::Polygon), (RIVERS_LAYER, Geometry::Line), (PLACES_LAYER, Geometry::Point)]
    {
        match m.layer(id) {
            None => return Err(format!("required layer '{id}' is not listed")),
            Some(l) if l.geometry != geometry || l.variant.is_some() => {
                return Err(format!("layer '{id}' must be a {} layer without a variant", geometry.as_str()));
            }
            Some(_) => {}
        }
    }
    Ok(())
}
