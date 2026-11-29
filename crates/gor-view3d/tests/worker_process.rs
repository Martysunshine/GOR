//! Drives the real `gor-view3d.exe` over its pipes. A hidden window is created per test; nothing
//! appears on screen. Run with `-- --nocapture --test-threads=1` to read the measurements; the
//! frames the tests render are left as PNG files in `target/tmp/gor-view3d-frames`.

mod common;

use std::time::{Duration, Instant};

use common::*;
use gor_core::geom::PosMm;
use gor_core::terrain::HeightPatch;
use gor_view3d::testscene::{
    DRONE_ID, DRONE_POS, SIDE, demo_neighbourhood, demo_patch, demo_scene_json_with_layers,
    demo_scene_json_with_photo, demo_snapshot, ground_m,
};
use gor_wire::fault::{EXIT_INIT_FAILED, EXIT_PROTOCOL, STATUS_FAIL_FAST};
use gor_wire::shm::Shm;
use gor_wire::{Camera, FrameTransport, PickKind, Request, Response, WIRE_VERSION};

fn assert_frame_ok(frame: &gor_wire::FrameReply, w: u32, h: u32) {
    assert_eq!((frame.head.width, frame.head.height), (w, h));
    assert_eq!(frame.head.transport, FrameTransport::Inline);
    assert_eq!(frame.pixels().len(), (w * h * 3) as usize);
    assert!(!blank(frame.pixels()), "{w}x{h} frame is blank");
}

#[test]
fn hello_load_render_pick_and_shutdown() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    let t0 = Instant::now();
    let h = client.hello();
    println!(
        "spawn -> HelloOk in {:.0} ms\n{h:#?}",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(h.wire_version, WIRE_VERSION);
    assert_eq!(h.mujoco_version, "3.17.0");
    assert_eq!(h.pid, client.child.id());
    assert!(!h.gl_renderer.is_empty());
    assert!(h.gl_profile.contains("compatibility"), "{}", h.gl_profile);
    assert!(h.gl_max_renderbuffer >= 4096);
    assert_eq!((h.max_side, h.max_pixels), (16384, 8192 * 8192));
    // The hidden window exists but is not visible, and is not the foreground window.
    assert!(
        h.notes.contains("shown=0"),
        "a user-visible window exists: {}",
        h.notes
    );
    assert!(
        h.notes.contains("foreground_window_is_worker=false"),
        "{}",
        h.notes
    );

    let loaded = client.load(1);
    println!("{loaded:?}");
    assert!(loaded.rebuilt && loaded.revision == 1);
    assert_eq!(loaded.hfield_samples, SIDE * SIDE);
    assert_eq!(loaded.n_vehicles, 1);
    // Same revision: nothing is rebuilt.
    let again = client.load(1);
    assert!(!again.rebuilt && again.revision == 1);

    let frame = client.frame(640, 400, closeup(), 5);
    assert_frame_ok(&frame, 640, 400);
    save_png("closeup_640x400.png", 640, 400, frame.pixels());
    assert_eq!(frame.head.tick, 5);
    assert_eq!(frame.head.snapshot_digest, demo_snapshot(5).digest());
    assert!(!frame.head.bottom_up);
    assert_eq!(frame.head.vehicles.len(), 1);
    let v = &frame.head.vehicles[0];
    // MuJoCo's own body position equals the pose that was set, to the millimetre.
    assert_eq!(
        (v.id.as_str(), v.x_mm, v.y_mm, v.z_mm),
        (DRONE_ID, DRONE_POS.x_mm, DRONE_POS.y_mm, DRONE_POS.z_mm)
    );

    let hit = client.pick(0.5, 0.5);
    println!("pick centre -> {hit:?}");
    assert_eq!((hit.kind, hit.id.as_str()), (PickKind::Vehicle, DRONE_ID));
    let p = hit.point_mm.expect("a hit has a point");
    // The hit is on the drone, which hovers at DRONE_POS (the camera looks at it).
    let d = ((p[0] - DRONE_POS.x_mm).pow(2)
        + (p[1] - DRONE_POS.y_mm).pow(2)
        + (p[2] - DRONE_POS.z_mm).pow(2)) as f64;
    assert!(
        d.sqrt() < 1_500.0,
        "picked point {p:?} is {:.0} mm from the drone",
        d.sqrt()
    );

    assert_eq!(client.call(&Request::Shutdown), Response::Bye);
    let status = client
        .wait(Duration::from_secs(5))
        .expect("worker exits after Shutdown");
    assert_eq!(status.code(), Some(0));
}

