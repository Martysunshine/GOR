//! Looks at the showcase world: renders a few views at 1280 x 800 into PNG files and prints the
//! frame times. Ignored by default (it writes files); run with
//! `cargo test -p gor-view3d --test showcase -- --ignored --nocapture`.
//! `GOR_SHOWCASE_DIR` is the output folder (default `target/tmp/gor-showcase`).

mod common;

use common::*;
use gor_core::geom::PosMm;
use gor_view3d::testscene::{DRONE_ID, showcase_ground_m, showcase_neighbourhood, snapshot_with};
use gor_wire::{Camera, Request, Response};

const W: u32 = 1280;
const H: u32 = 800;

fn write_png(path: &std::path::Path, rgb: &[u8]) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgb).unwrap();
}

#[test]
#[ignore = "writes PNG files and measures; run by hand"]
fn render_the_showcase_views() {
    let dir = std::path::PathBuf::from(
        std::env::var("GOR_SHOWCASE_DIR").unwrap_or_else(|_| "target/tmp/gor-showcase".into()),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let shadows = std::env::var("GOR_VIEW3D_SHADOWS").unwrap_or_else(|_| "0".into());
    let mut client = Client::spawn(&[("GOR_VIEW3D_SHADOWS", shadows.as_str())]);
    client.hello();
    // `GOR_SHOWCASE_SCENE=demo`: the tiny demo scene instead (the same on every build, so frame
    // times of an old and a new worker can be compared).
    let demo = std::env::var("GOR_SHOWCASE_SCENE").is_ok_and(|v| v == "demo");
    let scene_json = if demo {
        serde_json::to_string(&gor_view3d::testscene::demo_neighbourhood(1)).unwrap()
    } else {
        serde_json::to_string(&showcase_neighbourhood(1)).unwrap()
    };
    match client.call(&Request::LoadScene { scene_json }) {
        Response::SceneLoaded(s) => println!(
            "scene: {} geoms, build {:.1} ms, GL assets {:.1} ms",
            s.n_geoms, s.build_ms, s.upload_ms
        ),
        other => panic!("{other:?}"),
    }
    // The drone hovers 40 m over the ground near the middle of the pylon line.
    let (dx, dy) = (1000.0, 700.0);
    let drone = PosMm::new(
        (dx * 1000.0) as i64,
        (dy * 1000.0) as i64,
        ((showcase_ground_m(dx, dy) + 40.0) * 1000.0) as i64,
    );
    let snapshot_json = serde_json::to_string(&snapshot_with(1, &[(DRONE_ID, drone)])).unwrap();
    let z = showcase_ground_m;
    let views: [(&str, Camera); 5] = [
        (
            "drone-follow",
            Camera {
                lookat: [dx, dy, z(dx, dy) + 40.0],
                distance: 200.0,
                azimuth: 205.0,
                elevation: -25.0,
            },
        ),
        (
            "pylon-line",
            Camera {
                lookat: [620.0, 620.0, z(620.0, 620.0) + 15.0],
                distance: 240.0,
                azimuth: 330.0,
                elevation: -12.0,
            },
        ),
        (
            "pylon-close",
            Camera {
                lookat: [820.0, 720.0, z(820.0, 720.0) + 18.0],
                distance: 85.0,
                azimuth: 300.0,
                elevation: -10.0,
            },
        ),
        (
            "village",
            Camera {
                lookat: [930.0, 780.0, z(930.0, 780.0) + 3.0],
                distance: 75.0,
                azimuth: 235.0,
                elevation: -22.0,
            },
        ),
        (
            "overview",
            Camera {
                lookat: [1000.0, 800.0, z(1000.0, 800.0)],
                distance: 1100.0,
                azimuth: 250.0,
                elevation: -28.0,
            },
        ),
    ];
    let demo_drone = gor_view3d::testscene::DRONE_POS;
    let demo_views = [(
        "demo-drone",
        Camera {
            lookat: [
                demo_drone.x_mm as f64 / 1000.0,
                demo_drone.y_mm as f64 / 1000.0,
                demo_drone.z_mm as f64 / 1000.0,
            ],
            distance: 120.0,
            azimuth: 60.0,
            elevation: -25.0,
        },
    )];
    let snapshot_json = if demo {
        serde_json::to_string(&gor_view3d::testscene::demo_snapshot(1)).unwrap()
    } else {
        snapshot_json
    };
    let views: Vec<(&str, Camera)> = if demo { demo_views.to_vec() } else { views.to_vec() };
    for (name, camera) in views {
        let mut times = Vec::new();
        let mut last = (0.0f32, 0.0f32, 0.0f32);
        for _ in 0..8 {
            let frame = client.frame_with(W, H, camera, snapshot_json.clone(), None);
            let head = &frame.head;
            times.push(head.sync_ms + head.render_ms + head.readback_ms);
            last = (head.sync_ms, head.render_ms, head.readback_ms);
            if times.len() == 8 {
                write_png(&dir.join(format!("{name}.png")), frame.pixels());
            }
        }
        times.sort_by(f32::total_cmp);
        println!(
            "{name}: median {:.1} ms ({:.0} fps), best {:.1} ms; last frame sync {:.1} / render {:.1} / read-back {:.1} ms",
            times[4],
            1000.0 / times[4],
            times[0],
            last.0,
            last.1,
            last.2
        );
    }
}
