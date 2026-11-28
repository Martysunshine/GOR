//! The command line: `build`, `plan`, `verify`.

use crate::area::{self, DEFAULT_SIZE_KM};
use crate::build::{self, BuildOptions};
use crate::error::{AreaError, Cancel, Clock, HumanReporter, JsonReporter, Reporter, SystemClock};
use crate::net::{Cache, Fetcher, Net, NetConfig, UreqFetcher};
use crate::pack;
use crate::world::DEFAULT_MAX_BUILDINGS;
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
    /// Keep at most this many buildings (the ones nearest the route, the line and the centre).
    #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_BUILDINGS)]
    pub max_buildings: usize,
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
                "ok: {} ({}) {} chunks, {} entities, {} route(s), {} air path(s), {} stop(s); content hash {}",
                r.exercise_id, r.kind, r.chunks, r.entities, r.routes, r.air_paths, r.stops, r.content_hash
            );
            rep.finish(
                &json!({"step": "done", "detail": human, "done": 1, "total": 1, "exercise_id": r.exercise_id,
                        "content_hash": r.content_hash, "chunks": r.chunks, "entities": r.entities,
                        "routes": r.routes, "air_paths": r.air_paths, "stops": r.stops}),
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
    let mut cfg = NetConfig { max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60), ..NetConfig::default() };
    if !a.mirror.is_empty() {
        cfg.mirrors = a.mirror.clone();
    }
    let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline);
    let opts = BuildOptions {
        id: a.id.clone(),
        title: a.title.clone(),
        bbox,
        origin,
        out,
        cache_dir,
        offline: a.offline,
        max_buildings: a.max_buildings,
        replace: a.replace,
        retrieved: a.retrieved.clone(),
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
        let mut cfg = NetConfig { max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60), ..NetConfig::default() };
        if !a.mirror.is_empty() {
            cfg.mirrors = a.mirror.clone();
        }
        let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline);
        let req = crate::viewport::ViewportRequest { bbox, zoom_km: a.zoom_km, max_buildings: a.max_buildings };
        let v = crate::viewport::viewport_data(&net, &cache, &req)?;
        let mut text = serde_json::to_string(&v).expect("a Value serialises");
        text.push('\n');
        match &a.out {
            Some(p) => {
                crate::net::write_bytes("viewport", p, text.as_bytes())?;
                rep.finish(&json!({"step": "done", "detail": p.display().to_string(), "done": 1, "total": 1, "out": p.display().to_string(), "counts": v["counts"]}), &format!("done: {}", p.display()));
            }
            None if json_mode => rep.finish(&json!({"step": "done", "detail": "viewport", "done": 1, "total": 1, "result": v}), "done"),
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
        let cfg = NetConfig { max_wall: Duration::from_secs(a.max_wall_minutes.max(1) * 60), ..NetConfig::default() };
        let net = Net::new(fetcher, clock, &cancel, rep.as_ref(), cfg, a.offline);
        let (png, (w, h)) = crate::viewport::hillshade_png(&net, &cache, bbox, a.size_px)?;
        crate::net::write_bytes("hillshade", &a.out, &png)?;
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
