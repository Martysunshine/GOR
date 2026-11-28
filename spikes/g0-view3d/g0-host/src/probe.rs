//! `--probe-errors`: headless experiment answering "what does a real MuJoCo failure do to the
//! worker, and which failures can it survive?". Every case gets a fresh worker process.

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;
use g0_proto::{Camera, DebugOp, Request, Response};
use serde_json::{Value, json};

use crate::link::{Link, LinkConfig, Pose, Status};

struct Case {
    name: &'static str,
    op: Option<DebugOp>,
    log_hook: bool,
    env: &'static [(&'static str, &'static str)],
    backends: &'static [&'static str],
}

const BOTH: &[&str] = &["wrapper", "raw"];

const CASES: &[Case] = &[
    Case { name: "invalid MJCF (five variants)", op: Some(DebugOp::InvalidXml), log_hook: true, env: &[], backends: BOTH },
    Case { name: "mju_warning, log handler installed", op: Some(DebugOp::MjuWarning), log_hook: true, env: &[], backends: BOTH },
    Case { name: "mju_warning, MuJoCo default handler", op: Some(DebugOp::MjuWarning), log_hook: false, env: &[], backends: &["wrapper"] },
    Case { name: "mju_error, log handler installed", op: Some(DebugOp::MjuError), log_hook: true, env: &[], backends: BOTH },
    Case { name: "mju_error, MuJoCo default handler", op: Some(DebugOp::MjuError), log_hook: false, env: &[], backends: &["wrapper"] },
    Case { name: "100000x100000 offscreen buffer, log handler installed", op: Some(DebugOp::OversizeOffscreen), log_hook: true, env: &[], backends: BOTH },
    Case { name: "100000x100000 offscreen buffer, MuJoCo default handler", op: Some(DebugOp::OversizeOffscreen), log_hook: false, env: &[], backends: &["wrapper"] },
    Case { name: "second renderer in the same process", op: Some(DebugOp::SecondRenderer), log_hook: true, env: &[], backends: BOTH },
    Case { name: "frame larger than the offscreen buffer (4096x2304)", op: Some(DebugOp::RenderTooLarge), log_hook: true, env: &[], backends: BOTH },
    Case { name: "Rust panic in the worker", op: Some(DebugOp::Panic), log_hook: true, env: &[], backends: &["wrapper"] },
    Case { name: "real GL failure: OpenGL 9.9 compatibility context requested", op: None, log_hook: true, env: &[("GOR_3D_GL_VERSION", "9.9")], backends: &["raw"] },
];

fn wait_settled(link: &Link, timeout: Duration) -> Status {
    let end = Instant::now() + timeout;
    loop {
        let status = link.status();
        if status != Status::Starting || Instant::now() > end {
            return status;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn run(base: LinkConfig, out_dir: &Path) -> i32 {
    // Anything MuJoCo's default handler writes to "the current directory" lands here.
    let cwd = out_dir.join("errors_cwd");
    let _ = std::fs::remove_dir_all(&cwd);
    if let Err(e) = std::fs::create_dir_all(&cwd) {
        eprintln!("create {}: {e}", cwd.display());
        return 2;
    }
    let pose = Pose {
        camera: Camera { lookat: [0.0, 0.0, 0.0], distance: 800.0, azimuth: 90.0, elevation: -30.0 },
        drone: [0.0, 0.0, 60.0],
    };

    let mut results = Vec::new();
    for case in CASES {
        for &backend in case.backends {
            let config = LinkConfig {
                backend: backend.into(),
                fault: None,
                no_log_hook: !case.log_hook,
                extra_env: case.env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                cwd: Some(cwd.clone()),
                ..base.clone()
            };
            let link = Link::start(config, egui::Context::default());
            link.set_flying(false);
            let status = wait_settled(&link, Duration::from_secs(150));
            let mut row = json!({ "case": case.name, "backend": backend, "log_handler_installed": case.log_hook });

            if let Some(op) = case.op {
                if status != Status::Ready {
                    row["outcome"] = json!(format!("worker did not start: {status:?}"));
                    results.push(row);
                    link.shutdown_and_wait(Duration::from_secs(3));
                    continue;
                }
                let warm = link.render_once(pose);
                let t = Instant::now();
                let reply = link.call(Request::Debug { op });
                let elapsed_ms = t.elapsed().as_secs_f64() * 1000.0;
                std::thread::sleep(Duration::from_millis(150));
                let after = link.status();
                let frame_after = if after == Status::Ready { Some(link.render_once(pose).map(|h| h.handle_ms)) } else { None };
                row["frame_before_ok"] = json!(warm.is_ok());
                row["reply"] = match &reply {
                    Ok(Response::DebugResult(text)) => json!({ "kind": "worker answered", "text": text }),
                    Ok(other) => json!({ "kind": "other reply", "text": format!("{other:?}") }),
                    Err(e) => json!({ "kind": "no reply", "host_error": e }),
                };
                row["reply_after_ms"] = json!(elapsed_ms);
                row["worker_alive_afterwards"] = json!(after == Status::Ready);
                row["frame_afterwards"] = match frame_after {
                    Some(Ok(ms)) => json!(format!("ok ({ms:.1} ms)")),
                    Some(Err(e)) => json!(format!("failed: {e}")),
                    None => Value::Null,
                };
            } else {
                row["worker_alive_afterwards"] = json!(status == Status::Ready);
            }

            let s = link.shared.lock().unwrap();
            if let Some(f) = &s.last_failure {
                row["host_shows"] = json!(format!("3D unavailable: {}", f.reason));
                row["worker_exit_code"] = json!(f.exit_code.map(|c| format!("0x{c:08X}")));
            }
            row["worker_stderr_tail"] = json!(s.stderr_tail.iter().rev().take(6).rev().cloned().collect::<Vec<_>>());
            drop(s);
            link.shutdown_and_wait(Duration::from_secs(3));

            // Did anything litter the working directory?
            let litter: Vec<Value> = std::fs::read_dir(&cwd)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| {
                    let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                    let _ = std::fs::remove_file(entry.path());
                    json!({ "file": entry.file_name().to_string_lossy(), "content": text.chars().take(400).collect::<String>() })
                })
                .collect();
            row["files_written_to_working_directory"] = json!(litter);
            eprintln!("[probe] {backend}: {} -> alive afterwards: {}", case.name, row["worker_alive_afterwards"]);
            results.push(row);
        }
    }

    let path = out_dir.join("g0_errors.json");
    let _ = std::fs::remove_dir_all(&cwd);
    match std::fs::write(&path, serde_json::to_string_pretty(&Value::Array(results)).unwrap_or_default()) {
        Ok(()) => {
            eprintln!("[probe] wrote {}", path.display());
            0
        }
        Err(e) => {
            eprintln!("[probe] could not write {}: {e}", path.display());
            2
        }
    }
}
