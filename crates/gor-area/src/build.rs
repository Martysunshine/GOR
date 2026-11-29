//! The build pipeline: plan, DEM, OpenStreetMap, terrain, world, write, verify.

use crate::area::{self, Area};
use crate::dem::{self, Dem, Tile};
use crate::error::{AreaError, Event};
use crate::bare;
use crate::imagery::{self, AddOptions, ImageryParams};
use crate::layers::{self, LayersInput};
use gor_core::layers::AreaClass;
use crate::net::{Cache, Net, NetStats};
use crate::osm::{self, ClassDef, OsmDoc};
use crate::pack::{self, PackParams, TileInfo};
use crate::world::{self, CELL_MM, CELLS_PER_SIDE, TerrainGrid, WorldInput, Z_MAX_MM, Z_MIN_MM, Z_QUANTUM_MM};
use gor_core::canon::sha256_hex;
use gor_core::ids::ExerciseId;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct BuildOptions {
    pub id: String,
    pub title: String,
    /// West, south, east, north in degrees.
    pub bbox: (f64, f64, f64, f64),
    /// Local origin (lon, lat); default the south-west corner of the box.
    pub origin: Option<(f64, f64)>,
    pub out: PathBuf,
    pub cache_dir: PathBuf,
    pub offline: bool,
    /// Optional ceiling on the number of buildings; `None` (the default) keeps every usable footprint.
    pub max_buildings: Option<usize>,
    /// Build the map layers (`layers.json`): land cover, roads, rail, water, power lines, trees.
    pub layers: bool,
    /// Bare-earth correction of the terrain (buildings and vegetation down to the ground); off keeps the raw
    /// surface model as terrain.
    pub ground_correction: bool,
    pub replace: bool,
    /// ISO date baked into the manifest; default the date stored in the cache (`retrieved.json`), else today.
    pub retrieved: Option<String>,
    /// Also add a Sentinel-2 satellite image (`imagery.png` + `imagery.json`) once the pack is written
    /// ([`crate::imagery::add_to_pack`]); `None` builds without imagery.
    pub imagery: Option<ImageryParams>,
}

#[derive(Debug)]
pub struct BuildOutcome {
    pub pack_dir: PathBuf,
    pub summary_path: PathBuf,
    pub content_hash: String,
    pub summary: Value,
    pub stats: NetStats,
    pub notes: Vec<String>,
    pub has_route: bool,
    pub has_air_path: bool,
}

fn ev(net: &Net, step: &'static str, detail: impl Into<String>, done: u64, total: u64) {
    net.reporter.event(&Event { step, detail: detail.into(), done, total });
}

/// The tile size to split a class into, or `None` for a single request.
pub fn tile_rule(class: &ClassDef, bbox: &osm::BBox) -> Option<f64> {
    let (limit_km2, tile_m) = if class.heavy { (12.0, 2000.0) } else { (150.0, 6000.0) };
    (bbox.area_km2() > limit_km2).then_some(tile_m)
}

/// Retrieval date: explicit, else stored in the cache, else today (then stored).
pub fn retrieved_date(cache: &Cache, explicit: Option<&str>) -> String {
    if let Some(d) = explicit {
        return d.to_string();
    }
    if let Ok(b) = std::fs::read(cache.retrieved_path())
        && let Some(d) = serde_json::from_slice::<Value>(&b).ok().and_then(|v| v["retrieved"].as_str().map(str::to_string)) {
            return d;
        }
    let today = crate::error::today_iso();
    let _ = crate::net::write_bytes("plan", &cache.retrieved_path(), format!("{{\"retrieved\": \"{today}\"}}\n").as_bytes());
    today
}