#[test]
fn a_scene_with_map_layers_paints_the_ground_adds_trees_and_still_reads_back_exactly() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.hello();
    let plain = client.load(1);
    let overview = Camera {
        lookat: [256.0, 256.0, 35.0],
        distance: 520.0,
        azimuth: 90.0,
        elevation: -50.0,
    };
    let before = client.frame(960, 600, overview, 5);

    let t0 = Instant::now();
    let loaded = match client.call(&Request::LoadScene {
        scene_json: demo_scene_json_with_layers(2),
    }) {
        Response::SceneLoaded(s) => s,
        other => panic!("{other:?}
stderr:
{}", client.stderr_text()),
    };
    println!(
        "layered scene: {} geoms (plain {}), build {:.1} ms, GL {:.1} ms, round trip {:.0} ms",
        loaded.n_geoms,
        plain.n_geoms,
        loaded.build_ms,
        loaded.upload_ms,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    assert!(loaded.rebuilt && loaded.revision == 2);
    assert_eq!(loaded.hfield_samples, plain.hfield_samples);
    assert!(
        loaded.n_geoms > plain.n_geoms + 100,
        "trees in the wood and the park"
    );

    let frame = client.frame(960, 600, overview, 5);
    assert_frame_ok(&frame, 960, 600);
    save_png("layers_overview_960x600.png", 960, 600, frame.pixels());
    save_png("layers_before_960x600.png", 960, 600, before.pixels());
    assert!(
        count_differing(frame.pixels(), before.pixels()) > 960 * 600 / 4,
        "the painted ground looks different"
    );
    // The snapshot digest and MuJoCo's read-back are untouched by the layers.
    assert_eq!(frame.head.snapshot_digest, demo_snapshot(5).digest());
    let v = &frame.head.vehicles[0];
    assert_eq!(
        (v.id.as_str(), v.x_mm, v.y_mm, v.z_mm),
        (DRONE_ID, DRONE_POS.x_mm, DRONE_POS.y_mm, DRONE_POS.z_mm)
    );
    // A close look at the trees by the road.
    let trees = Camera {
        lookat: [230.0, 300.0, 40.0],
        distance: 70.0,
        azimuth: 60.0,
        elevation: -20.0,
    };
    let close = client.frame(960, 600, trees, 5);
    assert_frame_ok(&close, 960, 600);
    save_png("layers_trees_960x600.png", 960, 600, close.pixels());

    assert_eq!(client.call(&Request::Shutdown), Response::Bye);
}

#[test]
fn the_satellite_ground_lies_north_up_and_the_map_ground_replaces_it() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.hello();
    let load = |client: &mut Client, json: String| match client.call(&Request::LoadScene { scene_json: json }) {
        Response::SceneLoaded(s) => s,
        other => panic!("{other:?}\nstderr:\n{}", client.stderr_text()),
    };
    // Straight down onto the middle of the patch, north at the top of the picture.
    let down = Camera {
        lookat: [256.0, 256.0, 35.0],
        distance: 380.0,
        azimuth: 90.0,
        elevation: -89.0,
    };
    let sat = load(&mut client, demo_scene_json_with_photo(3, true));
    let frame = client.frame(640, 640, down, 5);
    // A flat three-colour photograph seen from above has few distinct colours: no blank check.
    assert_eq!((frame.head.width, frame.head.height, frame.pixels().len()), (640, 640, 640 * 640 * 3));
    save_png("satellite_top_640.png", 640, 640, frame.pixels());
    // Mean colour of a square of the picture (x0, y0 from the top-left, side s).
    let mean = |px: &[u8], x0: usize, y0: usize, s: usize| {
        let mut sum = [0f64; 3];
        for y in y0..y0 + s {
            for x in x0..x0 + s {
                for k in 0..3 {
                    sum[k] += f64::from(px[(y * 640 + x) * 3 + k]);
                }
            }
        }
        sum.map(|v| v / (s * s) as f64)
    };
    let (sw, se) = (mean(frame.pixels(), 130, 250, 30), mean(frame.pixels(), 430, 330, 30));
    assert!(sw[0] > sw[2] + 30.0, "red in the west: {sw:?}");
    assert!(se[2] > se[0] + 30.0, "blue in the east: {se:?}");
    // The read-back is untouched by the ground.
    let v = &frame.head.vehicles[0];
    assert_eq!((v.x_mm, v.y_mm, v.z_mm), (DRONE_POS.x_mm, DRONE_POS.y_mm, DRONE_POS.z_mm));
    // The Map ground of the same scene: another texture, and the illustrative woodland trees
    // (over the photograph only the mapped trees stand: the canopy is in the picture).
    let map = load(&mut client, demo_scene_json_with_photo(4, false));
    assert!(map.n_geoms > sat.n_geoms, "the Map ground adds the illustrative trees: {} vs {}", map.n_geoms, sat.n_geoms);
    let painted = client.frame(640, 640, down, 5);
    save_png("satellite_map_top_640.png", 640, 640, painted.pixels());
    let sw_map = mean(painted.pixels(), 130, 250, 30);
    assert!((sw_map[0] - sw[0]).abs() > 20.0, "{sw_map:?} vs {sw:?}");
    let oblique = Camera { lookat: [256.0, 256.0, 35.0], distance: 520.0, azimuth: 90.0, elevation: -45.0 };
    load(&mut client, demo_scene_json_with_photo(5, true));
    let f = client.frame(960, 600, oblique, 5);
    save_png("satellite_oblique_960x600.png", 960, 600, f.pixels());
    assert_eq!(client.call(&Request::Shutdown), Response::Bye);
}

