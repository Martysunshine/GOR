//! Writing the pack: manifest, attribution, hashes, atomic output, verification.

use crate::error::{AreaError, Cancel};
use crate::proj::Frame;
use crate::world::{CELL_MM, CELLS_PER_SIDE, Z_MAX_MM, Z_MIN_MM, Z_QUANTUM_MM};
use gor_core::canon::sha256_hex;
use gor_core::pack::{AssetEntry, content_hash};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const GENERATOR: &str = concat!("gor-area v", env!("CARGO_PKG_VERSION"));

pub const DEM_LICENCE_URL: &str = "https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/\
copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf";
/// Quoted from the COP-DEM-GLO-30-F licence, Article 6(b) (same text as the Python pack).
pub const DEM_CREDIT: &str = "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and \
Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved";
/// Article 6(c).
pub const DEM_NOTICE: &str = "The organisations in charge of the Copernicus programme by law or by delegation do not \
incur any liability for any use of the Copernicus WorldDEM-30";
pub const OSM_CREDIT: &str = "© OpenStreetMap contributors (ODbL 1.0)";

#[derive(Clone, Debug)]
pub struct TileInfo {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

pub struct PackParams<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub retrieved: &'a str,
    pub osm_base: &'a str,
    /// Set when the OSM data came from a Geofabrik extract: `Extract: Geofabrik GmbH, <date>`.
    pub extract_note: Option<&'a str>,
    pub tiles: &'a [TileInfo],
    pub frame: &'a Frame,
    /// Covered box, 1e-7 degree: west, south, east, north.
    pub cov_e7: (i64, i64, i64, i64),
    pub chunk_ids: &'a [(i64, i64)],
    /// `terrain/<stem>.i16le` -> bytes, and `world.json`.
    pub terrain_files: &'a BTreeMap<String, Vec<u8>>,
    pub world_bytes: &'a [u8],
    /// `layers.json` (canonical JSON), when the build made map layers.
    pub layers_bytes: Option<&'a [u8]>,
    /// The terrain had the bare-earth correction (buildings and vegetation brought down to the ground).
    pub terrain_corrected: bool,
}

pub struct Assembled {
    /// Every file of the pack including `manifest.json`.
    pub files: BTreeMap<String, Vec<u8>>,
    pub content_hash: String,
}

/// JSON with sorted keys (serde_json's `Value` uses a `BTreeMap`), a trailing newline, optionally indented.
pub fn stable_json(v: &Value, pretty: bool) -> Vec<u8> {
    let mut s = if pretty { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) }.expect("a Value serialises");
    s.push('\n');
    s.into_bytes()
}

