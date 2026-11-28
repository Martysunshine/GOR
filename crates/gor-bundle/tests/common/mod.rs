//! The Ridge Road "After storm" demonstration, built only through the public
//! APIs of the other crates (the same commands the UI issues).
//!
//! Shared by `final_demo_question.rs` and `bundle_safety.rs`.

#![allow(dead_code)]

use gor_core::canon::sha256_hex;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::ids::{
    AirPathId, CommandId, EntityId, EventId, PlanId, ProfileId, RevisionId, RouteId, SegmentId, StopId, VehicleId,
};
use gor_core::terrain::ChunkIx;
use gor_core::world::World;
use gor_exercise::ExercisePack;
use gor_profiles::{ProfileRegistry, VehicleProfile};
use gor_scenario::{Brush, Draft, EditCommand, Falloff, Revision, plan_brush};
use gor_sim::{
    Engine, RunManifest, RunPlan, RunRecord, Task, TimedEvent, TimedEventKind, VehicleAssignment, Weather,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// The real Ridge Road pack of the repository.
pub fn pack_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/exercises/ridge-road")
}

/// `path -> sha256` of every file of a directory tree (pack-relative, `/` separated).
pub fn hash_tree(root: &std::path::Path) -> BTreeMap<String, String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(rel, sha256_hex(&std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

pub fn baseline_world() -> World {
    ExercisePack::open(&pack_root()).expect("pack opens").load_world().expect("pack loads")
}

fn cid(s: &str) -> CommandId {
    CommandId::new(s).unwrap()
}

/// Build "After storm" on a fresh baseline through `Draft` and `plan_brush`.
/// Returns the revision, the draft's state hash and the chunks the terrain patch touched.
pub fn build_after_storm(base: &World) -> (Revision, String, Vec<ChunkIx>) {
    let mut draft = Draft::new(Arc::new(base.clone()), None);
    // The tower falls.
    draft
        .apply(EditCommand::SetEntityStatus {
            command_id: cid("storm-01-topple-tower"),
            entity_id: EntityId::new("vy-tower").unwrap(),
            status: EntityStatus::Fallen,
        })
        .expect("topple the tower");
    // The vacant house is removed.
    draft
        .apply(EditCommand::RemoveEntity {
            command_id: cid("storm-02-remove-house"),
            entity_id: EntityId::new("vy-vacant-house").unwrap(),
        })
        .expect("remove the house");
    // One debris pile near Valley Yard, with the draft's deterministic new ID.
    let debris_id = draft.new_entity_id(EntityKind::Debris);
    draft
        .apply(EditCommand::AddEntity {
            command_id: cid("storm-03-add-debris"),
            entity: Entity {
                id: debris_id,
                kind: EntityKind::Debris,
                name: "Storm debris".into(),
                pos: PointMm::new(29_660_000, 17_990_000),
                yaw_mdeg: 0,
                shape: Shape::Pile { radius_mm: 4_000, height_mm: 1_500 },
                status: EntityStatus::Present,
            },
        })
        .expect("add debris");
    // The Valley Yard segment closes.
    draft
        .apply(EditCommand::CloseSegment {
            command_id: cid("storm-04-close-seg-041"),
            segment_id: SegmentId::new("seg-041").unwrap(),
        })
        .expect("close seg-041");
    // Terrain at the yard gate is raised by 2 m; the gate sits 48 m west of the
    // boundary between chunks (28, 17) and (29, 17), so an 80 m brush crosses it.
    let patch = plan_brush(
        draft.current(),
        &Brush {
            command_id: cid("storm-05-raise-gate"),
            center: PointMm::new(29_648_000, 17_984_000),
            radius_mm: 80_000,
            delta_mm: 2_000,
            falloff: Falloff::Smooth,
        },
    )
    .expect("plan the brush");
    let applied = draft.apply(patch).expect("apply the terrain patch");
    let chunks = applied.affected_chunks().to_vec();
    let revision = Revision::from_draft(&draft, RevisionId::new("after-storm").unwrap(), "After storm");
    (revision, draft.current().state_hash(), chunks)
}

/// The author-created drone profile: `ridge-camera-v1` duplicated with an 8-slot buffer.
pub fn small_buffer_camera() -> VehicleProfile {
    let camera = gor_profiles::builtin_profiles().remove(0);
    let mut p = camera.duplicate(ProfileId::new("ridge-camera-small-buffer").unwrap(), "Ridge camera (8-slot buffer)");
    p.buffer_limit = 8;
    assert_eq!(p.on_service_outage, gor_profiles::OutageBehaviour::BufferObservations);
    p
}

/// Duration of the demonstration run, in ticks. The rover needs about 1 853
/// ticks to reach 47 km (see `final_demo_question.rs`), so 1 900 covers it.
pub const DURATION_TICKS: u64 = 1_900;
/// Telemetry outage `[200, 250)`: ticks 200..=249.
pub const OUTAGE_START: u64 = 200;
pub const OUTAGE_END: u64 = 250;

/// The plan for one world (baseline or "After storm"); everything but the
/// exercise reference is identical, so the pair is matched.
pub fn plan_for(world: &World, registry: &mut ProfileRegistry) -> RunPlan {
    let rover = registry.latest(&ProfileId::new("valley-rover-v1").unwrap()).unwrap().version_ref();
    let drone = registry.add(small_buffer_camera());
    RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("ridge-storm-check").unwrap(),
        title: "Ridge Road storm check".into(),
        exercise: world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: DURATION_TICKS,
        seed: 424_242,
        weather: Weather::Clear,
        vehicles: vec![
            VehicleAssignment {
                vehicle_id: VehicleId::new("rover-1").unwrap(),
                name: "Valley rover".into(),
                profile_id: rover.profile_id.clone(),
                profile_hash: rover.hash.clone(),
                depart_tick: Some(0),
                task: Task::Road {
                    route_id: RouteId::new("ridge-road").unwrap(),
                    start_um: 36_000_000_000,
                    end_um: 47_000_000_000,
                    stops: ["mast-hill", "valley-yard", "ridge-pumping"].iter().map(|s| StopId::new(*s).unwrap()).collect(),
                },
            },
            VehicleAssignment {
                vehicle_id: VehicleId::new("drone-1").unwrap(),
                name: "Yard drone".into(),
                profile_id: drone.profile_id.clone(),
                profile_hash: drone.hash.clone(),
                depart_tick: Some(0),
                task: Task::AirPath { path_id: AirPathId::new("valley-yard-loop").unwrap(), laps: 3 },
            },
        ],
        events: vec![TimedEvent {
            id: EventId::new("outage-1").unwrap(),
            kind: TimedEventKind::TelemetryOutage,
            start_tick: OUTAGE_START,
            end_tick: OUTAGE_END,
        }],
    }
}

pub fn run(world: &World, registry: &mut ProfileRegistry) -> RunRecord {
    let plan = plan_for(world, registry);
    let manifest = RunManifest::compile(world, &plan, registry).unwrap_or_else(|e| panic!("plan does not compile: {e:?}"));
    let mut engine = Engine::new(Arc::new(world.clone()), manifest).expect("engine");
    engine.run_to_end();
    RunRecord::from_engine(&engine)
}

/// Everything the tests share, built once per test binary.
pub struct Demo {
    pub base: World,
    pub revision: Revision,
    pub storm_world: World,
    pub storm_chunks: Vec<ChunkIx>,
    pub baseline: RunRecord,
    pub variant: RunRecord,
}

pub fn demo() -> &'static Demo {
    static DEMO: OnceLock<Demo> = OnceLock::new();
    DEMO.get_or_init(|| {
        let base = baseline_world();
        let (revision, draft_hash, storm_chunks) = build_after_storm(&base);
        let storm_world = revision.replay(&base).expect("the revision replays on the baseline");
        assert_eq!(storm_world.state_hash(), draft_hash, "replay reproduces the draft");
        let mut registry = ProfileRegistry::with_builtins();
        let baseline = run(&base, &mut registry);
        let variant = run(&storm_world, &mut registry);
        Demo { base, revision, storm_world, storm_chunks, baseline, variant }
    })
}

