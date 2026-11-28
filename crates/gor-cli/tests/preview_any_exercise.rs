//! Regression: opening an exercise builds a preview run. It must use the
//! exercise's OWN air path, so every installed pack opens, not only Ridge Road
//! (the Fastiv real-terrain pack was rejected for flying 'valley-yard-loop').

use gor_cli::{AssetRoot, demo};
use gor_exercise::{ExercisePack, list_exercises};
use std::sync::Arc;

#[test]
fn every_installed_exercise_opens_a_preview_run_that_advances() {
    let assets = AssetRoot::discover(None).expect("repository assets");
    let listings = list_exercises(&assets.exercises_dir());
    assert!(listings.len() >= 2, "expected Ridge Road and at least one real-terrain pack");
    for listing in listings {
        let listing = listing.expect("installed packs are valid");
        let pack = ExercisePack::open(&listing.root).unwrap();
        let world = Arc::new(pack.load_world().unwrap());
        let mut engine = demo::stage1_engine(world.clone())
            .unwrap_or_else(|e| panic!("preview for '{}' failed: {e}", listing.exercise_id));
        for _ in 0..50 {
            engine.advance().unwrap();
        }
        assert_eq!(engine.tick(), 50, "{}", listing.exercise_id);
        let air = demo::preview_air_path(&world);
        assert_eq!(air.is_some(), !world.air_paths.is_empty(), "{}", listing.exercise_id);
    }
}

#[test]
fn ridge_road_still_previews_the_valley_yard_loop() {
    let assets = AssetRoot::discover(None).unwrap();
    let pack = ExercisePack::open(&assets.exercise_dir("ridge-road")).unwrap();
    let world = pack.load_world().unwrap();
    assert_eq!(demo::preview_air_path(&world).unwrap().as_str(), "valley-yard-loop");
}