#[test]
fn pixels_are_top_row_first_and_picks_are_measured_from_the_top_left() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    // A low look towards the horizon: sky above, ground below.
    let horizon = Camera {
        lookat: [
            DRONE_POS.x_mm as f64 / 1000.0,
            DRONE_POS.y_mm as f64 / 1000.0,
            45.0,
        ],
        distance: 30.0,
        azimuth: 90.0,
        elevation: -4.0,
    };
    let (w, h) = (400u32, 300u32);
    let frame = client.frame(w, h, horizon, 1);
    save_png("horizon_400x300.png", w, h, frame.pixels());
    let top = mean_rows(frame.pixels(), w as usize, 0, 20);
    let bottom = mean_rows(frame.pixels(), w as usize, h as usize - 20, h as usize);
    println!("top rows mean {top:?}, bottom rows mean {bottom:?}");
    assert!(
        top[2] > top[1] && top[2] > top[0],
        "the top rows should be sky (blue): {top:?}"
    );
    assert!(
        bottom[1] > bottom[2],
        "the bottom rows should be ground (green): {bottom:?}"
    );

    // Picks: looking north-and-down, the bottom of the image is nearer (further south) than the top.
    let view = looking_north();
    let _ = client.frame(w, h, view, 2);
    let near = client.pick(0.5, 0.95);
    let far = client.pick(0.5, 0.05);
    println!("bottom pick {near:?}, top pick {far:?}");
    assert_eq!(
        (near.kind, far.kind),
        (PickKind::Terrain, PickKind::Terrain)
    );
    let (near, far) = (near.point_mm.unwrap(), far.point_mm.unwrap());
    assert!(
        near[1] < far[1] - 20_000,
        "top-left convention violated: bottom y {} top y {}",
        near[1],
        far[1]
    );
    // Left/right: azimuth 90 looks north, east is on the right.
    let left = client.pick(0.05, 0.6).point_mm.unwrap();
    let right = client.pick(0.95, 0.6).point_mm.unwrap();
    assert!(
        right[0] > left[0] + 20_000,
        "east should be on the right: {left:?} {right:?}"
    );
    // The picked terrain point sits on the ground the generator describes (centimetre-ish quantised
    // heights, triangulated cells: allow a metre).
    let ground = ground_m(near[0] as f64 / 1000.0, near[1] as f64 / 1000.0) * 1000.0;
    assert!(
        (near[2] as f64 - ground).abs() < 1_000.0,
        "picked z {} vs ground {ground:.0}",
        near[2]
    );
}

#[test]
fn pick_is_correct_at_several_pixel_ratios() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    // The same panel at pixels_per_point 1.0, 1.5 and 2.0.
    for ppp in [1.0f64, 1.5, 2.0] {
        let (w, h) = ((480.0 * ppp) as u32, (300.0 * ppp) as u32);
        let frame = client.frame(w, h, closeup(), 1);
        assert_frame_ok(&frame, w, h);
        let hit = client.pick(0.5, 0.5);
        assert_eq!(
            (hit.kind, hit.id.as_str()),
            (PickKind::Vehicle, DRONE_ID),
            "ppp {ppp}"
        );
        // A corner of a close-up looking at a hovering drone is not the drone.
        let corner = client.pick(0.02, 0.98);
        assert_ne!(corner.kind, PickKind::Vehicle, "ppp {ppp}");
    }
}