pub fn assemble(p: &PackParams) -> Assembled {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.insert("world.json".into(), p.world_bytes.to_vec());
    for (k, v) in p.terrain_files {
        files.insert(k.clone(), v.clone());
    }
    if let Some(layers) = p.layers_bytes {
        files.insert(gor_core::pack::LAYERS_ASSET_PATH.into(), layers.to_vec());
    }
    files.insert("ATTRIBUTION.md".into(), attribution(p).into_bytes());
    let description = if p.layers_bytes.is_some() {
        "Real terrain and real OpenStreetMap infrastructure for an area in Ukraine: Copernicus DEM GLO-30 \
            elevation (a surface model that includes vegetation and buildings), mapped power towers and poles, \
            building footprints (shown as oriented boxes) and one mapped road, with a power-line inspection \
            flight and a road route, plus map layers for display (land cover, water, roads, railways, \
            waterways, power lines and mapped trees). A civilian infrastructure-inspection exercise only. \
            Results are indicative and not validated for operational planning."
    } else {
        "Real terrain and real OpenStreetMap infrastructure for an area in Ukraine: Copernicus DEM GLO-30 \
            elevation (a surface model that includes vegetation and buildings), mapped power towers and poles, \
            building footprints (shown as oriented boxes) and one mapped road, with a power-line inspection \
            flight and a road route. A civilian infrastructure-inspection exercise only. Results are indicative \
            and not validated for operational planning."
    };

    let mut assets: Vec<AssetEntry> = files
        .iter()
        .map(|(path, b)| AssetEntry { path: path.clone(), bytes: b.len() as u64, sha256: sha256_hex(b) })
        .collect();
    assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let hash = content_hash(&assets);

    let (w, s, e, n) = p.cov_e7;
    let tile_names: Vec<&str> = p.tiles.iter().map(|t| t.name.as_str()).collect();
    let manifest = json!({
        "schema_version": 1,
        "pack_type": "exercise",
        "exercise_id": p.id,
        "pack_version": p.retrieved.replace('-', "."),
        "title": p.title,
        "kind": "real_terrain",
        "description": description,
        "frame": format!(
            "local metres: x east, y north, z up (heights above the EGM2008 geoid, 0.1 m steps). Local transverse \
             Mercator (PROJ: {}) with its origin at lon {:.7}, lat {:.7} (WGS84 degrees) at local (0,0); \
             sample (i,j) is at x = i*30 m, y = j*30 m; terrain heights are bilinear samples of GLO-30 at the \
             sample's longitude/latitude.",
            p.frame.proj_string(), p.frame.lon0(), p.frame.lat0()
        ),
        "chunk_spec": {
            "cells_per_side": CELLS_PER_SIDE, "cell_mm": CELL_MM, "z_quantum_mm": Z_QUANTUM_MM,
            "z_min_mm": Z_MIN_MM, "z_max_mm": Z_MAX_MM,
        },
        "chunks": p.chunk_ids.iter().map(|(cx, cy)| json!({"cx": cx, "cy": cy})).collect::<Vec<_>>(),
        "coordinate_precision_mm": 1,
        "route_length_tolerance_um": 1000,
        "generator": GENERATOR,
        "geo_source": {
            "west_e7": w, "south_e7": s, "east_e7": e, "north_e7": n,
            "origin_lon_e7": p.frame.origin_lon_e7, "origin_lat_e7": p.frame.origin_lat_e7,
            "elevation_source": format!(
                "Copernicus DEM GLO-30 (COP-DEM_GLO-30, 1 arc-second posts, about 30 m; digital surface model incl. \
                 vegetation and buildings; AWS Open Data bucket copernicus-dem-30m; tiles {})",
                tile_names.join(", ")
            ),
            "buildings_source": format!(
                "OpenStreetMap contributors, ODbL 1.0, extract retrieved {} (OSM data as of {})",
                p.retrieved, p.osm_base
            ),
            "retrieved": p.retrieved,
            "attribution": match p.extract_note {
                Some(n) => format!("{DEM_CREDIT}.\n{DEM_NOTICE}.\n{OSM_CREDIT}. {n}"),
                None => format!("{DEM_CREDIT}.\n{DEM_NOTICE}.\n{OSM_CREDIT}"),
            },
        },
        "assets": assets.iter().map(|a| json!({"path": a.path, "bytes": a.bytes, "sha256": a.sha256})).collect::<Vec<_>>(),
        "content_hash": hash,
    });
    files.insert("manifest.json".into(), stable_json(&manifest, true));
    Assembled { files, content_hash: hash }
}

