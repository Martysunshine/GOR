//! Starting the app: flags to window, script, worker and exit code.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::app_core::{AppConfig, AppCore, default_profile_dir};
use crate::cli::Cli;
use crate::gui::{GorApp, GuiOptions};
use crate::script::{Command, ScriptRunner, parse_script};
use crate::view3d::{ClientFactory, View3dClient};
use crate::win;
use crate::worker_client::{WorkerClient, WorkerConfig, find_worker_exe, probe};

/// The built-in script behind `--perf-script`.
pub const PERF_SCRIPT: &str = include_str!("../scripts/perf.script");

/// Build profile name for the perf record.
pub const BUILD: &str = if cfg!(debug_assertions) { "debug" } else { "release" };

/// `gor --probe-3d`: run the worker's self-test and say plainly whether 3D works here.
pub fn probe_3d(cli: &Cli) -> ExitCode {
    let exe = find_worker_exe(cli.worker.as_deref());
    match probe(&exe, Duration::from_secs(90)) {
        Ok(lines) => {
            println!("3D probe: OK ({})", exe.display());
            for line in lines.iter().skip(1) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(report) => {
            println!("3D probe: FAULT: {}", report.summary);
            if !report.detail.is_empty() {
                println!("  detail: {}", report.detail.replace('\n', "\n          "));
            }
            if !report.remedy.is_empty() {
                println!("  remedy: {}", report.remedy);
            }
            println!("  The 2D view and the headless runner keep working.");
            ExitCode::from(1)
        }
    }
}

fn load_script(cli: &Cli) -> Result<Option<Vec<(usize, Command)>>, ExitCode> {
    let (name, text) = if cli.perf_script {
        ("the built-in perf script".to_owned(), PERF_SCRIPT.to_owned())
    } else if let Some(path) = &cli.ui_script {
        match std::fs::read_to_string(path) {
            Ok(text) => (path.display().to_string(), text),
            Err(e) => {
                eprintln!("gor: cannot read the script {}: {e}", path.display());
                return Err(ExitCode::from(2));
            }
        }
    } else {
        return Ok(None);
    };
    match parse_script(&text) {
        Ok(steps) => Ok(Some(steps)),
        Err(errors) => {
            for e in &errors {
                eprintln!("gor: {name}:{}: {}", e.line, e.message);
            }
            Err(ExitCode::from(2))
        }
    }
}

/// Run the app; the returned code is the process exit code.
pub fn run(cli: Cli, main_started: Instant) -> ExitCode {
    // Child processes inherit the error mode: a broken worker must fail silently, with a code.
    win::suppress_error_dialogs();
    if cli.probe_3d {
        return probe_3d(&cli);
    }
    let steps = match load_script(&cli) {
        Ok(steps) => steps,
        Err(code) => return code,
    };
    let profile_dir = cli.profile_dir.clone().unwrap_or_else(default_profile_dir);
    let capture_dir = cli.capture_dir.clone().unwrap_or_else(|| profile_dir.join("captures"));
    let perf_out = cli.perf_out.clone().or_else(|| cli.perf_script.then(|| capture_dir.join("perf.json")));
    let script = steps.map(|steps| ScriptRunner::new(steps, capture_dir.clone()));
    let exit_code = Arc::new(AtomicI32::new(0));

    let config = AppConfig { assets: cli.assets.clone(), profile_dir: Some(profile_dir), no_3d: cli.no_3d, faults: None, area_tool: cli.area_tool.clone() };
    let worker_exe = find_worker_exe(cli.worker.as_deref());
    let options = GuiOptions {
        script,
        auto_exit: cli.auto_exit_secs.filter(|s| s.is_finite() && *s > 0.0).map(Duration::from_secs_f64),
        perf_out,
        main_started,
        exit_code: exit_code.clone(),
        build: BUILD,
    };

    // `GOR_WINDOW_SIZE=WxH` (points) opens the window at that size and lifts the 900 x 600 minimum
    // (a test hook for small and large windows; unset, nothing changes).
    let forced_size = std::env::var("GOR_WINDOW_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
    });
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GOR - Game of Robots - Bullet Proof")
            .with_inner_size(forced_size.unwrap_or([1360.0, 860.0]))
            .with_min_inner_size(if forced_size.is_some() { [200.0, 200.0] } else { [900.0, 600.0] }),
        ..Default::default()
    };
    let result = eframe::run_native(
        "gor",
        native,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            // Called the first time a 3D view is visible, and never with --no-3d.
            let factory: ClientFactory = Box::new(move || {
                let ctx = ctx.clone();
                let mut worker = WorkerConfig::new(worker_exe.clone());
                if let Some(secs) = std::env::var("GOR_3D_TIMEOUT_SECS").ok().and_then(|v| v.parse::<f64>().ok()).filter(|s| *s > 0.0) {
                    // Test hook: shorter watchdogs make the injected-fault runs quick.
                    worker.ping_timeout = Duration::from_secs_f64(secs);
                    worker.render_timeout = Duration::from_secs_f64(secs);
                }
                Box::new(WorkerClient::start(worker, move || ctx.request_repaint())) as Box<dyn View3dClient>
            });
            let core = AppCore::new(config, factory);
            Ok(Box::new(GorApp::new(cc, core, options)))
        }),
    );
    if let Err(e) = result {
        eprintln!("gor: the window could not be shown: {e}");
        return ExitCode::from(4);
    }
    ExitCode::from(u8::try_from(exit_code.load(Ordering::SeqCst)).unwrap_or(1))
}