#[test]
fn resize_in_place_on_the_same_process() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    let pid = client.start().pid;
    // Smaller than, equal to and larger than the offscreen buffer the model starts with (1920x1080).
    let sizes = [
        (640u32, 400u32),
        (1280, 800),
        (800, 500),
        (333, 777),
        (1920, 1080),
        (2560, 1440),
        (640, 400),
        (3840, 2160),
    ];
    for (i, (w, h)) in sizes.into_iter().enumerate() {
        let t = Instant::now();
        let first = client.frame(w, h, closeup(), i as u64);
        let first_ms = t.elapsed().as_secs_f64() * 1000.0;
        let second = client.frame(w, h, closeup(), i as u64);
        assert_frame_ok(&first, w, h);
        assert_frame_ok(&second, w, h);
        let hit = client.pick(0.5, 0.5);
        println!(
            "{w}x{h}: first frame {first_ms:.0} ms round trip (handle {:.1} ms), next {:.1} ms, pick -> {}",
            first.head.handle_ms, second.head.handle_ms, hit.id
        );
        assert_eq!(hit.id, DRONE_ID);
        if (w, h) == (333, 777) {
            save_png("closeup_333x777.png", w, h, second.pixels());
        }
        assert!(
            client.child.try_wait().unwrap().is_none(),
            "the worker died at {w}x{h}"
        );
        assert_eq!(
            client.hello().pid,
            pid,
            "the same process answers after every resize"
        );
    }
}

#[test]
fn shared_memory_frames_match_pipe_frames() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let (w, h) = (640u32, 400u32);
    let name = format!("Local\\gor-view3d-test-{}", std::process::id());
    let size = 1920 * 1080 * 3;
    let shm = Shm::create(&name, size).expect("create shared memory");
    assert_eq!(
        client.call(&Request::AttachShm {
            size: size as u64,
            name: name.clone()
        }),
        Response::ShmAttached
    );

    let inline = client.frame(w, h, closeup(), 1);
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();

    // Top row first, through shared memory.
    let req = Request::Render {
        width: w,
        height: h,
        flags: gor_wire::wire::RENDER_FLAG_SHM,
        camera: closeup(),
        snapshot_json: json.clone(),
        selection: None,
    };
    let Response::Frame(f) = client.call(&req) else {
        panic!("expected a frame")
    };
    assert_eq!(f.head.transport, FrameTransport::Shm);
    assert!(!f.head.bottom_up && f.pixels().is_empty());
    let bytes = (w * h * 3) as usize;
    assert_eq!(
        &shm.as_slice()[..bytes],
        inline.pixels(),
        "shared-memory pixels equal the pipe pixels"
    );

    // Bottom-up when the host allows it: the same rows in reverse order.
    let req = Request::Render {
        width: w,
        height: h,
        flags: gor_wire::wire::RENDER_FLAG_SHM | ALLOW_BOTTOM_UP,
        camera: closeup(),
        snapshot_json: json.clone(),
        selection: None,
    };
    let Response::Frame(f) = client.call(&req) else {
        panic!("expected a frame")
    };
    assert!(f.head.bottom_up);
    let stride = (w * 3) as usize;
    let flipped: Vec<u8> = shm.as_slice()[..bytes]
        .chunks_exact(stride)
        .rev()
        .flatten()
        .copied()
        .collect();
    assert_eq!(flipped, inline.pixels());

    // A block that is too small is refused, not overrun.
    let tiny_name = format!("{name}-tiny");
    let _tiny = Shm::create(&tiny_name, 4096).unwrap();
    assert_eq!(
        client.call(&Request::AttachShm {
            size: 4096,
            name: tiny_name
        }),
        Response::ShmAttached
    );
    let (report, fatal) = expect_error(client.call(&req));
    assert!(!fatal && report.summary.contains("too small"), "{report:?}");
    // A block that does not exist is an error, not a crash.
    let (report, fatal) = expect_error(client.call(&Request::AttachShm {
        size: 4096,
        name: "Local\\gor-view3d-nope".into(),
    }));
    assert!(
        !fatal && report.summary.contains("shared frame buffer"),
        "{report:?}"
    );
    // Asking for shared memory without any attached.
    let mut other = Client::spawn(&[]);
    other.start();
    let (report, _) = expect_error(other.call(&req));
    assert!(report.summary.contains("shared frame buffer"), "{report:?}");
}

#[test]
fn vehicle_poses_follow_the_snapshot_and_unknown_vehicles_are_ignored() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let moved = PosMm::new(300_001, 200_002, 75_003);
    let f = client.frame_with(320, 200, closeup(), snapshot_json_at(1, moved), None);
    let v = &f.head.vehicles[0];
    assert_eq!(
        [v.x_mm, v.y_mm, v.z_mm],
        [moved.x_mm, moved.y_mm, moved.z_mm]
    );
    // Same pose again (the unchanged-pose shortcut) and back to the first pose.
    let f = client.frame_with(320, 200, closeup(), snapshot_json_at(2, moved), None);
    assert_eq!(f.head.vehicles[0].x_mm, moved.x_mm);
    let f = client.frame_with(320, 200, closeup(), snapshot_json_at(3, DRONE_POS), None);
    assert_eq!(f.head.vehicles[0].z_mm, DRONE_POS.z_mm);
    // A vehicle the scene has no body for is skipped, and a snapshot without vehicles renders.
    let both = serde_json::to_string(&gor_view3d::testscene::snapshot_with(
        4,
        &[("ghost", moved), (DRONE_ID, DRONE_POS)],
    ))
    .unwrap();
    let f = client.frame_with(320, 200, closeup(), both, None);
    assert_eq!(f.head.vehicles.len(), 1);
    assert_eq!(f.head.vehicles[0].id, DRONE_ID);
    let none = serde_json::to_string(&gor_view3d::testscene::snapshot_with(5, &[])).unwrap();
    let f = client.frame_with(320, 200, closeup(), none, None);
    assert!(f.head.vehicles.is_empty());
}

