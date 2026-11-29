//! The command line: `build`, `plan`, `verify`, `imagery` and the map, extract and cache helpers.

use crate::area::{self, DEFAULT_SIZE_KM};
use crate::build::{self, BuildOptions};
use crate::cache::{CacheManager, DEFAULT_CACHE_MAX_MB, Kind as CacheKind};
use crate::extract::{self, SourceChoice};
use crate::error::{AreaError, Cancel, Clock, HumanReporter, JsonReporter, Reporter, SystemClock};
use crate::net::{Cache, Fetcher, Net, NetConfig, UreqFetcher};
use crate::pack;
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

/// Build a realistic real-terrain exercise pack for any area of Ukraine (Copernicus GLO-30 elevation and
/// OpenStreetMap towers, poles, power lines, buildings and roads). Civilian infrastructure inspection only.
///
/// Exit codes: 0 ok, 1 failure (the message names the step and a remedy), 2 usage error.
#[derive(Parser, Debug)]
#[command(name = "gor-area", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Download (or read from the cache) the data and write the pack and its summary.
    Build(BuildArgs),
    /// Print what a build would fetch (DEM tiles, estimated bytes, Overpass classes). No network.
    Plan(PlanArgs),
    /// Real OSM vector data (roads, buildings, power, water, places) for a map viewport, as JSON. Tiles are cached.
    Viewport(ViewportArgs),
    /// DEM hillshade of a box as a grayscale PNG (GLO-30 tiles cached).
    Hillshade(HillshadeArgs),
    /// Verify a generated pack with the exercise loader (hashes, seams, world references).
    Verify(VerifyArgs),
    /// Add (or replace) the satellite image (imagery.png + imagery.json) of an existing real-terrain pack: a
    /// cloud-masked median of the least cloudy Copernicus Sentinel-2 L2A scenes (10 m bands, shown at 5 m), only the
    /// needed tiles read; or, with --file, a user-supplied GeoTIFF (drone orthophoto or licensed imagery).
    Imagery(ImageryArgs),
    /// Optional offline OSM source: download a Geofabrik extract, index it, show what is indexed.
    #[command(subcommand)]
    Extract(ExtractCmd),
    /// The size-capped cache: what it holds and how to empty it.
    #[command(subcommand)]
    Cache(CacheCmd),
}

#[derive(Subcommand, Debug)]
pub enum ExtractCmd {
    /// Download (resumable, MD5-checked) or register (--file) a Geofabrik .osm.pbf. Asks for --yes after showing the size.
    Download(ExtractDownloadArgs),
    /// Index a PBF into <cache-dir>/extract/ (streaming; bounded memory).
    Index(ExtractIndexArgs),
    /// Show the manifest of an index.
    Info(ExtractInfoArgs),
}

#[derive(Subcommand, Debug)]
pub enum CacheCmd {
    /// Size, tile counts and oldest/newest use per kind (dem, osm, viewport, imagery, extract).
    Status(CacheStatusArgs),
    /// Delete cache files, optionally one kind and/or only those unused for N days.
    Clear(CacheClearArgs),
}

#[derive(Args, Debug)]
pub struct ExtractDownloadArgs {
    /// Folder for the PBF (default ./gor-area-cache/extract-src). Keep it outside the repository.
    #[arg(long, value_name = "DIR")]
    pub dest: Option<PathBuf>,
    /// Full URL of a .osm.pbf (default: the Geofabrik file of --region).
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// Geofabrik region path, e.g. europe/ukraine (the default; Geofabrik has no smaller extract inside Ukraine).
    #[arg(long, value_name = "PATH", default_value = "europe/ukraine")]
    pub region: String,
    /// Register an already downloaded PBF instead of downloading (no network).
    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,
    /// Confirm the download after seeing its size (without it the size is shown and nothing is downloaded).
    #[arg(long)]
    pub yes: bool,
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    #[arg(long)]
    pub watch_stdin: bool,
}

#[derive(Args, Debug)]
pub struct ExtractIndexArgs {
    #[arg(long, value_name = "FILE")]
    pub pbf: PathBuf,
    /// The index goes to <cache-dir>/extract/.
    #[arg(long, value_name = "DIR")]
    pub cache_dir: PathBuf,
    /// Needed node ids held in memory before spilling to disk (8 bytes each).
    #[arg(long, value_name = "N", default_value_t = 16_000_000)]
    pub spill_nodes: usize,
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    #[arg(long)]
    pub watch_stdin: bool,
}

#[derive(Args, Debug)]
pub struct ExtractInfoArgs {
    #[arg(long, value_name = "DIR")]
    pub cache_dir: PathBuf,
}

