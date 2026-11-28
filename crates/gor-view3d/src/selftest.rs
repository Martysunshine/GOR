//! `gor-view3d --self-test`: the 3D probe the desktop app and the packager run.
//!
//! In this process, with no pipes: start the hidden GL context, build the tiny built-in scene,
//! pose the demo drone, render one 320 x 200 frame, check that the frame is not blank, that
//! MuJoCo's read-back of the drone equals the pose that was set, and that picking the middle of the
//! frame finds the drone. The same [`Worker`] code serves the real pipe, so a pass here means the
//! pipe path has what it needs on this machine.

use std::collections::HashSet;
use std::time::Instant;

use gor_wire::{Camera, FaultReport, PickKind, Request, Response};

use crate::fault::FaultInjection;
use crate::server::start_worker;
use crate::testscene::{DRONE_ID, DRONE_POS, demo_neighbourhood, demo_snapshot};
use crate::worker::Handled;

pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 200;
/// A frame with fewer distinct sampled colours than this counts as blank.
pub const MIN_DISTINCT_COLOURS: usize = 16;

/// Number of distinct colours among a coarse sample of an RGB8 image: a blank frame has 1.
pub fn distinct_colours(rgb: &[u8]) -> usize {
    let mut seen = HashSet::new();
    for px in rgb.as_chunks::<3>().0.iter().step_by(37) {
        seen.insert(*px);
    }
    seen.len()
}

fn failed(what: &str, detail: String) -> FaultReport {
    FaultReport::new(
        format!("The 3D self-test failed: {what}"),
        detail,
        "Update the graphics driver, or keep using the 2D view",
    )
}

/// The camera the self-test (and several tests) use: a close-up of the demo drone.
pub fn drone_closeup() -> Camera {
    Camera {
        lookat: [
            DRONE_POS.x_mm as f64 / 1000.0,
            DRONE_POS.y_mm as f64 / 1000.0,
            DRONE_POS.z_mm as f64 / 1000.0,
        ],
        distance: 20.0,
        azimuth: 60.0,
        elevation: -20.0,
    }
}

/// Runs the self-test. `Ok` holds the report lines to print after `SELF-TEST OK`.
pub fn run(fault: FaultInjection) -> Result<Vec<String>, FaultReport> {
    let t0 = Instant::now();
    let mut worker = start_worker(fault).map_err(|e| e.report())?;
    let mut lines = Vec::new();
    {
        let info = worker.renderer().gl_info();
        lines.push(format!(
            "OpenGL {} on {} ({})",
            info.version, info.renderer, info.profile
        ));
    }

    let scene_json =
        serde_json::to_string(&demo_neighbourhood(1)).expect("the demo scene serialises");
    match worker.handle(Request::LoadScene { scene_json }) {
        Handled::Reply(Response::SceneLoaded(s)) => {
            lines.push(format!(
                "scene: {} geoms, {} height samples, built in {:.1} ms, GL assets in {:.1} ms",
                s.n_geoms, s.hfield_samples, s.build_ms, s.upload_ms
            ));
        }
        other => return Err(failed("the scene did not load", describe(&other))),
    }

    let snapshot = demo_snapshot(1);
    let snapshot_json = serde_json::to_string(&snapshot).expect("the demo snapshot serialises");
    let head = match worker.handle(Request::Render {
        width: WIDTH,
        height: HEIGHT,
        flags: 0,
        camera: drone_closeup(),
        snapshot_json,
        selection: None,
    }) {
        Handled::Frame(head) => head,
        other => return Err(failed("no frame was drawn", describe(&other))),
    };
    if (head.width, head.height) != (WIDTH, HEIGHT) {
        return Err(failed(
            "the frame has the wrong size",
            format!("{} x {}", head.width, head.height),
        ));
    }
    let pixels = worker.frame_pixels(&head);
    if pixels.len() != (WIDTH * HEIGHT * 3) as usize {
        return Err(failed(
            "the frame has the wrong length",
            format!("{} bytes", pixels.len()),
        ));
    }
    let colours = distinct_colours(pixels);
    if colours < MIN_DISTINCT_COLOURS {
        return Err(failed(
            "the frame is blank",
            format!(
                "only {colours} distinct colours among the sampled pixels (need {MIN_DISTINCT_COLOURS})"
            ),
        ));
    }
    if head.snapshot_digest != snapshot.digest() {
        return Err(failed(
            "the snapshot digest does not match",
            head.snapshot_digest.clone(),
        ));
    }
    let read = head.vehicles.iter().find(|v| v.id == DRONE_ID);
    match read {
        Some(v) if [v.x_mm, v.y_mm, v.z_mm] == [DRONE_POS.x_mm, DRONE_POS.y_mm, DRONE_POS.z_mm] => {
            lines.push(format!(
                "drone read back from MuJoCo at ({}, {}, {}) mm, delta 0 mm",
                v.x_mm, v.y_mm, v.z_mm
            ));
        }
        other => {
            return Err(failed(
                "the posed drone was not read back where it was put",
                format!("{other:?}"),
            ));
        }
    }
    lines.push(format!(
        "frame {WIDTH}x{HEIGHT}: {colours} distinct sampled colours, render {:.1} ms, read-back {:.1} ms",
        head.render_ms, head.readback_ms
    ));

    match worker.handle(Request::Pick {
        norm_x: 0.5,
        norm_y: 0.5,
    }) {
        Handled::Reply(Response::Pick(p)) if p.kind == PickKind::Vehicle && p.id == DRONE_ID => {
            lines.push("pick at the middle of the frame found the drone".to_owned());
        }
        other => {
            return Err(failed(
                "picking the middle of the frame did not find the drone",
                describe(&other),
            ));
        }
    }
    lines.push(format!(
        "total {:.0} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    ));
    // `worker` is dropped here, with the GL context still current, as in the pipe loop.
    Ok(lines)
}

fn describe(h: &Handled) -> String {
    match h {
        Handled::Reply(r) => match r.fault_report() {
            Some(f) => format!("{} ({})", f.summary, f.detail),
            None => format!("{r:?}"),
        },
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_and_busy_images_are_told_apart() {
        let blank = vec![40u8; (WIDTH * HEIGHT * 3) as usize];
        assert_eq!(distinct_colours(&blank), 1);
        let busy: Vec<u8> = (0..(WIDTH * HEIGHT * 3) as usize)
            .map(|i| (i % 251) as u8)
            .collect();
        assert!(distinct_colours(&busy) >= MIN_DISTINCT_COLOURS);
    }
}
