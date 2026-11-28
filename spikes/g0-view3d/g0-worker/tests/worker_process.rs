//! Drives the real `g0-worker.exe` over its pipes. A hidden window is created per test; nothing
//! appears on screen. Run with `-- --nocapture --test-threads=1` to read the measurements.

mod common;

use std::time::{Duration, Instant};

use common::{Client, distinct_colours, render, save_png};
use g0_proto::terrain;
use g0_proto::{Camera, DebugOp, Request, Response};

const DRONE: [f64; 3] = [180.0, -120.0, 40.0];

fn closeup() -> Camera {
    Camera { lookat: DRONE, distance: 20.0, azimuth: 60.0, elevation: -20.0 }
}

fn hello(client: &mut Client) -> g0_proto::Hello {
    match client.call(&Request::Hello) {
        Response::Hello(h) => h,
        other => panic!("expected Hello, got {other:?}\nstderr:\n{}", client.stderr_text()),
    }
}

fn frame(client: &mut Client, w: u32, h: u32, camera: Camera, tick: u64) -> (g0_proto::FrameHead, Vec<u8>) {
    match client.call(&render(w, h, camera, DRONE, tick)) {
        Response::Frame { head, payload } => (head, payload[g0_proto::wire::FRAME_HEAD_LEN..].to_vec()),
        other => panic!("expected Frame, got {other:?}\nstderr:\n{}", client.stderr_text()),
    }
}

fn pick(client: &mut Client, x: f64, y: f64) -> Option<g0_proto::PickHit> {
    match client.call(&Request::Pick { norm_x: x, norm_y: y }) {
        Response::Pick(hit) => hit,
        other => panic!("expected Pick, got {other:?}"),
    }
}

fn basic_session(backend: &str) {
    let t0 = Instant::now();
    let spawn_unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let mut client = Client::spawn(&[("GOR_3D_BACKEND", backend)]);
    let h = hello(&mut client);
    println!("[{backend}] spawn -> Hello in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    println!("[{backend}] spawned at unix_ms={spawn_unix_ms}; worker says: {:?}", client.stderr_text());
    println!("[{backend}] {h:#?}");
    assert_eq!(h.mujoco_version, "3.17.0");
    assert!(!h.gl_renderer.is_empty());

    let (head, rgb) = frame(&mut client, 1280, 800, closeup(), 1);
    assert_eq!((head.width, head.height, head.tick), (1280, 800, 1));
    assert_eq!(head.drone_xpos, DRONE);
    assert_eq!(rgb.len(), 1280 * 800 * 3);
    let colours = distinct_colours(&rgb);
    let path = save_png(&format!("{}_closeup.png", &backend[..3]), 1280, 800, &rgb);
    println!("[{backend}] close-up: {colours} distinct sampled colours, saved {}", path.display());
    assert!(colours > 20, "frame looks blank");

    let centre = pick(&mut client, 0.5, 0.5).expect("centre hits something");
    println!("[{backend}] pick centre -> {centre:?}");
    assert_eq!(centre.body, "drone");
    let corner = pick(&mut client, 0.02, 0.98);
    println!("[{backend}] pick bottom-left corner -> {corner:?}");
    assert!(corner.as_ref().is_none_or(|c| c.geom == "terrain"));
    let sky = pick(&mut client, 0.02, 0.02);
    println!("[{backend}] pick top-left corner -> {sky:?}");

    // Overview of the whole tile from the south, 3.6 km out.
    let overview = Camera { lookat: [0.0, 0.0, 0.0], distance: 3600.0, azimuth: 90.0, elevation: -35.0 };
    let (_, rgb) = frame(&mut client, 1280, 800, overview, 2);
    let path = save_png(&format!("{}_overview.png", &backend[..3]), 1280, 800, &rgb);
    println!("[{backend}] overview: {} distinct sampled colours, saved {}", distinct_colours(&rgb), path.display());

    assert!(matches!(client.call(&Request::Quit), Response::Bye));
    let status = client.wait(Duration::from_secs(5)).expect("worker exits after Quit");
    assert!(status.success(), "{status:?}");
}

#[test]
fn wrapper_backend_session() {
    basic_session("wrapper");
}

#[test]
fn raw_backend_session() {
    basic_session("raw");
}

#[test]
fn worker_exits_when_stdin_closes() {
    for backend in ["wrapper", "raw"] {
        let mut client = Client::spawn(&[("GOR_3D_BACKEND", backend)]);
        hello(&mut client);
        frame(&mut client, 1280, 800, closeup(), 1);
        let t = Instant::now();
        client.close_stdin();
        let status = client.wait(Duration::from_secs(5)).expect("worker exits when its stdin closes");
        println!("[{backend}] stdin closed -> exit {:?} after {:.0} ms", status.code(), t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(status.code(), Some(0));
        assert!(client.stderr_text().contains("stdin closed"));
    }
}

#[test]
fn hung_worker_still_exits_when_stdin_closes() {
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "timeout")]);
    hello(&mut client);
    client.send(&render(1280, 800, closeup(), DRONE, 1));
    std::thread::sleep(Duration::from_millis(500));
    assert!(client.wait(Duration::ZERO).is_none(), "the hung worker is still alive");
    client.close_stdin();
    let status = client.wait(Duration::from_secs(5)).expect("a hung worker exits when its stdin closes");
    assert_eq!(status.code(), Some(0));
}