#[derive(Args, Debug)]
pub struct CacheStatusArgs {
    #[arg(long, value_name = "DIR")]
    pub cache_dir: PathBuf,
    #[arg(long, value_name = "MB", default_value_t = DEFAULT_CACHE_MAX_MB)]
    pub cache_max_mb: u64,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CacheClearArgs {
    #[arg(long, value_name = "DIR")]
    pub cache_dir: PathBuf,
    /// dem, osm, viewport, imagery or extract (default: all).
    #[arg(long, value_name = "KIND")]
    pub kind: Option<String>,
    #[arg(long, value_name = "N")]
    pub older_than_days: Option<u64>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum SourceArg {
    /// Live Overpass first; a registered extract that covers the area answers only if Overpass fails.
    Auto,
    /// Only the registered extract index (no Overpass request).
    Extract,
    /// Only Overpass.
    Overpass,
}

impl SourceArg {
    fn choice(self) -> SourceChoice {
        match self {
            SourceArg::Auto => SourceChoice::Auto,
            SourceArg::Extract => SourceChoice::Extract,
            SourceArg::Overpass => SourceChoice::Overpass,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct AreaArgs {
    /// West,South,East,North in degrees; must lie inside Ukraine (22.0-40.5 E, 44.0-52.6 N), 1 to 12 km a side.
    #[arg(long, value_name = "W,S,E,N", conflicts_with = "centre")]
    pub bbox: Option<String>,
    /// Centre of a square area: LAT,LON in degrees.
    #[arg(long, value_name = "LAT,LON")]
    pub centre: Option<String>,
    /// Side of the square around --centre in km (1 to 12).
    #[arg(long, value_name = "KM", default_value_t = DEFAULT_SIZE_KM)]
    pub size_km: f64,
    /// Local origin LON,LAT (default: the south-west corner of the area).
    #[arg(long, value_name = "LON,LAT")]
    pub origin: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ProgressMode {
    /// One JSON object per line on stdout; human text on stderr.
    Json,
    /// Human text on stderr only.
    Human,
}

#[derive(Args, Debug)]
pub struct BuildArgs {
    /// Pack id: lowercase letters, digits, '.', '_', '-' (at most 64), e.g. ukraine-vinnytsia-power.
    #[arg(long)]
    pub id: String,
    /// Exercise title shown in the app.
    #[arg(long)]
    pub title: String,
    #[command(flatten)]
    pub area: AreaArgs,
    /// Pack folder to write (default ./<id>). Never overwritten without --replace.
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
    /// Cache folder: dem/<tile>.tif, osm/<class>.json, retrieved.json (default ./gor-area-cache/<id>).
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Use only the cache; fail naming the missing tile or class.
    #[arg(long)]
    pub offline: bool,
    /// Replace an existing pack at --out (the new one is verified before the old one is swapped out).
    #[arg(long)]
    pub replace: bool,
    /// Optional ceiling on the number of buildings (the ones nearest the route, the line and the centre are kept).
    /// Default: every usable footprint.
    #[arg(long, value_name = "N")]
    pub max_buildings: Option<usize>,
    /// Build without map layers (no layers.json; the land-cover, street, rail/water and tree classes are not fetched).
    #[arg(long)]
    pub no_layers: bool,
    /// Keep the raw Copernicus surface model as terrain (no bare-earth correction under buildings and vegetation).
    #[arg(long)]
    pub surface_terrain: bool,
    /// Machine-readable progress: JSON lines on stdout.
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    /// Total network time limit in minutes.
    #[arg(long, value_name = "MIN", default_value_t = 15)]
    pub max_wall_minutes: u64,
    /// Overpass mirror (repeatable; replaces the built-in list).
    #[arg(long, value_name = "URL")]
    pub mirror: Vec<String>,
    /// Cancel cleanly when stdin is closed (the app spawns the tool with a piped stdin).
    #[arg(long)]
    pub watch_stdin: bool,
    /// Retrieval date YYYY-MM-DD baked into the manifest (default: the date stored in the cache).
    #[arg(long, value_name = "DATE")]
    pub retrieved: Option<String>,
    /// OSM source: auto (live Overpass, extract as fallback), extract, overpass.
    #[arg(long, value_enum, default_value = "auto")]
    pub source: SourceArg,
    /// The --cache-dir given to `extract index` (default: env GOR_EXTRACT_DIR, else --cache-dir).
    #[arg(long, value_name = "DIR")]
    pub extract_dir: Option<PathBuf>,
    /// Cache size cap in MiB; least recently used tiles are deleted first (0 = unlimited).
    #[arg(long, value_name = "MB", default_value_t = DEFAULT_CACHE_MAX_MB)]
    pub cache_max_mb: u64,
    /// Also add a Sentinel-2 satellite image to the pack (as `gor-area imagery` does) once it is written.
    #[arg(long)]
    pub imagery: bool,
    #[command(flatten)]
    pub scene: SceneArgs,
}

/// Which satellite scene to look for.
#[derive(Args, Debug, Clone)]
pub struct SceneArgs {
    /// Highest scene cloud cover accepted, percent.
    #[arg(long, value_name = "PCT", default_value_t = crate::imagery::DEFAULT_MAX_CLOUD)]
    pub max_cloud: f64,
    /// Acquisition dates searched, START/END as YYYY-MM-DD (default: the last two years up to today).
    #[arg(long, value_name = "START/END")]
    pub date_range: Option<String>,
    /// Scenes in the cloud-masked median composite (1 = the single least cloudy scene).
    #[arg(long, value_name = "N", default_value_t = crate::imagery::DEFAULT_SCENES)]
    pub scenes: usize,
}

impl SceneArgs {
    fn params(&self) -> Result<crate::imagery::ImageryParams, AreaError> {
        let date_range = self.date_range.as_deref().map(crate::imagery::DateRange::parse).transpose()?;
        if !(self.max_cloud.is_finite() && (0.0..=100.0).contains(&self.max_cloud)) {
            return Err(AreaError::usage(format!("--max-cloud {} is not a percentage", self.max_cloud), "use a value from 0 to 100, e.g. --max-cloud 10"));
        }
        if !(1..=crate::imagery::MAX_SCENES).contains(&self.scenes) {
            return Err(AreaError::usage(format!("--scenes {} is out of range", self.scenes), format!("use 1 to {}, e.g. --scenes 5", crate::imagery::MAX_SCENES)));
        }
        Ok(crate::imagery::ImageryParams { max_cloud: self.max_cloud, date_range, scenes: self.scenes, ..Default::default() })
    }
    fn is_default(&self) -> bool {
        self.date_range.is_none() && self.max_cloud == crate::imagery::DEFAULT_MAX_CLOUD && self.scenes == crate::imagery::DEFAULT_SCENES
    }
}

#[derive(Args, Debug)]
pub struct ImageryArgs {
    /// The pack folder (a real-terrain pack built by gor-area). It is replaced atomically, after verification.
    #[arg(long, value_name = "DIR")]
    pub pack: PathBuf,
    /// Cache folder: imagery/stac/*.json searches, imagery/cog/<scene>/<band>/*.bin byte ranges (default ./gor-area-cache/imagery).
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    #[command(flatten)]
    pub scene: SceneArgs,
    /// Output pixel size in metres. Sentinel-2: default 5 (resampled from the 10 m bands; coarser if the PNG would
    /// pass 4 MB). --file: default the file's own, at least 0.25, coarsened to fit 4096 x 4096 px.
    #[arg(long, value_name = "M")]
    pub gsd_m: Option<f64>,
    /// Use this georeferenced 8-bit RGB(A) GeoTIFF (EPSG:326xx/327xx UTM, 4326 or 3857) instead of Sentinel-2:
    /// a drone orthophoto or imagery you are licensed to use. Needs --attribution. No network.
    #[arg(long, value_name = "GEOTIFF")]
    pub file: Option<PathBuf>,
    /// With --file: the credit line the imagery's licence asks for (written into imagery.json, ATTRIBUTION.md, the
    /// manifest and the summary).
    #[arg(long, value_name = "TEXT")]
    pub attribution: Option<String>,
    /// With --file: capture date YYYY-MM-DD (default: the file's TIFF DateTime tag).
    #[arg(long, value_name = "DATE")]
    pub acquired: Option<String>,
    /// Summary JSON to update (imagery block and content hash). Default: <pack parent>/<id>.summary.json if it exists.
    #[arg(long, value_name = "FILE")]
    pub summary: Option<PathBuf>,
    /// Use only the cache; fail naming what is missing.
    #[arg(long)]
    pub offline: bool,
    /// Retrieval date YYYY-MM-DD written into ATTRIBUTION.md and the summary (default: today).
    #[arg(long, value_name = "DATE")]
    pub retrieved: Option<String>,
    /// STAC item search endpoint (default: Element 84 Earth Search).
    #[arg(long, value_name = "URL")]
    pub stac_url: Option<String>,
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    /// Total network time limit in minutes.
    #[arg(long, value_name = "MIN", default_value_t = 15)]
    pub max_wall_minutes: u64,
    #[arg(long)]
    pub watch_stdin: bool,
    /// Cache size cap in MiB; least recently used files are deleted first (0 = unlimited).
    #[arg(long, value_name = "MB", default_value_t = DEFAULT_CACHE_MAX_MB)]
    pub cache_max_mb: u64,
}

#[derive(Args, Debug)]
pub struct PlanArgs {
    #[command(flatten)]
    pub area: AreaArgs,
    /// Cache folder to mark what is already cached.
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Print the plan as JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ViewportArgs {
    /// West,South,East,North in degrees (inside Ukraine, 0.2 to 16 km a side).
    #[arg(long, value_name = "W,S,E,N")]
    pub bbox: String,
    /// Width of the map view in km: sets simplification and when buildings become density cells (> 8 km).
    #[arg(long, value_name = "KM")]
    pub zoom_km: f64,
    /// Cache folder (default ./gor-area-cache/map); tiles are viewport/t<ix>_<iy>.json (0.05 degree).
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Use only cached tiles.
    #[arg(long)]
    pub offline: bool,
    /// Write the JSON here instead of stdout.
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
    /// Keep at most this many building polygons (the nearest the view centre).
    #[arg(long, value_name = "N", default_value_t = crate::viewport::DEFAULT_MAX_BUILDINGS)]
    pub max_buildings: usize,
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    #[arg(long, value_name = "MIN", default_value_t = 15)]
    pub max_wall_minutes: u64,
    #[arg(long, value_name = "URL")]
    pub mirror: Vec<String>,
    #[arg(long)]
    pub watch_stdin: bool,
    /// OSM source: auto (live Overpass, extract as fallback), extract, overpass.
    #[arg(long, value_enum, default_value = "auto")]
    pub source: SourceArg,
    /// The --cache-dir given to `extract index` (default: env GOR_EXTRACT_DIR, else --cache-dir).
    #[arg(long, value_name = "DIR")]
    pub extract_dir: Option<PathBuf>,
    /// Cache size cap in MiB; least recently used tiles are deleted first (0 = unlimited).
    #[arg(long, value_name = "MB", default_value_t = DEFAULT_CACHE_MAX_MB)]
    pub cache_max_mb: u64,
}

#[derive(Args, Debug)]
pub struct HillshadeArgs {
    #[arg(long, value_name = "W,S,E,N")]
    pub bbox: String,
    /// Pixels of the longer side (64 to 4096).
    #[arg(long, value_name = "N", default_value_t = 1024)]
    pub size_px: u32,
    #[arg(long, value_name = "FILE")]
    pub out: PathBuf,
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    #[arg(long)]
    pub offline: bool,
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
    #[arg(long, value_name = "MIN", default_value_t = 15)]
    pub max_wall_minutes: u64,
    #[arg(long)]
    pub watch_stdin: bool,
    /// Cache size cap in MiB (0 = unlimited).
    #[arg(long, value_name = "MB", default_value_t = DEFAULT_CACHE_MAX_MB)]
    pub cache_max_mb: u64,
}

#[derive(Args, Debug)]
pub struct VerifyArgs {
    /// The pack folder.
    pub pack_dir: PathBuf,
    /// Machine-readable output: one JSON object on stdout.
    #[arg(long, value_enum)]
    pub progress: Option<ProgressMode>,
}

fn parse_floats(s: &str, n: usize, what: &str, shape: &str) -> Result<Vec<f64>, AreaError> {
    let v: Result<Vec<f64>, _> = s.split(',').map(|p| p.trim().parse::<f64>()).collect();
    match v {
        Ok(v) if v.len() == n => Ok(v),
        _ => Err(AreaError::usage(format!("{what} must be {shape} in decimal degrees, got '{s}'"), format!("example: {what} {}", if n == 4 { "29.877,50.052,29.9565,50.1035" } else { "49.23,28.47" }))),
    }
}

/// Resolve the area arguments to `(west, south, east, north)`.
/// West, south, east, north, and the optional local origin.
pub type ResolvedArea = ((f64, f64, f64, f64), Option<(f64, f64)>);

pub fn resolve_area(a: &AreaArgs) -> Result<ResolvedArea, AreaError> {
    let bbox = match (&a.bbox, &a.centre) {
        (Some(b), _) => {
            let v = parse_floats(b, 4, "--bbox", "W,S,E,N")?;
            (v[0], v[1], v[2], v[3])
        }
        (None, Some(c)) => {
            let v = parse_floats(c, 2, "--centre", "LAT,LON")?;
            if !a.size_km.is_finite() || a.size_km < area::MIN_SIZE_KM || a.size_km > area::MAX_SIZE_KM {
                return Err(AreaError::usage(
                    format!("--size-km {} is outside the allowed range {}-{} km per side", a.size_km, area::MIN_SIZE_KM, area::MAX_SIZE_KM),
                    "choose a size between 1 and 12 km",
                ));
            }
            area::bbox_from_centre(v[0], v[1], a.size_km)
        }
        (None, None) => {
            return Err(AreaError::usage(
                "no area given",
                "pass --bbox W,S,E,N or --centre LAT,LON [--size-km N]",
            ));
        }
    };
    area::check_bbox(bbox.0, bbox.1, bbox.2, bbox.3)?;
    let origin = match &a.origin {
        Some(o) => {
            let v = parse_floats(o, 2, "--origin", "LON,LAT")?;
            Some((v[0], v[1]))
        }
        None => None,
    };
    Ok((bbox, origin))
}

pub fn report_error(rep: &dyn Reporter, e: &AreaError) {
    rep.finish(&e.to_json(), &format!("error: {e}"));
}

/// Run with real network, real clock. Returns the process exit code.
pub fn main_with_args(args: Vec<String>) -> i32 {
    run(args, &UreqFetcher::new(), &SystemClock::new())
}

/// Run with injected network and clock (tests). Returns the process exit code.
pub fn run(args: Vec<String>, fetcher: &dyn Fetcher, clock: &dyn Clock) -> i32 {
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            return code;
        }
    };
    match cli.command {
        Command::Build(a) => run_build(a, fetcher, clock),
        Command::Plan(a) => run_plan(a),
        Command::Viewport(a) => run_viewport(a, fetcher, clock),
        Command::Hillshade(a) => run_hillshade(a, fetcher, clock),
        Command::Verify(a) => run_verify(a),
        Command::Imagery(a) => run_imagery(a, fetcher, clock),
        Command::Extract(c) => run_extract(c),
        Command::Cache(c) => run_cache(c),
    }
}

fn reporter_for(mode: Option<ProgressMode>) -> Box<dyn Reporter> {
    if mode == Some(ProgressMode::Json) { Box::new(JsonReporter) } else { Box::new(HumanReporter) }
}

fn run_plan(a: PlanArgs) -> i32 {
    let go = || -> Result<(), AreaError> {
        let (bbox, origin) = resolve_area(&a.area)?;
        let plan = area::plan_area(bbox, origin)?;
        let cache = a.cache_dir.as_ref().map(Cache::new);
        let (v, text) = area::plan_report(&plan, cache.as_ref());
        if a.json {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
        } else {
            print!("{text}");
        }
        Ok(())
    };
    match go() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            e.exit_code()
        }
    }
}

fn run_verify(a: VerifyArgs) -> i32 {
    let rep = reporter_for(a.progress);
    match pack::verify_pack(&a.pack_dir) {
        Ok(r) => {
            let human = format!(
                "ok: {} ({}) {} chunks, {} entities, {} route(s), {} air path(s), {} stop(s), map layers {} areas / {} lines / {} trees; content hash {}",
                r.exercise_id, r.kind, r.chunks, r.entities, r.routes, r.air_paths, r.stops, r.layer_areas, r.layer_lines, r.layer_trees, r.content_hash
            );
            rep.finish(
                &json!({"step": "done", "detail": human, "done": 1, "total": 1, "exercise_id": r.exercise_id,
                        "content_hash": r.content_hash, "chunks": r.chunks, "entities": r.entities,
                        "routes": r.routes, "air_paths": r.air_paths, "stops": r.stops,
                        "layer_areas": r.layer_areas, "layer_lines": r.layer_lines, "layer_trees": r.layer_trees}),
                &human,
            );
            if a.progress != Some(ProgressMode::Json) {
                println!("{human}");
            }
            0
        }
        Err(e) => {
            report_error(rep.as_ref(), &e);
            1
        }
    }
}

fn run_build(a: BuildArgs, fetcher: &dyn Fetcher, clock: &dyn Clock) -> i32 {
    let rep = reporter_for(a.progress);
    let (bbox, origin) = match resolve_area(&a.area) {
        Ok(v) => v,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            return e.exit_code();
        }
    };
    let cache_dir = a.cache_dir.clone().unwrap_or_else(|| PathBuf::from("gor-area-cache").join(&a.id));
    let out = a.out.clone().unwrap_or_else(|| PathBuf::from(&a.id));
    let cancel = Cancel::new(Some(Cache::new(&cache_dir).cancel_path()));
    if a.watch_stdin {
        let flag = cancel.flag();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let mut stdin = std::io::stdin().lock();
            loop {
                match std::io::Read::read(&mut stdin, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
    }
    let mut cfg = NetConfig {
        max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60),
        cache_max_mb: a.cache_max_mb,
        ..NetConfig::default()
    };
    if !a.mirror.is_empty() {
        cfg.mirrors = a.mirror.clone();
    }
    let imagery = match a.imagery.then(|| a.scene.params()).transpose() {
        Ok(v) => v,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            return e.exit_code();
        }
    };
    if !a.imagery && !a.scene.is_default() {
        let e = AreaError::usage("--max-cloud, --date-range and --scenes choose the satellite scenes", "add --imagery to build with a satellite image");
        report_error(rep.as_ref(), &e);
        return e.exit_code();
    }
    let extract_root = extract_root(a.extract_dir.as_ref(), &cache_dir);
    let (ex, mode) = match extract::select(a.source.choice(), &extract_root, rep.as_ref()) {
        Ok(v) => v,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            return e.exit_code();
        }
    };
    let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline).with_extract(ex.as_ref(), mode);
    let opts = BuildOptions {
        id: a.id.clone(),
        title: a.title.clone(),
        bbox,
        origin,
        out,
        cache_dir,
        offline: a.offline,
        max_buildings: a.max_buildings,
        layers: !a.no_layers,
        ground_correction: !a.surface_terrain,
        replace: a.replace,
        retrieved: a.retrieved.clone(),
        imagery,
    };
    let started = clock.elapsed();
    match build::build(&opts, &net) {
        Ok(o) => {
            let secs = (clock.elapsed() - started).as_secs_f64();
            let human = format!(
                "done: {} ({} entities, route {}, air path {}); summary {}; downloaded {:.1} MB in {} request(s), {} retries, {:.0} s",
                o.pack_dir.display(),
                o.summary["counts"]["entities"],
                if o.has_route { "yes" } else { "no" },
                if o.has_air_path { "yes" } else { "no" },
                o.summary_path.display(),
                o.stats.bytes_down as f64 / 1e6,
                o.stats.requests,
                o.stats.retries,
                secs
            );
            rep.finish(
                &json!({
                    "step": "done", "detail": o.pack_dir.display().to_string(), "done": 1, "total": 1,
                    "pack": o.pack_dir.display().to_string(), "summary": o.summary_path.display().to_string(),
                    "content_hash": o.content_hash, "has_route": o.has_route, "has_air_path": o.has_air_path,
                    "downloaded_bytes": o.stats.bytes_down, "requests": o.stats.requests, "retries": o.stats.retries,
                    "mirrors": o.stats.mirror_by_class,
                    "cache_hits": o.stats.cache_hits, "cache_downloads": o.stats.cache_downloads,
                    "cache_evicted_files": o.stats.cache_evicted_files, "cache_evicted_bytes": o.stats.cache_evicted_bytes,
                    "osm_source": o.summary["osm_source"],
                    "layers_bytes": o.summary["layers_bytes"],
                    "imagery": o.summary["imagery"],
                }),
                &human,
            );
            0
        }
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}

fn run_imagery(a: ImageryArgs, fetcher: &dyn Fetcher, clock: &dyn Clock) -> i32 {
    let rep = reporter_for(a.progress);
    let go = || -> Result<(), AreaError> {
        let mut params = a.scene.params()?;
        if a.file.is_some() && a.attribution.is_none() {
            return Err(AreaError::usage("--file needs --attribution", "pass the credit line the imagery's licence asks for, e.g. --attribution \"(c) 2026 Example Survey Ltd\""));
        }
        if a.file.is_none() && (a.attribution.is_some() || a.acquired.is_some()) {
            return Err(AreaError::usage("--attribution and --acquired describe a --file", "add --file <GeoTIFF>, or leave them out for Sentinel-2"));
        }
        if a.file.is_some() && !a.scene.is_default() {
            return Err(AreaError::usage("--max-cloud, --date-range and --scenes choose Sentinel-2 scenes; they do not apply to --file", "leave them out with --file"));
        }
        if let Some(g) = a.gsd_m
            && a.file.is_none()
        {
            if !(g.is_finite() && (1.0..=100.0).contains(&g)) {
                return Err(AreaError::usage(format!("--gsd-m {g} is out of range for Sentinel-2"), "use 1 to 100 m, e.g. --gsd-m 5 (the bands are 10 m)"));
            }
            params.gsd_mm = (g * 1000.0).round() as u32;
        }
        if let Some(d) = &a.retrieved
            && crate::imagery::DateRange::parse(&format!("{d}/{d}")).is_err()
        {
            return Err(AreaError::usage(format!("--retrieved must be a YYYY-MM-DD date, got '{d}'"), "example: --retrieved 2026-11-29"));
        }
        let cache_dir = a.cache_dir.clone().unwrap_or_else(|| PathBuf::from("gor-area-cache").join("imagery"));
        let cancel = Cancel::new(Some(Cache::new(&cache_dir).cancel_path()));
        if a.watch_stdin {
            watch_stdin(&cancel);
        }
        let mut cfg = NetConfig {
            max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60),
            cache_max_mb: a.cache_max_mb,
            ..NetConfig::default()
        };
        if let Some(u) = &a.stac_url {
            cfg.stac_url = u.clone();
        }
        let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline || a.file.is_some());
        let started = clock.elapsed();
        let o = match &a.file {
            Some(file) => {
                let fo = crate::userimagery::FileOptions {
                    pack: a.pack.clone(),
                    file: file.clone(),
                    attribution: a.attribution.clone().unwrap_or_default(),
                    gsd_m: a.gsd_m,
                    acquired: a.acquired.clone(),
                    summary: a.summary.clone(),
                    retrieved: a.retrieved.clone(),
                };
                crate::userimagery::add_file_to_pack(&fo, &net)?
            }
            None => {
                let opts = crate::imagery::AddOptions { pack: a.pack.clone(), cache_dir, params, summary: a.summary.clone(), retrieved: a.retrieved.clone() };
                crate::imagery::add_to_pack(&opts, &net)?
            }
        };
        let secs = (clock.elapsed() - started).as_secs_f64();
        let human = format!(
            "done: {} now has imagery {} ({}, {}% cloud): {} x {} px at {} m, imagery.png {:.2} MB; content hash {}; summary {}; downloaded {:.1} MB in {} request(s), {} retries, {:.0} s",
            o.pack_dir.display(),
            o.meta.scene_id,
            o.meta.acquired,
            o.meta.cloud_cover_pct,
            o.width_px,
            o.height_px,
            crate::imagery::metres(o.meta.gsd_mm),
            o.png_bytes as f64 / 1e6,
            o.content_hash,
            o.summary_path.as_ref().map_or_else(|| "(none found)".to_string(), |p| p.display().to_string()),
            o.stats.bytes_down as f64 / 1e6,
            o.stats.requests,
            o.stats.retries,
            secs
        );
        rep.finish(
            &json!({
                "step": "done", "detail": o.pack_dir.display().to_string(), "done": 1, "total": 1,
                "pack": o.pack_dir.display().to_string(), "content_hash": o.content_hash,
                "summary": o.summary_path.as_ref().map(|p| p.display().to_string()),
                "imagery": o.summary_block,
                "downloaded_bytes": o.stats.bytes_down, "requests": o.stats.requests, "retries": o.stats.retries,
                "cache_hits": o.stats.cache_hits, "cache_downloads": o.stats.cache_downloads,
            }),
            &human,
        );
        Ok(())
    };
    match go() {
        Ok(()) => 0,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}

