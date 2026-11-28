//! `g0-host`: one eframe (wgpu) window that shows frames rendered by a separate `g0-worker`
//! process. This binary does not link MuJoCo.
//!
//! ```text
//! g0-host [--auto SECONDS] [--size WxH[,WxH...]] [--backend wrapper|raw]
//!         [--transport pipe|shm|shm-direct] [--fault abort|timeout|bad-gl|missing-dll]
//!         [--tag NAME] [--matrix] [--bench-only] [--idle SECONDS] [--no-vsync]
//!         [--msaa N] [--shadows] [--out DIR] [--worker PATH] [--window WxH]
//! g0-host --probe-errors        (headless: what do MuJoCo errors do to the worker?)
//! ```
//!
//! `GOR_3D_FAULT` in the environment is honoured too: `abort`, `timeout` and `bad-gl` are read
//! by the worker itself, `missing-dll` is staged by the host.

mod app;
mod auto;
mod link;
mod probe;
mod win;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use crate::link::{Link, LinkConfig, Transport};

struct Args {
    auto: Option<f64>,
    sizes: Vec<(u32, u32)>,
    backend: String,
    transport: Transport,
    fault: Option<String>,
    tag: String,
    matrix: bool,
    bench_only: bool,
    idle: Option<f64>,
    no_vsync: bool,
    msaa: Option<u32>,
    shadows: bool,
    out_dir: PathBuf,
    worker: PathBuf,
    window: (f32, f32),
    probe_errors: bool,
    no_fly: bool,
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(|| format!("'{text}' is not WIDTHxHEIGHT"))?;
    match (w.trim().parse(), h.trim().parse()) {
        (Ok(w), Ok(h)) if w >= 16 && h >= 16 => Ok((w, h)),
        _ => Err(format!("'{text}' is not WIDTHxHEIGHT")),
    }
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        auto: None,
        sizes: Vec::new(),
        backend: "wrapper".into(),
        transport: Transport::Pipe,
        fault: std::env::var("GOR_3D_FAULT").ok().filter(|f| !f.is_empty()),
        tag: String::new(),
        matrix: false,
        bench_only: false,
        idle: None,
        no_vsync: false,
        msaa: None,
        shadows: false,
        // Spike convenience: results land next to the sources regardless of the current directory.
        out_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("out"),
        worker: link::default_worker_path(),
        window: (1180.0, 700.0),
        probe_errors: false,
        no_fly: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match flag.as_str() {
            "--auto" => args.auto = Some(value("--auto")?.parse().map_err(|_| "--auto needs seconds")?),
            "--size" => {
                args.sizes = value("--size")?.split(',').map(parse_size).collect::<Result<_, _>>()?;
            }
            "--backend" => {
                args.backend = value("--backend")?;
                if !["wrapper", "raw"].contains(&args.backend.as_str()) {
                    return Err("--backend is 'wrapper' or 'raw'".into());
                }
            }
            "--transport" => {
                args.transport = match value("--transport")?.as_str() {
                    "pipe" => Transport::Pipe,
                    "shm" => Transport::Shm,
                    "shm-direct" => Transport::ShmDirect,
                    other => return Err(format!("unknown transport '{other}'")),
                }
            }
            "--fault" => args.fault = Some(value("--fault")?),
            "--tag" => args.tag = format!("_{}", value("--tag")?),
            "--matrix" => args.matrix = true,
            "--bench-only" => args.bench_only = true,
            "--idle" => args.idle = Some(value("--idle")?.parse().map_err(|_| "--idle needs seconds")?),
            "--no-vsync" => args.no_vsync = true,
            "--msaa" => args.msaa = Some(value("--msaa")?.parse().map_err(|_| "--msaa needs a number")?),
            "--shadows" => args.shadows = true,
            "--out" => args.out_dir = PathBuf::from(value("--out")?),
            "--worker" => args.worker = PathBuf::from(value("--worker")?),
            "--window" => {
                let (w, h) = parse_size(&value("--window")?)?;
                args.window = (w as f32, h as f32);
            }
            "--probe-errors" => args.probe_errors = true,
            "--no-fly" => args.no_fly = true,
            "--help" | "-h" => return Err("see the module documentation at the top of g0-host/src/main.rs".into()),
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    if let Some(fault) = &args.fault
        && !["abort", "timeout", "bad-gl", "missing-dll", "abort-late", "timeout-late"].contains(&fault.as_str())
    {
        return Err(format!("unknown fault '{fault}'"));
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Must happen before any worker is spawned: children inherit the error mode.
    win::suppress_error_dialogs();

    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("g0-host: {message}");
            return ExitCode::from(2);
        }
    };

    // Unattended runs measure fixed sizes; an interactive run follows the panel unless told not to.
    let sizes = if args.sizes.is_empty() && args.auto.is_some() { vec![(1280, 800), (1920, 1080)] } else { args.sizes.clone() };
    let fixed_size = sizes.first().copied();
    let config = LinkConfig {
        worker_exe: args.worker.clone(),
        backend: args.backend.clone(),
        transport: args.transport,
        size: fixed_size.unwrap_or((1280, 800)),
        fault: args.fault.clone(),
        msaa: args.msaa,
        shadows: args.shadows,
        no_log_hook: false,
        start_flying: !args.no_fly,
        extra_env: Vec::new(),
        cwd: None,
        // The first start of a freshly built or freshly installed worker can sit in an
        // antivirus scan for tens of seconds before its main() even runs.
        hello_timeout: Duration::from_secs(90),
        render_timeout: Duration::from_secs(3),
        slow_timeout: Duration::from_secs(30),
    };

    if args.probe_errors {
        return ExitCode::from(probe::run(config, &args.out_dir) as u8);
    }

    let exit_code = Arc::new(AtomicI32::new(0));
    let link_slot: Arc<Mutex<Option<Link>>> = Arc::new(Mutex::new(None));
    let bridge = app::UiBridge::default();
    let auto_options = args.auto.map(|seconds| auto::AutoOptions {
        seconds,
        tag: args.tag.clone(),
        out_dir: args.out_dir.clone(),
        sizes: sizes.clone(),
        bench_only: args.bench_only,
        matrix: args.matrix,
        idle_seconds: args.idle.unwrap_or(if args.fault.is_some() { 0.0 } else { 3.0 }),
        expect_fault: args.fault.clone(),
    });

    let mut native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GOR G0 spike: eframe (wgpu) host + MuJoCo worker process")
            .with_inner_size([args.window.0, args.window.1]),
        ..Default::default()
    };
    if args.no_vsync {
        native.wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    }

    let (slot, code) = (link_slot.clone(), exit_code.clone());
    let result = eframe::run_native(
        "g0-host",
        native,
        Box::new(move |cc| {
            let link = Link::start(config, cc.egui_ctx.clone());
            *slot.lock().unwrap() = Some(link.clone());
            if let Some(options) = auto_options {
                auto::spawn(link.clone(), bridge.clone(), cc.egui_ctx.clone(), options, code);
            }
            Ok(Box::new(app::App::new(link, bridge, fixed_size)))
        }),
    );

    // Ask the worker to quit and see it gone. (If the host is killed instead, the worker
    // notices its stdin closing and exits by itself.)
    if let Some(link) = link_slot.lock().unwrap().take()
        && !link.shutdown_and_wait(Duration::from_secs(4))
    {
        eprintln!("g0-host: the worker did not confirm shutdown in time");
    }
    if let Err(e) = result {
        eprintln!("g0-host: eframe failed: {e}");
        return ExitCode::from(3);
    }
    ExitCode::from(exit_code.load(Ordering::SeqCst).clamp(0, 255) as u8)
}