#[test]
fn selection_highlights_the_vehicle() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    let plain = client.frame_with(480, 300, closeup(), json.clone(), None);
    let selected = client.frame_with(
        480,
        300,
        closeup(),
        json.clone(),
        Some("vehicle:selftest-drone"),
    );
    let ignored = client.frame_with(480, 300, closeup(), json.clone(), Some("stop:somewhere"));
    let garbage = client.frame_with(480, 300, closeup(), json.clone(), Some("nonsense"));
    let again = client.frame_with(480, 300, closeup(), json, None);
    save_png("selected_480x300.png", 480, 300, selected.pixels());
    let changed = count_differing(plain.pixels(), selected.pixels());
    println!("selection changed {changed} pixels");
    assert!(
        changed > 200,
        "the selected drone is not visibly highlighted ({changed} pixels)"
    );
    assert_eq!(plain.pixels(), ignored.pixels());
    assert_eq!(plain.pixels(), garbage.pixels());
    assert_eq!(
        plain.pixels(),
        again.pixels(),
        "the highlight does not stick to the model"
    );
}

#[test]
fn terrain_edits_are_uploaded_without_a_rebuild() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let view = looking_north();
    let before = client.frame(640, 400, view, 1);
    let ground_before = {
        // A terrain pick at the middle of the lower half, to compare with after the edit.
        client.pick(0.5, 0.7).point_mm.unwrap()[2]
    };

    // Raise a block of 8 x 8 samples by 15 m (150 quanta of 0.1 m) around the drone.
    let mut patch: HeightPatch = demo_patch();
    let (c0, r0, n) = (14u32, 15u32, 8u32);
    for r in r0..r0 + n {
        for c in c0..c0 + n {
            patch.heights_q[(r * SIDE + c) as usize] += 150;
        }
    }
    let patch_json = serde_json::to_string(&patch).unwrap();
    let t = Instant::now();
    let Response::TerrainUpdated { changed, ms } =
        client.call(&Request::UpdateTerrain { patch_json })
    else {
        panic!("expected TerrainUpdated")
    };
    println!(
        "terrain edit: {changed} samples changed, worker reports {ms:.1} ms, round trip {:.1} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(changed, n * n);

    let after = client.frame(640, 400, view, 2);
    save_png("terrain_before.png", 640, 400, before.pixels());
    save_png("terrain_after.png", 640, 400, after.pixels());
    let differing = count_differing(before.pixels(), after.pixels());
    println!("{differing} pixels changed");
    assert!(
        differing > 3_000,
        "the terrain edit is not visible ({differing} pixels changed)"
    );
    let ground_after = client.pick(0.5, 0.7).point_mm.unwrap()[2];
    println!("ground under the pick: {ground_before} -> {ground_after} mm");

    // Editing the same samples again changes nothing; an edit outside the grid is an error.
    let same = serde_json::to_string(&patch).unwrap();
    let Response::TerrainUpdated { changed, .. } =
        client.call(&Request::UpdateTerrain { patch_json: same })
    else {
        panic!("expected TerrainUpdated")
    };
    assert_eq!(changed, 0);
    let mut outside = demo_patch();
    outside.origin.i += 1000;
    let (report, fatal) = expect_error(client.call(&Request::UpdateTerrain {
        patch_json: serde_json::to_string(&outside).unwrap(),
    }));
    assert!(
        !fatal && report.summary.contains("terrain edit"),
        "{report:?}"
    );
    // The worker is fine afterwards.
    assert_frame_ok(&client.frame(320, 200, view, 3), 320, 200);
}