pub fn build(opts: &BuildOptions, net: &Net) -> Result<BuildOutcome, AreaError> {
    let cache = Cache::new(&opts.cache_dir);
    let cancel = net.cancel;

    // ---- plan -------------------------------------------------------------------------------
    if let Err(e) = ExerciseId::new(opts.id.as_str()) {
        return Err(AreaError::usage(
            format!("'{}' is not a valid pack id ({e})", opts.id),
            "use lowercase letters, digits, '.', '_' and '-' (at most 64 characters), e.g. ukraine-vinnytsia-power",
        ));
    }
    if opts.title.trim().is_empty() {
        return Err(AreaError::usage("--title must not be empty", "give the exercise a title, e.g. --title \"Vinnytsia power line\""));
    }
    if opts.out.exists() && !opts.replace {
        return Err(pack::already_exists(&opts.out));
    }
    let area: Area = area::plan_area(opts.bbox, opts.origin)?;
    let tiles = area.dem_tiles();
    let wanted = |c: &ClassDef| opts.layers || !osm::is_layer_class(c.name);
    ev(
        net,
        "plan",
        format!(
            "{} x {} chunks, {} DEM tile(s), {} OSM classes",
            area.nx,
            area.ny,
            tiles.len(),
            osm::CLASSES.iter().filter(|c| wanted(c)).count()
        ),
        1,
        1,
    );
    if !opts.offline {
        std::fs::create_dir_all(&opts.cache_dir).map_err(|e| AreaError::io("plan", "cannot create the cache folder", &opts.cache_dir, &e))?;
    }
    let retrieved = retrieved_date(&cache, opts.retrieved.as_deref());
    cancel.check("plan")?;

    // ---- DEM ----------------------------------------------------------------------------------
    let mut dem_tiles: Vec<Tile> = Vec::new();
    let mut tile_info: Vec<TileInfo> = Vec::new();
    ev(net, "dem", "start", 0, tiles.len() as u64);
    for (k, name) in tiles.iter().enumerate() {
        cancel.check("dem")?;
        let path = net.dem_tile(&cache, name)?;
        let bytes = std::fs::read(&path).map_err(|e| AreaError::io("dem", "cannot read", &path, &e))?;
        tile_info.push(TileInfo { name: name.clone(), bytes: bytes.len() as u64, sha256: sha256_hex(&bytes) });
        let tile = Tile::from_geotiff(name, std::io::Cursor::new(bytes), Some(area.dem_extent())).map_err(|m| {
            AreaError::new("dem", m, format!("delete {} so that it is downloaded again", path.display()))
        })?;
        dem_tiles.push(tile);
        ev(net, "dem", format!("tile {}", dem::short_name(name)), k as u64 + 1, tiles.len() as u64);
    }
    let dem = Dem::new(dem_tiles);

    // ---- OpenStreetMap -------------------------------------------------------------------------
    let bbox = area.osm_bbox();
    let mut docs: BTreeMap<&'static str, OsmDoc> = BTreeMap::new();
    for step in ["osm-power", "osm-buildings", "osm-roads"] {
        let classes: Vec<&ClassDef> = osm::CLASSES.iter().filter(|c| osm::step_of(c.name) == step && wanted(c)).collect();
        for (k, class) in classes.iter().enumerate() {
            cancel.check(step)?;
            ev(net, step, format!("{} (requesting)", class.name), k as u64, classes.len() as u64);
            let mut sub = |d: &str| ev(net, step, d.to_string(), k as u64, classes.len() as u64);
            let value = net.osm_class(&cache, class, bbox, tile_rule(class, &bbox), &mut sub).map_err(|mut e| {
                if osm::is_layer_class(class.name) && e.kind == crate::error::Kind::Failure {
                    e.remedy = format!("{}; or pass --no-layers to build the pack without map layers", e.remedy);
                }
                e
            })?;
            let doc = OsmDoc::from_value(&value).map_err(|e| {
                AreaError::new(
                    step,
                    format!("cached OSM class '{}' is not valid: {e}", class.name),
                    format!("delete {} so that it is downloaded again", cache.osm_path(class.name).display()),
                )
            })?;
            ev(net, step, format!("{}: {} elements", class.name, doc.elements.len()), k as u64 + 1, classes.len() as u64);
            docs.insert(class.name, doc);
        }
    }
    let osm_set = world::OsmSet {
        towers: docs.remove("towers").unwrap_or_default(),
        poles: docs.remove("poles").unwrap_or_default(),
        lines: docs.remove("lines").unwrap_or_default(),
        substations: docs.remove("substations").unwrap_or_default(),
        buildings: docs.remove("buildings").unwrap_or_default(),
        roads: docs.remove("roads").unwrap_or_default(),
        places: docs.remove("places").unwrap_or_default(),
        military: docs.remove("military").unwrap_or_default(),
        landcover: docs.remove("landcover").unwrap_or_default(),
        streets: docs.remove("streets").unwrap_or_default(),
        rail_water: docs.remove("rail_water").unwrap_or_default(),
        trees: docs.remove("trees").unwrap_or_default(),
    };
    let osm_base = osm_set.base_timestamp();
    let from_extract = net.stats().extract_served > 0;
    let extract_note = net.extract.filter(|_| from_extract).map(|x| x.source_note());

    // ---- map layers (before the terrain: the vegetation polygons also mask the bare-earth correction) ----------
    let (mil, _) = world::military_set(&area.frame, &osm_set.military);
    let lr = if opts.layers {
        cancel.check("build-terrain")?;
        Some(layers::build_layers(&LayersInput { frame: &area.frame, rect: area.rect, osm: &osm_set, mil: &mil })?)
    } else {
        None
    };

    // ---- terrain ---------------------------------------------------------------------------------
    let n_i = (area.nx * CELLS_PER_SIDE + 1) as usize;
    let n_j = (area.ny * CELLS_PER_SIDE + 1) as usize;
    let (i0, j0) = (area.cx0 * CELLS_PER_SIDE, area.cy0 * CELLS_PER_SIDE);
    let cell_m = CELL_MM as f64 / 1000.0;
    let mut h_m: Vec<f64> = Vec::with_capacity(n_i * n_j);
    ev(net, "build-terrain", format!("{n_i} x {n_j} samples"), 0, n_j as u64);
    for j in 0..n_j {
        cancel.check("build-terrain")?;
        for i in 0..n_i {
            let (x, y) = ((i0 + i as i64) as f64 * cell_m, (j0 + j as i64) as f64 * cell_m);
            let (lon, lat) = area.frame.to_lonlat(x, y);
            h_m.push(dem.sample(lon, lat)?);
        }
        if j % 32 == 31 || j + 1 == n_j {
            ev(net, "build-terrain", format!("row {}", j + 1), j as u64 + 1, n_j as u64);
        }
    }
    let quantise = |h: &[f64]| -> Vec<i64> { h.iter().map(|v| (v * 10.0).round_ties_even() as i64).collect() };
    let surface = TerrainGrid { q: quantise(&h_m), n_i, n_j, i0, j0 };
    // Bare-earth correction before quantising: building footprints and vegetation polygons down to the ground.
    cancel.check("build-terrain")?;
    let footprints = world::usable_footprints(&area.frame, area.rect, &osm_set.buildings, &mil);
    let m = |p: &gor_core::geom::PointMm| (p.x_mm as f64 / 1000.0, p.y_mm as f64 / 1000.0);
    let vegetation: Vec<bare::Polygon> = lr
        .iter()
        .flat_map(|l| l.layers.areas.iter())
        .filter(|a| matches!(a.class, AreaClass::Forest | AreaClass::Park | AreaClass::Orchard))
        .map(|a| (a.outer.iter().map(m).collect(), a.holes.iter().map(|h| h.iter().map(m).collect()).collect()))
        .collect();
    let correction = if opts.ground_correction {
        bare::correct_ground(&mut bare::Lattice { h: &mut h_m, n_i, n_j, i0, j0, cell_m }, &footprints, &vegetation)
    } else {
        bare::Correction::default()
    };
    let terrain = TerrainGrid { q: quantise(&h_m), n_i, n_j, i0, j0 };
    let (qmin, qmax) = (surface.q.iter().copied().min().unwrap_or(0), surface.q.iter().copied().max().unwrap_or(0));
    let gmin = terrain.q.iter().copied().min().unwrap_or(0);
    if gmin.min(qmin) * Z_QUANTUM_MM < Z_MIN_MM || qmax * Z_QUANTUM_MM > Z_MAX_MM {
        return Err(AreaError::new(
            "build-terrain",
            format!("heights {:.1} .. {:.1} m do not fit the pack range (-100 .. 3000 m)", qmin as f64 / 10.0, qmax as f64 / 10.0),
            "choose another area",
        ));
    }
    net.reporter.note(&format!(
        "  heights {:.1} .. {:.1} m (surface, EGM2008), relief {:.1} m; bare-earth correction: {} footprints and {} vegetation polygons, {} samples lowered, at most {:.1} m",
        qmin as f64 / 10.0,
        qmax as f64 / 10.0,
        (qmax - qmin) as f64 / 10.0,
        correction.footprints_flattened,
        correction.polygons_flattened,
        correction.samples_changed,
        correction.max_change_m
    ));

    // ---- world -------------------------------------------------------------------------------------
    cancel.check("build-world")?;
    ev(net, "build-world", "towers, buildings, road, power line", 0, 2);
    let wr = world::build_world(&WorldInput {
        frame: &area.frame,
        rect: area.rect,
        terrain: &terrain,
        surface: Some(&surface),
        osm: &osm_set,
        max_buildings: opts.max_buildings,
        dem: Some(&dem),
    })?;
    for n in &wr.notes {
        net.reporter.note(&format!("  {n}"));
    }
    ev(net, "build-world", format!("{} towers, {} buildings", wr.towers, wr.buildings_kept), 1, 2);
    if let Some(lr) = &lr {
        net.reporter.note(&format!(
            "  map layers: {} areas, {} lines, {} trees, {} vertices, {:.1} MB",
            lr.layers.areas.len(),
            lr.layers.lines.len(),
            lr.layers.trees.len(),
            lr.layers.vertex_count(),
            lr.bytes.len() as f64 / 1e6
        ));
    }
    ev(
        net,
        "build-world",
        match &lr {
            Some(lr) => format!("map layers: {} areas, {} lines, {} trees", lr.layers.areas.len(), lr.layers.lines.len(), lr.layers.trees.len()),
            None => "no map layers (--no-layers)".to_string(),
        },
        2,
        2,
    );

    // ---- assemble and write ------------------------------------------------------------------------
    cancel.check("write")?;
    let mut terrain_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut chunk_ids = Vec::new();
    for cx in area.cx0..area.cx0 + area.nx {
        for cy in area.cy0..area.cy0 + area.ny {
            let (ci, cj) = (((cx - area.cx0) * CELLS_PER_SIDE) as usize, ((cy - area.cy0) * CELLS_PER_SIDE) as usize);
            let side = CELLS_PER_SIDE as usize + 1;
            let mut bytes = Vec::with_capacity(side * side * 2);
            for j in 0..side {
                for i in 0..side {
                    bytes.extend_from_slice(&(terrain.at(ci + i, cj + j) as i16).to_le_bytes());
                }
            }
            terrain_files.insert(format!("terrain/c{cx:+05}_{cy:+05}.i16le"), bytes);
            chunk_ids.push((cx, cy));
        }
    }
    chunk_ids.sort_unstable();
    let world_bytes = pack::stable_json(&wr.world, false);
    let assembled = pack::assemble(&PackParams {
        id: &opts.id,
        title: &opts.title,
        retrieved: &retrieved,
        osm_base: &osm_base,
        extract_note: extract_note.as_deref(),
        tiles: &tile_info,
        frame: &area.frame,
        cov_e7: area.cov_e7,
        chunk_ids: &chunk_ids,
        terrain_files: &terrain_files,
        world_bytes: &world_bytes,
        layers_bytes: lr.as_ref().map(|l| l.bytes.as_slice()),
        terrain_corrected: opts.ground_correction,
    });
    let total_bytes: usize = assembled.files.values().map(Vec::len).sum();
    let report = pack::write_atomic(&assembled.files, &opts.out, opts.replace, cancel, &mut |step| {
        ev(net, if step == "write" { "write" } else { "verify" }, if step == "write" { "writing the pack" } else { "verifying the pack" }, 0, 1);
    })?;
    ev(net, "verify", format!("{} entities, content hash {}", report.entities, &report.content_hash[..12]), 1, 1);

    // ---- summary -------------------------------------------------------------------------------------
    let (w, s, e, n) = area.cov_e7;
    let (sx, sy) = area.size_m();
    let mut summary = json!({
        "generator": pack::GENERATOR,
        "pack_id": opts.id,
        "title": opts.title,
        "content_hash": assembled.content_hash,
        "pack_files": assembled.files.len(),
        "pack_bytes": total_bytes,
        "bbox_e7": {"west": w, "south": s, "east": e, "north": n},
        "requested_bbox_deg": [area.requested.0, area.requested.1, area.requested.2, area.requested.3],
        "origin_e7": {"lon": area.frame.origin_lon_e7, "lat": area.frame.origin_lat_e7},
        "size_m": {"east": sx, "north": sy},
        "chunks": chunk_ids.len(),
        "dem_tiles": tile_info.iter().map(|t| json!({"name": t.name, "bytes": t.bytes, "sha256": t.sha256})).collect::<Vec<_>>(),
        "dem_height_range_m": [qmin as f64 / 10.0, qmax as f64 / 10.0],
        "osm_retrieved": retrieved,
        "osm_data_timestamp": osm_base,
        "osm_source": if from_extract { "extract" } else { "overpass" },
        "terrain_correction": {
            "rule": if opts.ground_correction { bare::CORRECTION_RULE } else { "off (--surface-terrain): the terrain is the raw surface model" },
            "footprints_flattened": correction.footprints_flattened,
            "polygons_flattened": correction.polygons_flattened,
            "samples_changed": correction.samples_changed,
            "max_change_m": (correction.max_change_m * 10.0).round() / 10.0,
        },
    });
    if let (Some(note), Some(o)) = (&extract_note, summary.as_object_mut()) {
        o.insert("osm_extract".into(), json!({"attribution": note, "timestamp": osm_base}));
    }
    if let (Some(dst), Some(src)) = (summary.as_object_mut(), wr.summary.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    match &lr {
        Some(lr) => {
            summary["layers"] = lr.summary.clone();
            summary["layers_bytes"] = json!(lr.bytes.len());
            for (class, ids) in &lr.excluded {
                summary["excluded"]["osm_ids_by_class"][*class] = json!(ids);
                summary["excluded"]["counts_by_class"][*class] = json!(ids.len());
            }
        }
        None => {
            summary["layers"] = Value::Null;
            summary["layers_bytes"] = json!(0);
        }
    }
    summary["imagery"] = Value::Null;
    net.finish_cache(&cache);
    let summary_path = pack::write_summary(&opts.out, &opts.id, &summary)?;
    let mut content_hash = assembled.content_hash;

    // ---- satellite imagery (on the written pack, so that a failure here still leaves a usable pack) ------------
    if let Some(params) = &opts.imagery {
        let add = AddOptions {
            pack: opts.out.clone(),
            cache_dir: opts.cache_dir.clone(),
            params: params.clone(),
            summary: Some(summary_path.clone()),
            retrieved: opts.retrieved.clone(),
        };
        let done = imagery::add_to_pack(&add, net).map_err(|mut e| {
            if e.kind == crate::error::Kind::Failure {
                e.remedy = format!(
                    "{}; the pack itself was written without imagery at {} (add it later with `gor-area imagery --pack {}`)",
                    e.remedy,
                    opts.out.display(),
                    opts.out.display()
                );
            }
            e
        })?;
        content_hash = done.content_hash;
        // The summary file now has the imagery block, the new content hash and file counts.
        summary = std::fs::read(&summary_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| {
            let mut s = summary.clone();
            s["imagery"] = done.summary_block.clone();
            s["content_hash"] = json!(content_hash);
            s
        });
    }
    Ok(BuildOutcome {
        pack_dir: opts.out.clone(),
        summary_path,
        content_hash,
        summary,
        stats: net.stats(),
        notes: wr.notes,
        has_route: wr.has_route,
        has_air_path: wr.has_air_path,
    })
}