fn watch_stdin(cancel: &Cancel) {
    let flag = cancel.flag();
    std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut stdin = std::io::stdin().lock();
        while matches!(std::io::Read::read(&mut stdin, &mut buf), Ok(n) if n > 0) {}
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
}

fn parse_bbox(s: &str) -> Result<(f64, f64, f64, f64), AreaError> {
    let v = parse_floats(s, 4, "--bbox", "W,S,E,N")?;
    Ok((v[0], v[1], v[2], v[3]))
}

fn run_viewport(a: ViewportArgs, fetcher: &dyn Fetcher, clock: &dyn Clock) -> i32 {
    let rep = reporter_for(a.progress);
    let json_mode = a.progress == Some(ProgressMode::Json);
    let go = || -> Result<(), AreaError> {
        let bbox = parse_bbox(&a.bbox)?;
        let cache_dir = a.cache_dir.clone().unwrap_or_else(|| PathBuf::from("gor-area-cache").join("map"));
        let cache = Cache::new(&cache_dir);
        let cancel = Cancel::new(Some(cache.cancel_path()));
        if a.watch_stdin {
            watch_stdin(&cancel);
        }
        let mut cfg = NetConfig {
            max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60),
            cache_max_mb: a.cache_max_mb,
            ..NetConfig::default()
        };
        if !a.mirror.is_empty() {
            cfg.mirrors = a.mirror.clone();
        }
        let (ex, mode) = extract::select(a.source.choice(), &extract_root(a.extract_dir.as_ref(), &cache_dir), rep.as_ref())?;
        let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline).with_extract(ex.as_ref(), mode);
        let req = crate::viewport::ViewportRequest { bbox, zoom_km: a.zoom_km, max_buildings: a.max_buildings };
        let v = crate::viewport::viewport_data(&net, &cache, &req)?;
        let st = net.stats();
        let cache_info = json!({"hits": st.cache_hits, "downloads": st.cache_downloads, "extract_tiles": st.extract_served,
                                "evicted_files": st.cache_evicted_files, "evicted_bytes": st.cache_evicted_bytes});
        let mut text = serde_json::to_string(&v).expect("a Value serialises");
        text.push('\n');
        match &a.out {
            Some(p) => {
                crate::net::write_bytes("viewport", p, text.as_bytes())?;
                rep.finish(&json!({"step": "done", "detail": p.display().to_string(), "done": 1, "total": 1, "out": p.display().to_string(), "counts": v["counts"], "cache": cache_info, "source": v["source"]}), &format!("done: {} (tiles: {} cached, {} downloaded)", p.display(), st.cache_hits, st.cache_downloads));
            }
            None if json_mode => rep.finish(&json!({"step": "done", "detail": "viewport", "done": 1, "total": 1, "result": v, "cache": cache_info}), "done"),
            None => print!("{text}"),
        }
        Ok(())
    };
    match go() {
        Ok(()) => 0,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}