fn attribution(p: &PackParams) -> String {
    let (w, s, e, n) = p.cov_e7;
    let tile_lines: Vec<String> = p
        .tiles
        .iter()
        .map(|t| format!("  - `{}` ({} bytes, SHA-256 `{}`)", t.name, thousands(t.bytes), t.sha256))
        .collect();
    let tile_lines = tile_lines.join("\n");
    let (id, retrieved, osm_base) = (p.id, p.retrieved, p.osm_base);
    let osm_how = match p.extract_note {
        Some(n) => format!("from a Geofabrik regional extract of OpenStreetMap ({n}; OSM data as of {osm_base})"),
        None => format!("through the Overpass API (OSM data as of {osm_base})"),
    };
    let proj = p.frame.proj_string();
    let (olon, olat) = (p.frame.lon0(), p.frame.lat0());
    let layers_used = if p.layers_bytes.is_some() {
        "\nFor the map layers (`layers.json`, display only): `landuse=forest|farmland|meadow|grass|orchard|vineyard|\
allotments|residential|industrial|commercial|retail|cemetery|railway|recreation_ground|reservoir|basin`,
`natural=wood|scrub|grassland|heath|wetland|water|sand|beach|tree`, `leisure=park|garden|pitch|golf_course`, `water=*`
and `waterway=riverbank` areas (ways and multipolygon relations), all `highway=*` roads and paths,
`railway=rail|light_rail|narrow_gauge|tram|subway`, `waterway=river|stream|canal` and `power=line|minor_line`."
    } else {
        ""
    };
    let layers_changes = if p.layers_bytes.is_some() {
        " Map-layer features are projected to the local frame, clipped to the exercise area, simplified (about 0.5 m; \
1.5 m for paths and tracks) and rounded to whole millimetres; lines in tunnels or culverts are left out; line widths \
come from the `width` or `lanes` tag or a per-class default."
    } else {
        ""
    };
    let terrain_how = if p.terrain_corrected {
        "
Bare-earth correction: before rounding, samples under or within 30 m of building footprints and under forest,
park and orchard areas were replaced by ground interpolated from the surrounding open ground (a harmonic fill, never
above the surface model), so the stored terrain is approximately bare earth there."
    } else {
        ""
    };
    let layers_file = if p.layers_bytes.is_some() { " and `layers.json`" } else { "" };
    format!(
        "# Attribution: exercise pack `{id}`

Real terrain and real OpenStreetMap infrastructure for an area in Ukraine
({:.5}E to {:.5}E, {:.5}N to {:.5}N). Source data was
retrieved on {retrieved} and processed with `{GENERATOR}`. The pack is a
derived, generalised product for a civilian infrastructure-inspection exercise. Results are
indicative and not validated for operational planning. Do not use it for navigation or engineering.

## 1. Elevation: Copernicus DEM GLO-30

- Product: Copernicus DEM GLO-30 (COP-DEM_GLO-30), called \"Copernicus WorldDEM-30\" in its licence.
  It is a **digital surface model**: heights include vegetation, buildings and other structures,
  not bare ground. Water bodies were flattened by the producer.
- Native sampling: 1 arc-second (about 30 m). Heights are metres above the EGM2008 geoid;
  horizontal datum WGS84.
- Source: Cloud Optimized GeoTIFF tiles in the AWS Open Data bucket `copernicus-dem-30m`,
  <https://registry.opendata.aws/copernicus-dem/>
{tile_lines}
- Licence: \"Licence for Copernicus DEM instance COP-DEM-GLO-30-F Global 30m Full, Free & Open\"
  (Licence for the use of the Copernicus WorldDEM-30), in
  <{DEM_LICENCE_URL}>. The wording of Articles 6(b) and 6(c) below was read from that PDF's
  COP-DEM-GLO-30-F text. That the bucket's data is distributed under the -F licence is taken
  from the bucket's registry page and was not otherwise verified.

Notice required by Article 6(b) for adapted or modified data (the heights here are resampled and
rounded to 0.1 m), quoted exactly:

> {DEM_CREDIT}

Sentence required by Article 6(c), quoted exactly:

> {DEM_NOTICE}

Under Article 6(e), anyone who redistributes this pack or its terrain files must keep both notices
and pass on the same obligations. Under Article 6(d), nothing here is endorsed by the data
provider, the licensor or any entity in charge of the Copernicus programme. Copernicus is a trade
mark owned by the European Union; WorldDEM is a trade mark owned by Airbus Defence and Space GmbH.

How the terrain was made: for each lattice sample (30 m spacing) the position in the local frame
was converted to longitude/latitude and the DEM was sampled bilinearly, then rounded to 0.1 m.{terrain_how}
Building heights that are not mapped in OpenStreetMap were estimated from the same surface model
where the estimate is confident (the surface inside the footprint against the ground around it).

## 2. Infrastructure: OpenStreetMap

{OSM_CREDIT}. Data from <https://www.openstreetmap.org/copyright>, extracted on {retrieved}
{osm_how}, licensed under the Open Database Licence (ODbL) 1.0,
<https://opendatacommons.org/licenses/odbl/1-0/>.

Used: `power=tower`, `power=pole`, `power=line`, `power=substation`, `building=*` footprints (ways and
`type=multipolygon` relations), `highway=trunk|primary|secondary|tertiary|unclassified|residential`, and
`place=*` names.{layers_used}
Changes made: buildings are reduced to their minimum rotated rectangle with a height from the
`height` or `building:levels` tag, else estimated from the Copernicus surface model where that is
confident, else a class default (6 m; 3 m for garages, sheds and kiosks); substations become fixed-size
depot boxes at their mapped position; poles are thinned to one per 100 m; features are
clipped to the exercise area; operator tags are not copied.{layers_changes} Features tagged `military=*`,
`landuse=military` or `building=bunker|military|barracks` (and anything within 150 m of them) are excluded.

The ODbL share-alike and attribution terms apply to the OpenStreetMap-derived content of
`world.json`{layers_file}. Whether the pack as a whole is a \"Produced Work\" or a \"Derivative Database\" has not
been assessed by the tool's author; the owner should confirm before publishing the pack.

## 3. Coordinate frame

Local transverse Mercator: `{proj}`; origin at lon {olon:.7}, lat {olat:.7}
is local (0, 0); x east, y north, metres.
",
        w as f64 / 1e7,
        e as f64 / 1e7,
        s as f64 / 1e7,
        n as f64 / 1e7,
    )
}