#[test]
fn raw_backend_renders_any_size() {
    let mut client = Client::spawn(&[("GOR_3D_BACKEND", "raw")]);
    let h = hello(&mut client);
    println!("offscreen buffer at start: {}x{}", h.off_width, h.off_height);
    let sizes = [(640u32, 400u32), (1001, 701), (1920, 1080), (2560, 1440), (3840, 2160), (333, 777), (1280, 800)];
    for (i, (w, h)) in sizes.into_iter().enumerate() {
        let (first, _) = frame(&mut client, w, h, closeup(), i as u64);
        let (second, rgb) = frame(&mut client, w, h, closeup(), i as u64);
        let hit = pick(&mut client, 0.5, 0.5).expect("centre hits the drone");
        println!(
            "{w}x{h}: first frame {:.1} ms (includes any buffer growth), next frame {:.1} ms, centre pick -> {}",
            first.handle_ms, second.handle_ms, hit.body
        );
        assert_eq!(rgb.len(), (w * h * 3) as usize);
        assert!(distinct_colours(&rgb) > 20);
        assert_eq!(hit.body, "drone");
        if (w, h) == (333, 777) {
            save_png("raw_333x777.png", w, h, &rgb);
        }
    }
}

#[test]
fn wrapper_backend_has_a_fixed_size() {
    let mut client = Client::spawn(&[("GOR_3D_BACKEND", "wrapper"), ("GOR_3D_SIZE", "640x400")]);
    hello(&mut client);
    frame(&mut client, 640, 400, closeup(), 1);
    match client.call(&render(800, 600, closeup(), DRONE, 2)) {
        Response::Error { fatal: false, message } => println!("wrapper, other size -> {message}"),
        other => panic!("{other:?}"),
    }
    match client.call(&Request::Debug { op: DebugOp::SecondRenderer }) {
        Response::DebugResult(text) => {
            println!("wrapper, second renderer -> {text}");
            assert!(text.contains("Err"), "a second MjRenderer was expected to fail");
        }
        other => panic!("{other:?}"),
    }
    // The first renderer must have survived the failed attempt.
    frame(&mut client, 640, 400, closeup(), 3);
}

#[test]
fn edit_rebuild_depth_and_heights() {
    for backend in ["wrapper", "raw"] {
        let mut client = Client::spawn(&[("GOR_3D_BACKEND", backend)]);
        hello(&mut client);
        let view = Camera { lookat: [300.0, -500.0, 0.0], distance: 1500.0, azimuth: 90.0, elevation: -40.0 };
        let (_, before) = frame(&mut client, 1280, 800, view, 1);

        let inside = terrain::node_xy(193, 60, 110);
        let probe = |client: &mut Client| match client.call(&Request::ProbeHeights { points: vec![inside] }) {
            Response::Heights(h) => h[0].hfield_z,
            other => panic!("{other:?}"),
        };
        let z0 = probe(&mut client);
        let ack = client.call(&Request::EditHfield { row0: 40, col0: 90, rows: 40, cols: 40, delta_m: 40.0 });
        let z1 = probe(&mut client);
        let (after_head, after) = frame(&mut client, 1280, 800, view, 2);
        let changed = before.chunks_exact(3).zip(after.chunks_exact(3)).filter(|(a, b)| a != b).count();
        println!(
            "[{backend}] edit 40x40 +40 m: {ack:?}; height {z0:.3} -> {z1:.3}; next frame {:.1} ms; {changed} pixels changed",
            after_head.handle_ms
        );
        save_png(&format!("{}_edit_before.png", &backend[..3]), 1280, 800, &before);
        save_png(&format!("{}_edit_after.png", &backend[..3]), 1280, 800, &after);
        assert!((z1 - z0 - 40.0).abs() < 1e-3);
        assert!(changed > 2000, "the edit is not visible ({changed} pixels changed)");

        for samples in [129u32, 193, 257, 193] {
            let ack = client.call(&Request::RebuildScene { samples });
            let (head, rgb) = frame(&mut client, 1280, 800, view, 3);
            println!("[{backend}] {ack:?}; first frame after {:.1} ms", head.handle_ms);
            assert!(distinct_colours(&rgb) > 20);
            // A rebuild starts from the generator again: the edit is gone.
            assert!((probe(&mut client) - z0).abs() < 0.2);
        }

        match client.call(&Request::DepthTopDown { grid: 32, eye_height: 4500.0, near_m: 0.0 }) {
            Response::Depth { render_ms, eye, grid, samples } => {
                let valid: Vec<_> =
                    samples.iter().filter(|s| s.z.is_finite() && s.x.abs() < 1500.0 && s.y.abs() < 1500.0).collect();
                let hi = valid.iter().max_by(|a, b| a.z.total_cmp(&b.z)).unwrap();
                let lo = valid.iter().min_by(|a, b| a.z.total_cmp(&b.z)).unwrap();
                let worst = valid
                    .iter()
                    .map(|s| (s.z as f64 - terrain::height(s.x as f64, s.y as f64)).abs())
                    .fold(0.0, f64::max);
                println!(
                    "[{backend}] depth top-down {grid}x{grid} from {eye:?} in {render_ms:.1} ms: {} samples on the tile, \
                     highest {hi:?}, lowest {lo:?}, max |depth height - generator| = {worst:.2} m",
                    valid.len()
                );
                assert!(hi.x > 0.0 && hi.y > 0.0, "hill must be north-east");
                assert!(lo.x < 0.0 && lo.y < 0.0, "valley must be south-west");
            }
            other => panic!("{other:?}"),
        }
    }
}