fn run_hillshade(a: HillshadeArgs, fetcher: &dyn Fetcher, clock: &dyn Clock) -> i32 {
    let rep = reporter_for(a.progress);
    let go = || -> Result<(), AreaError> {
        let bbox = parse_bbox(&a.bbox)?;
        let cache_dir = a.cache_dir.clone().unwrap_or_else(|| PathBuf::from("gor-area-cache").join("map"));
        let cache = Cache::new(&cache_dir);
        let cancel = Cancel::new(Some(cache.cancel_path()));
        if a.watch_stdin {
            watch_stdin(&cancel);
        }
        let cfg = NetConfig { max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60), cache_max_mb: a.cache_max_mb, ..NetConfig::default() };
        let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline);
        let (png, (w, h)) = crate::viewport::hillshade_png(&net, &cache, bbox, a.size_px)?;
        crate::net::write_bytes("hillshade", &a.out, &png)?;
        net.finish_cache(&cache);
        let e7s = [bbox.0, bbox.1, bbox.2, bbox.3].map(|v| (v * 1e7).round() as i64);
        rep.finish(
            &json!({"step": "done", "detail": a.out.display().to_string(), "done": 1, "total": 1, "out": a.out.display().to_string(),
                    "width_px": w, "height_px": h, "bbox_e7": e7s}),
            &format!("done: {} ({w} x {h} px)", a.out.display()),
        );
        Ok(())
    };
    match go() {
        Ok(()) => 0,
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}

