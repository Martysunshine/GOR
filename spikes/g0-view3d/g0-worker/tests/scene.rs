//! Physics-only checks (no window, no GL): the part of the spike that maps to `gor-physics`.
//! Run with `cargo test -p g0-worker --test scene -- --nocapture` to see the measured numbers.

use g0_proto::terrain;
use g0_worker::scene::{self, SceneParams};
use mujoco_rs::prelude::*;

fn build(samples: u32) -> (scene::Data, scene::SceneIds) {
    let (data, ids, timings) = scene::build(&SceneParams { samples, ..SceneParams::default() }).expect("scene compiles");
    println!("build {samples}x{samples}: {timings:?}");
    (data, ids)
}

#[test]
fn model_loads_and_reports_version() {
    let (data, ids) = build(193);
    let model = data.model();
    println!("MuJoCo {}", mujoco_rs::mujoco_version());
    assert_eq!(model.hfield_nrow()[0], 193);
    assert_eq!(model.hfield_ncol()[0], 193);
    assert_eq!(model.nhfielddata(), 193 * 193);
    assert_eq!(model.hfield_size()[0], [1536.0, 1536.0, 400.0, 1.0]);
    assert_eq!(model.id_to_name(MjtObjBase::mjOBJ_BODY, ids.drone_body), Some("drone"));
    assert_eq!(model.ffi().nmocap, 1);
}

#[test]
fn mocap_position_roundtrips_bit_exactly() {
    let (mut data, ids) = build(193);
    let mut worst = 0.0f64;
    for i in 0..10_000 {
        let t = i as f64 * 0.001_234_567;
        // Awkward values on purpose: nothing here is representable "nicely".
        let sent = [1234.567_891_234_5 * t.sin(), -987.654_321_098_7 * (t * 1.7).cos(), 61.803_398_874_989_5 + t];
        let got = scene::set_drone(&mut data, &ids, sent);
        for k in 0..3 {
            worst = worst.max((got[k] - sent[k]).abs());
            assert_eq!(got[k].to_bits(), sent[k].to_bits(), "component {k} of sample {i}");
        }
    }
    println!("mocap sent vs body xpos read back: max |delta| = {worst:e} over 10000 poses (bit-identical)");
}

#[test]
fn sample_nodes_match_the_generator() {
    for samples in [129u32, 193, 257] {
        let (mut data, ids) = build(samples);
        let n = samples as usize;
        let node = |r: usize, c: usize| terrain::node_xy(n, r, c);
        // mj_ray hits every geom: with the drone parked over the origin a vertical ray there
        // returns its marker beacon, which is why terrain queries should use mj_rayHfield.
        let (z, geom) = scene::ray_height(&mut data, 0.0, 0.0);
        assert_eq!((z, geom.as_str()), (145.0, "drone_marker_beacon"));
        scene::set_drone(&mut data, &ids, [-1400.0, 1400.0, 250.0]);
        let hill = terrain::HILL_CENTRE;
        let valley = terrain::VALLEY_CENTRE;
        let points = [
            ("hill peak", hill),
            ("valley floor", valley),
            ("node (10, 20)", node(10, 20)),
            ("node (n-2, 3)", node(n - 2, 3)),
            ("node (n/2, n/2) centre", node(n / 2, n / 2)),
            ("node (5, n-7)", node(5, n - 7)),
        ];
        let mut worst_vs_f32 = 0.0f64;
        let mut worst_vs_f64 = 0.0f64;
        for (label, [x, y]) in points {
            let exact = terrain::height(x, y);
            let stored = terrain::denormalise(terrain::normalise(exact));
            let hfield = scene::hfield_height(&data, &ids, x, y);
            let (ray, geom) = scene::ray_height(&mut data, x, y);
            println!(
                "n={samples} {label:<24} ({x:8.1},{y:8.1}) generator={exact:12.6} f32-stored={stored:12.6} \
                 ray_hfield={hfield:12.6} ray={ray:12.6} [{geom}]  d(ray_hfield,generator)={:+.3e}",
                hfield - exact
            );
            assert_eq!(geom, "terrain");
            assert!((hfield - ray).abs() < 1e-9, "mj_ray and mj_rayHfield disagree");
            worst_vs_f32 = worst_vs_f32.max((hfield - stored).abs());
            worst_vs_f64 = worst_vs_f64.max((hfield - exact).abs());
        }
        println!("n={samples}: max |ray - f32 stored value| = {worst_vs_f32:.3e} m, max |ray - f64 generator| = {worst_vs_f64:.3e} m");
        assert!(worst_vs_f32 < 1e-6, "nodes are not exact: {worst_vs_f32}");
        assert!(worst_vs_f64 < 5e-5, "f32 normalisation error larger than expected: {worst_vs_f64}");
    }
}

#[test]
fn cells_are_two_triangles() {
    let (data, ids) = build(193);
    let step = terrain::TILE_M / 192.0;
    // Inside cells on the hill flank, where the surface is clearly non-planar.
    let (mut err_sw_ne, mut err_nw_se, mut err_generator) = (0.0f64, 0.0f64, 0.0f64);
    for (cx, cy) in [(120usize, 130usize), (150, 140), (40, 52), (96, 96), (160, 150)] {
        for (u, v) in [(0.25, 0.75), (0.75, 0.25), (0.5, 0.5), (0.1, 0.3), (0.9, 0.6)] {
            let x = -terrain::HALF_TILE_M + (cx as f64 + u) * step;
            let y = -terrain::HALF_TILE_M + (cy as f64 + v) * step;
            let got = scene::hfield_height(&data, &ids, x, y);
            err_sw_ne = err_sw_ne.max((got - terrain::triangulated_height(193, x, y, true)).abs());
            err_nw_se = err_nw_se.max((got - terrain::triangulated_height(193, x, y, false)).abs());
            err_generator = err_generator.max((got - terrain::height(x, y)).abs());
        }
    }
    println!(
        "inside cells: max error vs SW-NE split = {err_sw_ne:.3e} m, vs NW-SE split = {err_nw_se:.3e} m, \
         vs smooth generator = {err_generator:.3e} m"
    );
    assert!(err_sw_ne.min(err_nw_se) < 1e-6, "neither triangulation matches MuJoCo");
}

#[test]
fn edit_raises_only_the_patch() {
    let (mut data, ids) = build(193);
    let inside = terrain::node_xy(193, 60, 110);
    let outside = terrain::node_xy(193, 20, 20);
    let before = (scene::hfield_height(&data, &ids, inside[0], inside[1]), scene::hfield_height(&data, &ids, outside[0], outside[1]));
    let clamped = scene::edit_patch(&mut data, 40, 90, 40, 40, 25.0);
    let after = (scene::hfield_height(&data, &ids, inside[0], inside[1]), scene::hfield_height(&data, &ids, outside[0], outside[1]));
    println!("edit +25 m: inside {:.4} -> {:.4}, outside {:.4} -> {:.4}, clamped={clamped}", before.0, after.0, before.1, after.1);
    assert_eq!(clamped, 0);
    assert!((after.0 - before.0 - 25.0).abs() < 1e-4);
    assert_eq!(after.1.to_bits(), before.1.to_bits());
}

#[test]
fn invalid_mjcf_is_an_err_not_an_abort() {
    let err = MjModel::from_xml_string("<mujoco><worldbody><geom type='nonsense'/></worldbody></mujoco>").unwrap_err();
    println!("invalid MJCF -> {err:?}");
}