#[test]
fn a_new_revision_rebuilds_and_keeps_serving_every_size() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let big = client.frame(2560, 1440, closeup(), 1);
    assert_frame_ok(&big, 2560, 1440);
    let t = Instant::now();
    let s = client.load(2);
    println!(
        "rebuild: {s:?}, {:.0} ms round trip",
        t.elapsed().as_secs_f64() * 1000.0
    );
    assert!(s.rebuilt && s.revision == 2);
    // After the new GL context the previous large size still works, and so does a smaller one.
    assert_frame_ok(&client.frame(2560, 1440, closeup(), 2), 2560, 1440);
    assert_frame_ok(&client.frame(640, 400, closeup(), 3), 640, 400);
    assert_eq!(client.pick(0.5, 0.5).id, DRONE_ID);
    // A broken scene is refused and the old one keeps working.
    let mut broken = demo_neighbourhood(3);
    // A sample far above the pack-wide height range is refused by the scene builder.
    broken.terrain.heights_q[40] = 4_500;
    let (report, fatal) = expect_error(client.call(&Request::LoadScene {
        scene_json: serde_json::to_string(&broken).unwrap(),
    }));
    assert!(
        !fatal && report.summary.contains("could not be built"),
        "{report:?}"
    );
    assert_frame_ok(&client.frame(640, 400, closeup(), 4), 640, 400);
}

#[test]
fn bad_requests_are_errors_and_the_worker_survives() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    // Before any scene.
    let (r, fatal) =
        expect_error(client.call(&client.render_request(320, 200, closeup(), json.clone(), None)));
    assert!(!fatal && r.summary.contains("no scene"), "{r:?}");
    let (r, _) = expect_error(client.call(&Request::Pick {
        norm_x: 0.5,
        norm_y: 0.5,
    }));
    assert!(r.summary.contains("no scene"), "{r:?}");
    client.start();
    // Pick before the first frame.
    let (r, _) = expect_error(client.call(&Request::Pick {
        norm_x: 0.5,
        norm_y: 0.5,
    }));
    assert!(r.summary.contains("first 3D frame"), "{r:?}");
    assert_frame_ok(&client.frame(320, 200, closeup(), 1), 320, 200);
    // Pick coordinates outside 0..1 (and NaN).
    for (x, y) in [(1.5, 0.5), (0.5, -0.1), (f64::NAN, 0.5)] {
        let (r, fatal) = expect_error(client.call(&Request::Pick {
            norm_x: x,
            norm_y: y,
        }));
        assert!(!fatal && r.summary.contains("outside"), "{r:?}");
    }
    // Camera nonsense.
    let mut cam = closeup();
    cam.distance = 0.0;
    let (r, _) =
        expect_error(client.call(&client.render_request(320, 200, cam, json.clone(), None)));
    assert!(r.summary.contains("camera"), "{r:?}");
    cam.distance = 10.0;
    cam.azimuth = f64::NAN;
    let (r, _) =
        expect_error(client.call(&client.render_request(320, 200, cam, json.clone(), None)));
    assert!(r.summary.contains("camera"), "{r:?}");
    // JSON that is not a snapshot / scene / patch.
    let (r, _) = expect_error(client.call(&client.render_request(
        320,
        200,
        closeup(),
        "{\"tick\":1}".into(),
        None,
    )));
    assert!(r.summary.contains("world snapshot"), "{r:?}");
    let (r, _) = expect_error(client.call(&Request::LoadScene {
        scene_json: "[]".into(),
    }));
    assert!(r.summary.contains("scene description"), "{r:?}");
    let (r, _) = expect_error(client.call(&Request::UpdateTerrain {
        patch_json: "nope".into(),
    }));
    assert!(r.summary.contains("terrain patch"), "{r:?}");
    // And after all of that the same worker still renders.
    assert_frame_ok(&client.frame(320, 200, closeup(), 2), 320, 200);
    assert!(client.child.try_wait().unwrap().is_none());
}

#[test]
fn an_oversized_request_is_refused_not_a_crash() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    let h = client.start();
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    let too_big = [
        (20_000u32, 100u32),
        (100, 20_000),
        (16_385, 1),
        (9_000, 9_000),
        (8_193, 8_192),
        (0, 100),
        (100, 0),
        (u32::MAX, u32::MAX),
        (h.gl_max_renderbuffer.max(16384) + 1, 10),
    ];
    for (w, hgt) in too_big {
        let (r, fatal) = expect_error(client.call(&client.render_request(
            w,
            hgt,
            closeup(),
            json.clone(),
            None,
        )));
        println!("{w}x{hgt}: {} | {}", r.summary, r.detail);
        assert!(!fatal, "{w}x{hgt}");
        assert!(r.summary.contains("too large"), "{w}x{hgt}: {r:?}");
        assert!(!r.detail.is_empty() && !r.remedy.is_empty());
    }
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "the worker must survive an oversized request"
    );
    assert_eq!(client.hello().pid, h.pid);
    assert_frame_ok(&client.frame(640, 400, closeup(), 2), 640, 400);
}

