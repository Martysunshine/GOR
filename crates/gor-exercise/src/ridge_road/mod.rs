//! The deterministic generator of the fictional exercise **Ridge Road**: an
//! 80 km civilian inspection road in local metres (`x` east, `y` north,
//! `z` up) with no geographic transformation.
//!
//! [`generate`] builds the whole pack in memory; `gen-ridge-road` writes it to
//! `assets/exercises/ridge-road`, and a golden test proves the committed pack
//! is byte-identical to this output. Nothing here reads the clock, the
//! environment or the platform's maths library: noise comes from a fixed-seed
//! SplitMix64 and all trigonometry from `libm`.

mod field;
mod fixture;
mod rng;
mod route;
mod world;

use gor_core::canon::sha256_hex;
use gor_core::ids::ExerciseId;
use gor_core::pack::{
    AssetEntry, EXERCISE_SCHEMA_VERSION, ExerciseManifest, WORLD_ASSET_PATH, chunk_asset_path, content_hash,
};
use gor_core::route::Route;
use gor_core::terrain::{ChunkSpec, Terrain};
use gor_core::world::{ExerciseKind, ExerciseRef, World, WorldData};
use std::collections::BTreeMap;

use crate::loader::{EXERCISE_PACK_TYPE, GeneratedPack, MANIFEST_FILE};

pub use route::{ArcSpec, analytic_arcs, analytic_design_length_m, final_straight_nominal_m};

pub const EXERCISE_ID: &str = "ridge-road";
pub const ROUTE_ID: &str = "ridge-road";
pub const VALLEY_YARD_STOP: &str = "valley-yard";
pub const VALLEY_YARD_SEGMENT: &str = "seg-041";
pub const VALLEY_YARD_AIR_PATH: &str = "valley-yard-loop";

pub const MAST_HILL_SUMMIT: &str = "mast-hill-summit";
pub const LOW_FORD: &str = "low-ford";
pub const YARD_GATE: &str = "yard-gate";

pub const VY_TOWER: &str = "vy-tower";
pub const VY_VACANT_HOUSE: &str = "vy-vacant-house";
pub const VY_DEPOT: &str = "vy-depot";
pub const VY_BARRIER: &str = "vy-barrier";

pub const PACK_VERSION: &str = "2026.11.28";
pub const GENERATOR: &str = "gor-exercise ridge-road generator v1";
/// Path of the committed pack inside a checkout.
pub const PACK_DIR: &str = "assets/exercises/ridge-road";
/// Path of the committed orientation fixture inside a checkout.
pub const FIXTURE_PATH: &str = "fixtures/orientation/valley-yard.json";

/// Authored route length, metres.
pub const ROUTE_LENGTH_M: i64 = 80_000;
/// Stored coordinate precision, millimetres.
pub const COORDINATE_PRECISION_MM: i64 = 1;
/// Allowed difference between `Route::length_um()` and the authored length.
pub const ROUTE_LENGTH_TOLERANCE_UM: i64 = 1_000;
/// No chord of an arc is longer than this.
pub const ARC_CHORD_MAX_MM: i64 = 25_000;
/// Chunks are generated wherever their area comes within this distance of the road.
pub const TERRAIN_RADIUS_MM: i64 = 1_600_000;

const DESCRIPTION: &str = "Ridge Road is a fictional civilian inspection corridor: an 80 km authored road in local \
metres with rolling terrain, a river valley at River Bridge, a flat built-up section at Millbrook and eight named \
inspection stops. It is not located on the atlas and carries no geographic transformation.";

/// The terrain lattice of Ridge Road: 64 x 64 cells of 16 m per chunk, heights stored in 0.1 m steps.
pub fn chunk_spec() -> ChunkSpec {
    ChunkSpec { cells_per_side: 64, cell_mm: 16_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 }
}