/// The demonstration comparison bundle, built once.
pub fn demo_bundle() -> &'static Vec<u8> {
    static BUNDLE: OnceLock<Vec<u8>> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let d = demo();
        gor_bundle::export_comparison(&gor_bundle::ComparisonBundleInputs {
            pack_root: &pack_root(),
            world: &d.base,
            baseline: gor_bundle::RunInput { record: &d.baseline, revision: None },
            variant: gor_bundle::RunInput { record: &d.variant, revision: Some(&d.revision) },
            git_describe: None,
        })
        .expect("export")
    })
}

// ---------------------------------------------------------------------------
// Raw archive editing for the damage tests (bypasses the crate's own reader).
// ---------------------------------------------------------------------------

/// Every entry of a zip, in order, read with the zip crate directly.
pub fn unzip(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        out.insert(f.name().to_string(), data);
    }
    out
}

/// Write entries as a zip in the given order (no sorting, deflate).
pub fn zip_entries(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        w.start_file(name.as_str(), options).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// `SHA256SUMS` text for the entries (all but `SHA256SUMS`).
pub fn sums_for(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut text = String::new();
    for (p, b) in files {
        if p != "SHA256SUMS" {
            text.push_str(&format!("{}  {}\n", sha256_hex(b), p));
        }
    }
    text.into_bytes()
}

/// Rebuild a bundle after `edit`, recomputing `SHA256SUMS` so only the edit's
/// own effect (not a checksum mismatch) is under test.
pub fn rewrite(bytes: &[u8], edit: impl FnOnce(&mut BTreeMap<String, Vec<u8>>)) -> Vec<u8> {
    let mut files = unzip(bytes);
    edit(&mut files);
    let sums = sums_for(&files);
    files.insert("SHA256SUMS".to_string(), sums);
    zip_entries(&files.into_iter().collect::<Vec<_>>())
}

/// Rebuild a bundle after `edit` **without** touching `SHA256SUMS`.
pub fn tamper(bytes: &[u8], edit: impl FnOnce(&mut BTreeMap<String, Vec<u8>>)) -> Vec<u8> {
    let mut files = unzip(bytes);
    edit(&mut files);
    zip_entries(&files.into_iter().collect::<Vec<_>>())
}

/// Flip one byte of the entry `name` inside the compressed archive bytes.
pub fn flip_stored_byte(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let (start, len) = {
        let f = archive.by_name(name).unwrap();
        (f.data_start() as usize, f.compressed_size() as usize)
    };
    assert!(len > 0, "{name} has compressed data");
    let mut out = bytes.to_vec();
    out[start + len / 2] ^= 0x01;
    out
}