fn extract_root(explicit: Option<&PathBuf>, cache_dir: &std::path::Path) -> PathBuf {
    explicit.cloned().or_else(|| std::env::var_os("GOR_EXTRACT_DIR").map(PathBuf::from)).unwrap_or_else(|| cache_dir.to_path_buf())
}

fn run_cache(c: CacheCmd) -> i32 {
    let go = || -> Result<(), AreaError> {
        match c {
            CacheCmd::Status(a) => {
                let st = CacheManager::new(&a.cache_dir, a.cache_max_mb).status();
                if a.json {
                    println!("{}", serde_json::to_string_pretty(&st).expect("json"));
                } else {
                    println!("cache {} (cap {} MiB, {:.1} MiB evictable)", a.cache_dir.display(), a.cache_max_mb, st["evictable_bytes"].as_f64().unwrap_or(0.0) / 1_048_576.0);
                    for k in CacheKind::ALL {
                        let v = &st["kinds"][k.name()];
                        println!(
                            "  {:<9} {:>7} file(s) {:>10.2} MiB  oldest use {}  newest use {}",
                            k.name(),
                            v["files"],
                            v["bytes"].as_f64().unwrap_or(0.0) / 1_048_576.0,
                            v["oldest_use"].as_str().unwrap_or("-"),
                            v["newest_use"].as_str().unwrap_or("-")
                        );
                    }
                }
            }
            CacheCmd::Clear(a) => {
                let kind = match &a.kind {
                    None => None,
                    Some(k) => Some(CacheKind::parse(k).ok_or_else(|| AreaError::usage(format!("unknown cache kind '{k}'"), "use dem, osm, viewport, imagery or extract"))?),
                };
                let ev = CacheManager::new(&a.cache_dir, 0).clear(kind, a.older_than_days)?;
                println!("deleted {} file(s), {:.2} MiB", ev.files, ev.bytes as f64 / 1_048_576.0);
            }
        }
        Ok(())
    };
    match go() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            e.exit_code()
        }
    }
}