#[test]
fn a_wrong_wire_version_is_refused_with_a_fatal_error() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    let (r, fatal) = expect_error(client.call(&Request::Hello {
        wire_version: WIRE_VERSION + 1,
    }));
    assert!(fatal && r.summary.contains("different versions"), "{r:?}");
    let status = client
        .wait(Duration::from_secs(5))
        .expect("the worker leaves");
    assert_eq!(status.code(), Some(EXIT_PROTOCOL));
}

#[test]
fn stray_bytes_on_stdin_are_a_protocol_error_and_the_worker_leaves() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.hello();
    client.send_raw(b"this is not a protocol message at all\n");
    // The worker says why (best effort) and exits with the protocol code.
    if let Ok(Some(response)) = client.recv() {
        let (r, fatal) = expect_error(response);
        assert!(fatal && r.summary.contains("understand"), "{r:?}");
    }
    let status = client
        .wait(Duration::from_secs(5))
        .expect("the worker leaves");
    assert_eq!(
        status.code(),
        Some(EXIT_PROTOCOL),
        "{}",
        client.stderr_text()
    );
}

#[test]
fn worker_exits_when_stdin_closes() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    client.frame(640, 400, closeup(), 1);
    let t = Instant::now();
    client.close_stdin();
    let status = client
        .wait(Duration::from_secs(5))
        .expect("worker exits when its stdin closes");
    println!(
        "stdin closed -> exit {:?} after {:.0} ms",
        status.code(),
        t.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(status.code(), Some(0));
    assert!(client.stderr_text().contains("stdin closed"));
}

#[test]
fn worker_leaves_no_log_file_behind() {
    let _gate = gate();
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::spawn_in(Some(dir.path()), &[]);
    client.start();
    assert_frame_ok(&client.frame(320, 200, closeup(), 1), 320, 200);
    client.close_stdin();
    client.wait(Duration::from_secs(5)).expect("worker exits");
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        leftovers.is_empty(),
        "the worker wrote into its start directory: {leftovers:?}"
    );
}

#[test]
fn stdout_carries_only_protocol_messages() {
    let _gate = gate();
    // A whole session read as raw messages: every one starts with the magic (read_message would
    // report a desync otherwise), and the last read is a clean end of stream.
    let mut client = Client::spawn(&[]);
    client.start();
    client.frame(320, 200, closeup(), 1);
    client.pick(0.5, 0.5);
    assert_eq!(client.call(&Request::Shutdown), Response::Bye);
    assert!(
        client.recv().unwrap().is_none(),
        "nothing but protocol messages, then end of stream"
    );
}

// --- fault injection -------------------------------------------------------------------------

#[test]
fn fault_abort_ends_the_process_right_after_hello() {
    let _gate = gate();
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "abort")]);
    let h = client.hello();
    assert!(h.pid != 0);
    let status = client
        .wait(Duration::from_secs(10))
        .expect("the worker aborts");
    println!("abort -> exit code {:?}", status.code());
    assert_eq!(status.code().map(|c| c as u32), Some(STATUS_FAIL_FAST));
    // The host sees a closed pipe on its next request and maps the exit code.
    let report = gor_wire::FaultReport::from_exit(status.code(), &client.stderr_text());
    assert_eq!(report.summary, "The 3D worker stopped unexpectedly");
}

#[test]
fn fault_bad_gl_answers_hello_with_a_fatal_error_and_exits_3() {
    let _gate = gate();
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "bad-gl")]);
    let (r, fatal) = expect_error(client.call(&Request::Hello {
        wire_version: WIRE_VERSION,
    }));
    println!("{r:?}");
    assert!(fatal);
    assert!(r.summary.contains("graphics driver"), "{r:?}");
    assert!(r.detail.contains("bad-gl"));
    assert!(r.remedy.contains("2D view"));
    let status = client
        .wait(Duration::from_secs(5))
        .expect("the worker leaves");
    assert_eq!(status.code(), Some(EXIT_INIT_FAILED));
}

#[test]
fn fault_timeout_stops_answering_but_still_exits_when_stdin_closes() {
    let _gate = gate();
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "timeout")]);
    client.hello();
    client.send(&Request::Hello {
        wire_version: WIRE_VERSION,
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        client.wait(Duration::ZERO).is_none(),
        "the hung worker is still alive"
    );
    let t = Instant::now();
    client.close_stdin();
    let status = client
        .wait(Duration::from_secs(5))
        .expect("a hung worker exits when its stdin closes");
    println!(
        "hung worker exited {:.0} ms after stdin closed",
        t.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(status.code(), Some(0));
}

fn tiny_renders(client: &mut Client, n: u32) {
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    for i in 0..n {
        let f = client.frame_with(64, 40, closeup(), json.clone(), None);
        assert_eq!(f.pixels().len(), 64 * 40 * 3, "render {i}");
    }
}

#[test]
fn fault_abort_late_strikes_after_forty_renders() {
    let _gate = gate();
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "abort-late")]);
    client.start();
    tiny_renders(&mut client, 40);
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "the first 40 renders work"
    );
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    client.send(&client.render_request(64, 40, closeup(), json, None));
    assert!(
        client.recv().map_or(true, |r| r.is_none()),
        "no frame comes back from the aborted worker"
    );
    let status = client
        .wait(Duration::from_secs(10))
        .expect("the worker aborts");
    assert_eq!(status.code().map(|c| c as u32), Some(STATUS_FAIL_FAST));
}