fn thousands(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What `verify` found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    pub exercise_id: String,
    pub content_hash: String,
    pub kind: String,
    pub chunks: usize,
    pub entities: usize,
    pub routes: usize,
    pub air_paths: usize,
    pub stops: usize,
    /// Map layers (`layers.json`): areas, lines and trees; all zero for a pack without layers.
    pub layer_areas: usize,
    pub layer_lines: usize,
    pub layer_trees: usize,
}

/// Open, verify every asset hash, load the world and validate it, with the exercise loader the app uses.
pub fn verify_pack(dir: &Path) -> Result<VerifyReport, AreaError> {
    let fail = |e: gor_exercise_error::PackError| AreaError::new("verify", e.to_string(), e.remedy().to_string());
    let pack = gor_exercise::ExercisePack::open(dir).map_err(fail)?;
    pack.verify().map_err(fail)?;
    let world = pack.load_world().map_err(fail)?;
    world.validate().map_err(|e| AreaError::new("verify", format!("world is invalid: {e}"), "report this bug"))?;
    let m = pack.manifest();
    Ok(VerifyReport {
        exercise_id: m.exercise_id.to_string(),
        content_hash: m.content_hash.clone(),
        kind: format!("{:?}", m.kind),
        chunks: m.chunks.len(),
        entities: world.entities.len(),
        routes: world.routes.len(),
        air_paths: world.air_paths.len(),
        stops: world.stops.len(),
        layer_areas: world.layers.areas.len(),
        layer_lines: world.layers.lines.len(),
        layer_trees: world.layers.trees.len(),
    })
}

use gor_core::pack as gor_exercise_error;

/// Removes a staging directory unless disarmed.
struct Staging {
    path: PathBuf,
    armed: bool,
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Write the pack into a sibling temp directory, verify it there, then rename it into place.
/// An existing pack at `out` is left untouched unless `replace` is set. Returns the verify report.
pub fn write_atomic(
    files: &BTreeMap<String, Vec<u8>>,
    out: &Path,
    replace: bool,
    cancel: &Cancel,
    on_step: &mut dyn FnMut(&'static str),
) -> Result<VerifyReport, AreaError> {
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "pack".into());
    if out.exists() && !replace {
        return Err(already_exists(out));
    }
    std::fs::create_dir_all(&parent).map_err(|e| AreaError::io("write", "cannot create", &parent, &e))?;
    let tmp = parent.join(format!(".{name}.tmp-{}", std::process::id()));
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let mut staging = Staging { path: tmp.clone(), armed: true };
    on_step("write");
    for (path, bytes) in files {
        cancel.check("write")?;
        let full = path.split('/').fold(tmp.clone(), |p, part| p.join(part));
        if let Some(d) = full.parent() {
            std::fs::create_dir_all(d).map_err(|e| AreaError::io("write", "cannot create", d, &e))?;
        }
        std::fs::write(&full, bytes).map_err(|e| AreaError::io("write", "cannot write", &full, &e))?;
    }
    on_step("verify");
    let report = verify_pack(&tmp)?;
    cancel.check("verify")?;
    if out.exists() {
        if !replace {
            return Err(already_exists(out));
        }
        let old = parent.join(format!(".{name}.old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(out, &old).map_err(|e| AreaError::io("write", "cannot move the old pack aside", out, &e))?;
        if let Err(e) = std::fs::rename(&tmp, out) {
            let _ = std::fs::rename(&old, out);
            return Err(AreaError::io("write", "cannot move the new pack into place", out, &e));
        }
        let _ = std::fs::remove_dir_all(&old);
    } else {
        std::fs::rename(&tmp, out).map_err(|e| AreaError::io("write", "cannot move the new pack into place", out, &e))?;
    }
    staging.armed = false;
    Ok(report)
}

pub fn already_exists(out: &Path) -> AreaError {
    AreaError::new(
        "write",
        format!("a pack already exists at {}", out.display()),
        "choose another --out folder or pass --replace to replace it; the existing pack was not touched",
    )
}

/// Write `<parent>/<id>.summary.json` (through a temp file).
pub fn write_summary(out: &Path, id: &str, summary: &Value) -> Result<PathBuf, AreaError> {
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let path = parent.join(format!("{id}.summary.json"));
    crate::net::write_bytes("write", &path, &stable_json(summary, true))?;
    Ok(path)
}