fn run_extract(c: ExtractCmd) -> i32 {
    match c {
        ExtractCmd::Info(a) => match extract::ExtractIndex::open(&a.cache_dir) {
            Ok(ix) => {
                let m = &ix.manifest;
                println!(
                    "{}\n  source {} ({} bytes, md5 {})\n  OSM data as of {}\n  {} tile(s), {} tile file(s)\n  coverage (1e-7 deg W,S,E,N): {:?}\n  stats {}",
                    ix.dir().display(), m.source_file, m.source_bytes, m.source_md5, m.osm_timestamp, m.tiles, m.tile_files, m.coverage_e7, m.stats
                );
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                e.exit_code()
            }
        },
        ExtractCmd::Index(a) => run_extract_index(a),
        ExtractCmd::Download(a) => run_extract_download(a),
    }
}

fn run_extract_index(a: ExtractIndexArgs) -> i32 {
    let rep = reporter_for(a.progress);
    let cancel = Cancel::new(Some(a.cache_dir.join("cancel")));
    if a.watch_stdin {
        watch_stdin(&cancel);
    }
    let mut opts = extract::index::IndexOptions::new(&a.pbf, &a.cache_dir);
    opts.spill_nodes = a.spill_nodes;
    match extract::index::build_index(&opts, &cancel, rep.as_ref()) {
        Ok(r) => {
            let human = format!(
                "indexed {} in {:.0} s: {} tile(s), {} file(s), {:.1} MB index (OSM data as of {})",
                a.pbf.display(),
                r.seconds,
                r.tiles,
                r.tile_files,
                r.index_bytes as f64 / 1e6,
                r.osm_timestamp
            );
            rep.finish(
                &json!({"step": "done", "detail": r.index_dir.display().to_string(), "done": 1, "total": 1,
                        "index_dir": r.index_dir.display().to_string(), "osm_timestamp": r.osm_timestamp,
                        "tiles": r.tiles, "tile_files": r.tile_files, "index_bytes": r.index_bytes, "seconds": r.seconds,
                        "nodes_scanned": r.nodes_scanned, "needed_nodes": r.needed_nodes, "ways_kept": r.ways_kept,
                        "relations_kept": r.relations_kept, "spill_runs": r.spill_runs, "pbf_md5": r.pbf_md5}),
                &human,
            );
            0
        }
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}

fn run_extract_download(a: ExtractDownloadArgs) -> i32 {
    use crate::extract::download as dl;
    let rep = reporter_for(a.progress);
    let dest = a.dest.clone().unwrap_or_else(|| PathBuf::from("gor-area-cache").join("extract-src"));
    let cancel = Cancel::new(Some(dest.join("cancel")));
    if a.watch_stdin {
        watch_stdin(&cancel);
    }
    let result = match &a.file {
        Some(f) => dl::register(f, &dest, rep.as_ref()),
        None => {
            let url = a.url.clone().unwrap_or_else(|| format!("https://download.geofabrik.de/{}-latest.osm.pbf", a.region.trim_matches('/')));
            let mut o = dl::DownloadOptions::new(url, &dest);
            o.confirmed = a.yes;
            dl::download(&o, &dl::UreqDownloader::new(), &dl::system_free_bytes, &SystemClock::new(), &cancel, rep.as_ref())
        }
    };
    match result {
        Ok(r) => {
            let human = format!(
                "ready: {} ({:.0} MB, md5 {}, OSM data as of {}); downloaded {:.1} MB this run",
                r.pbf.display(),
                r.bytes as f64 / 1e6,
                r.md5,
                r.osm_timestamp,
                r.downloaded as f64 / 1e6
            );
            rep.finish(
                &json!({"step": "done", "detail": r.pbf.display().to_string(), "done": 1, "total": 1, "pbf": r.pbf.display().to_string(),
                        "bytes": r.bytes, "md5": r.md5, "osm_timestamp": r.osm_timestamp, "downloaded_bytes": r.downloaded, "resumed_from": r.resumed_from}),
                &human,
            );
            0
        }
        Err(e) => {
            report_error(rep.as_ref(), &e);
            e.exit_code()
        }
    }
}