/// A generated pack together with the orientation fixture that describes it.
#[derive(Clone, Debug)]
pub struct RidgeRoadOutput {
    pub pack: GeneratedPack,
    /// Text of `fixtures/orientation/valley-yard.json`.
    pub orientation_fixture: String,
}

/// Generate the Ridge Road pack. Deterministic: the same bytes on every run and platform.
pub fn generate() -> GeneratedPack {
    generate_with_fixture().pack
}

fn pretty<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut text = serde_json::to_string_pretty(value).expect("pack JSON serialises");
    text.push('\n');
    text.into_bytes()
}

/// Generate the pack and the orientation fixture.
pub fn generate_with_fixture() -> RidgeRoadOutput {
    let spec = chunk_spec();
    let built = route::build();
    let route_data = world::route_data(built);
    let route = Route::new(route_data.clone()).expect("the generated route is valid");

    let field = field::Field::new(&route, spec);
    let chunk_ids = field::chunks_near_route(&route, &spec, TERRAIN_RADIUS_MM);
    let mut terrain = Terrain::new(spec).expect("the chunk spec is valid");
    for ix in &chunk_ids {
        terrain.insert_chunk(*ix, field.chunk(*ix)).expect("generated chunks are in range");
    }
    terrain.verify_seams().expect("heights are a pure function of the sample, so seams agree");

    let landmarks = field.landmarks();
    let summit_pos = spec.sample_pos(landmarks.summit);
    let data = WorldData {
        routes: vec![route_data],
        air_paths: vec![world::air_path(&route, &terrain, summit_pos)],
        entities: world::entities(&route),
        stops: world::stops(),
        landmarks: world::landmarks(&landmarks),
        closed_segments: Vec::new(),
    };
    let exercise_id = ExerciseId::new(EXERCISE_ID).expect("valid exercise id");
    let draft = World::from_parts(
        ExerciseRef { exercise_id: exercise_id.clone(), base_hash: "0".repeat(64), revision_id: None },
        "Ridge Road".into(),
        ExerciseKind::Authored,
        terrain.clone(),
        data,
    )
    .expect("the generated world is consistent");

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.insert(WORLD_ASSET_PATH.into(), pretty(&draft.to_data()));
    for ix in terrain.chunk_ids() {
        files.insert(chunk_asset_path(ix), terrain.chunk(ix).expect("chunk is loaded").to_le_bytes());
    }
    let mut assets: Vec<AssetEntry> = files
        .iter()
        .map(|(path, bytes)| AssetEntry { path: path.clone(), bytes: bytes.len() as u64, sha256: sha256_hex(bytes) })
        .collect();
    assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));

    let manifest = ExerciseManifest {
        schema_version: EXERCISE_SCHEMA_VERSION,
        pack_type: EXERCISE_PACK_TYPE.into(),
        exercise_id,
        pack_version: PACK_VERSION.into(),
        title: "Ridge Road".into(),
        kind: ExerciseKind::Authored,
        description: DESCRIPTION.into(),
        frame: "local metres: x east, y north, z up; no geographic transformation".into(),
        chunk_spec: spec,
        chunks: terrain.chunk_ids().collect(),
        coordinate_precision_mm: COORDINATE_PRECISION_MM,
        route_length_tolerance_um: ROUTE_LENGTH_TOLERANCE_UM,
        generator: GENERATOR.into(),
        geo_source: None,
        content_hash: content_hash(&assets),
        assets,
    };
    files.insert(MANIFEST_FILE.into(), pretty(&manifest));

    // The fixture describes the baseline world exactly as a loader will build it.
    let baseline = World::from_parts(
        ExerciseRef {
            exercise_id: manifest.exercise_id.clone(),
            base_hash: manifest.content_hash.clone(),
            revision_id: None,
        },
        manifest.title.clone(),
        manifest.kind,
        terrain,
        draft.to_data(),
    )
    .expect("the baseline world is consistent");
    let orientation_fixture = fixture::build(&baseline);

    RidgeRoadOutput { pack: GeneratedPack { manifest, files }, orientation_fixture }
}