#[test]
fn fault_timeout_late_stops_answering_after_forty_renders() {
    let _gate = gate();
    let mut client = Client::spawn(&[("GOR_3D_FAULT", "timeout-late")]);
    client.start();
    tiny_renders(&mut client, 40);
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    client.send(&client.render_request(64, 40, closeup(), json, None));
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        client.wait(Duration::ZERO).is_none(),
        "the hung worker is still alive"
    );
    client.close_stdin();
    let status = client
        .wait(Duration::from_secs(5))
        .expect("a hung worker exits when its stdin closes");
    assert_eq!(status.code(), Some(0));
}

#[test]
fn an_unknown_fault_value_is_refused_loudly() {
    let _gate = gate();
    let output = command().env("GOR_3D_FAULT", "explode").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown GOR_3D_FAULT"));
}

// --- the probe -------------------------------------------------------------------------------

#[test]
fn self_test_passes() {
    let _gate = gate();
    let t = Instant::now();
    let output = command().arg("--self-test").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    println!(
        "{stdout}\n(took {:.0} ms)\nstderr: {}",
        t.elapsed().as_secs_f64() * 1000.0,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{:?}", output.status);
    assert!(stdout.starts_with("SELF-TEST OK"), "{stdout}");
    assert!(stdout.contains("delta 0 mm") && stdout.contains("found the drone"));
}

#[test]
fn self_test_failure_prints_the_summary_and_exits_nonzero() {
    let _gate = gate();
    let output = command()
        .arg("--self-test")
        .env("GOR_3D_FAULT", "bad-gl")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    println!("{stdout}");
    assert_eq!(output.status.code(), Some(EXIT_INIT_FAILED));
    assert!(stdout.starts_with("SELF-TEST FAILED: "), "{stdout}");
    assert!(
        stdout.contains("graphics driver")
            && stdout.contains("detail:")
            && stdout.contains("remedy:")
    );
}

#[test]
fn unknown_arguments_are_refused() {
    let _gate = gate();
    let output = command().arg("--bogus").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
}

// --- speed -----------------------------------------------------------------------------------

#[test]
fn throughput_at_1280x800() {
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.start();
    let json = serde_json::to_string(&demo_snapshot(1)).unwrap();
    let (w, h) = (1280u32, 800u32);
    for _ in 0..5 {
        client.frame_with(w, h, closeup(), json.clone(), None);
    }
    let n = 60u32;
    let (mut render, mut readback, mut handle) = (0f64, 0f64, 0f64);
    let t = Instant::now();
    for i in 0..n {
        // Orbit a little so the frames are not identical.
        let mut cam = closeup();
        cam.azimuth += f64::from(i) * 2.0;
        let f = client.frame_with(w, h, cam, json.clone(), None);
        render += f64::from(f.head.render_ms);
        readback += f64::from(f.head.readback_ms);
        handle += f64::from(f.head.handle_ms);
    }
    let total = t.elapsed().as_secs_f64();
    let fps = f64::from(n) / total;
    println!(
        "1280x800 over the pipe: {fps:.1} FPS ({:.1} ms/frame round trip; worker handle {:.1} ms = render {:.1} + read-back {:.1})",
        total * 1000.0 / f64::from(n),
        handle / f64::from(n),
        render / f64::from(n),
        readback / f64::from(n)
    );
    assert!(fps > 5.0, "{fps:.1} FPS");
}

/// Times `LoadScene` of a scene file (`GOR_SCENE_JSON`) in the real worker.
#[test]
#[ignore = "needs GOR_SCENE_JSON; measures"]
fn time_loading_a_scene_file() {
    let Some(path) = std::env::var_os("GOR_SCENE_JSON") else { return };
    let scene_json = std::fs::read_to_string(path).unwrap();
    let _gate = gate();
    let mut client = Client::spawn(&[]);
    client.hello();
    let t0 = Instant::now();
    let r = client.call(&Request::LoadScene { scene_json });
    println!("{r:?} in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
}
