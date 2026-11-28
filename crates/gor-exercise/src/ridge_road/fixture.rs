//! The orientation fixture `fixtures/orientation/valley-yard.json`.
//!
//! It records, for the three named landmarks at Valley Yard, where they are,
//! how high they are as stored and which way round they lie, so that the 2D
//! editor, the 3D scene and the tests can all be checked against one file.

use gor_core::terrain::{ChunkIx, SampleIx};
use gor_core::world::World;
use serde::Serialize;
use std::collections::BTreeSet;

use super::{
    EXERCISE_ID, LOW_FORD, MAST_HILL_SUMMIT, VALLEY_YARD_STOP, VY_BARRIER, VY_DEPOT, VY_TOWER, VY_VACANT_HOUSE,
    YARD_GATE,
};

/// Brush radius that, centred on the gate, reaches into both chunks.
pub(crate) const BRUSH_RADIUS_MM: i64 = 96_000;
/// Height drop used to measure Mast Hill's asymmetry.
pub(crate) const ASYMMETRY_DROP_MM: i64 = 100_000;

const DOC: &str = "Orientation fixture for the Valley Yard area of the fictional Ridge Road exercise. \
Frame: local metres, x east, y north, z up; all lengths in millimetres; no geographic transformation. \
fixture_version: format version of this file. exercise_id: the exercise pack this describes. \
frame: the coordinate frame statement. \
cell_mm: terrain sample spacing; sample (i, j) sits at x_mm = i * cell_mm, y_mm = j * cell_mm. \
z_quantum_mm: the stored height increment (the tolerance for 'agrees within one stored height increment'); \
height_mm = height_q * z_quantum_mm. \
landmarks[]: id and name of each named landmark; sample = {i, j} the terrain sample node it sits on; \
x_mm and y_mm = exercise-wide position of that node; height_q = stored height in quanta (the value in the \
terrain chunk, not an interpolation); height_mm = height_q * z_quantum_mm. \
valley_yard_stop: the Valley Yard inspection stop on the road: stop_id, chainage_um along the route in micrometres, \
x_mm and y_mm = position on the road, ground_z_mm = interpolated terrain height there. \
expected_relations[]: how landmark 'a' lies relative to landmark 'b' in x (east), y (north) and stored height: \
'greater' or 'less'. Mast Hill summit lies north-east of and above the yard gate; Low Ford lies south-west of and \
below it. \
mast_hill_asymmetry: walking along the terrain row through the summit, the horizontal distance from the summit to \
the first sample at least drop_mm below it, towards the west (steep face) and the east (gentle back slope); \
east_over_west_permille = 1000 * east / west. \
straddled_chunks[]: the two terrain chunks (cx, cy) that the Valley Yard area (stop, tower, vacant house, depot and \
barrier) straddles; chunk_boundary gives the shared edge: axis 'x' at position_mm. \
brush_example: a brush centred on the yard gate with radius_mm touches samples owned by touches_chunks, so one \
terrain edit there changes two chunks. \
entities[]: the id, kind, position (x_mm, y_mm) and chunk of the Valley Yard objects: vy-tower (utility tower, \
standing) and vy-vacant-house (the vacant house that the 'After storm' revision removes) among them.";

#[derive(Serialize)]
struct SampleRef {
    i: i64,
    j: i64,
}

#[derive(Serialize)]
struct LandmarkRecord {
    id: &'static str,
    name: String,
    sample: SampleRef,
    x_mm: i64,
    y_mm: i64,
    height_q: i16,
    height_mm: i64,
}

#[derive(Serialize)]
struct StopRecord {
    stop_id: &'static str,
    chainage_um: i64,
    x_mm: i64,
    y_mm: i64,
    ground_z_mm: i64,
}

#[derive(Serialize)]
struct Relation {
    a: &'static str,
    b: &'static str,
    x: &'static str,
    y: &'static str,
    height: &'static str,
}

#[derive(Serialize)]
struct Asymmetry {
    drop_mm: i64,
    west_distance_mm: i64,
    east_distance_mm: i64,
    east_over_west_permille: i64,
}

#[derive(Serialize)]
struct ChunkRef {
    cx: i32,
    cy: i32,
}

#[derive(Serialize)]
struct Boundary {
    axis: &'static str,
    position_mm: i64,
}

#[derive(Serialize)]
struct BrushExample {
    centre: &'static str,
    radius_mm: i64,
    touches_chunks: Vec<ChunkRef>,
}

#[derive(Serialize)]
struct EntityRecord {
    id: &'static str,
    kind: &'static str,
    x_mm: i64,
    y_mm: i64,
    chunk: ChunkRef,
}

#[derive(Serialize)]
struct Fixture {
    #[serde(rename = "_doc")]
    doc: &'static str,
    fixture_version: u32,
    exercise_id: &'static str,
    frame: &'static str,
    cell_mm: i64,
    z_quantum_mm: i64,
    landmarks: Vec<LandmarkRecord>,
    valley_yard_stop: StopRecord,
    expected_relations: Vec<Relation>,
    mast_hill_asymmetry: Asymmetry,
    straddled_chunks: Vec<ChunkRef>,
    chunk_boundary: Boundary,
    brush_example: BrushExample,
    entities: Vec<EntityRecord>,
}

fn chunk_ref(c: ChunkIx) -> ChunkRef {
    ChunkRef { cx: c.cx, cy: c.cy }
}

/// Horizontal distance from `from` along its row, in direction `dir` (+1 east, -1 west), to the first sample
/// at least `drop_mm` below it.
pub(crate) fn distance_to_drop_mm(world: &World, from: SampleIx, dir: i64, drop_mm: i64) -> Option<i64> {
    let spec = world.terrain.spec();
    let top = world.terrain.height_mm(from)?;
    let mut s = from;
    loop {
        s = SampleIx::new(s.i + dir, s.j);
        let h = world.terrain.height_mm(s)?;
        if h <= top - drop_mm {
            return Some((s.i - from.i).abs() * spec.cell_mm);
        }
    }
}

/// Samples within `radius_mm` of `centre` and the chunks that own any of them.
pub(crate) fn chunks_touched_by_brush(world: &World, centre: SampleIx, radius_mm: i64) -> BTreeSet<ChunkIx> {
    let spec = world.terrain.spec();
    let reach = radius_mm / spec.cell_mm + 1;
    let mut out = BTreeSet::new();
    for dj in -reach..=reach {
        for di in -reach..=reach {
            if (di * di + dj * dj) * spec.cell_mm * spec.cell_mm <= radius_mm * radius_mm {
                out.extend(spec.owners(SampleIx::new(centre.i + di, centre.j + dj)));
            }
        }
    }
    out
}

/// Build the fixture text (pretty JSON, two-space indent, trailing newline).
pub(crate) fn build(world: &World) -> String {
    let spec = *world.terrain.spec();
    let lm = |id: &'static str| {
        let l = world.landmarks.get(&gor_core::ids::LandmarkId::new(id).expect("valid id")).expect("landmark exists");
        let pos = spec.sample_pos(l.sample);
        let q = world.terrain.height_q(l.sample).expect("landmark is on terrain");
        LandmarkRecord {
            id,
            name: l.name.clone(),
            sample: SampleRef { i: l.sample.i, j: l.sample.j },
            x_mm: pos.x_mm,
            y_mm: pos.y_mm,
            height_q: q,
            height_mm: spec.q_to_mm(q),
        }
    };
    let summit = lm(MAST_HILL_SUMMIT);
    let ford = lm(LOW_FORD);
    let gate = lm(YARD_GATE);

    let stop_id = gor_core::ids::StopId::new(VALLEY_YARD_STOP).expect("valid id");
    let stop_pos = world.stop_pos(&stop_id).expect("stop is on terrain");
    let stop = &world.stops[&stop_id];

    let yard_entities = [VY_TOWER, VY_VACANT_HOUSE, VY_DEPOT, VY_BARRIER];
    let mut chunks: BTreeSet<ChunkIx> = BTreeSet::new();
    chunks.insert(spec.chunk_of_point(stop_pos.xy()));
    let mut records = Vec::new();
    for id in yard_entities {
        let e = &world.entities[&gor_core::ids::EntityId::new(id).expect("valid id")];
        let c = spec.chunk_of_point(e.pos);
        chunks.insert(c);
        records.push(EntityRecord { id, kind: e.kind.key(), x_mm: e.pos.x_mm, y_mm: e.pos.y_mm, chunk: chunk_ref(c) });
    }
    let straddled: Vec<ChunkIx> = chunks.into_iter().collect();
    assert!(
        straddled.len() == 2 && straddled[0].cy == straddled[1].cy && straddled[1].cx == straddled[0].cx + 1,
        "the Valley Yard area must straddle exactly two east-west neighbouring chunks, got {straddled:?}"
    );
    let boundary_x = spec.chunk_rect(straddled[1]).min.x_mm;

    let gate_sample = SampleIx::new(gate.sample.i, gate.sample.j);
    let touched = chunks_touched_by_brush(world, gate_sample, BRUSH_RADIUS_MM);
    assert_eq!(touched, straddled.iter().copied().collect(), "the example brush must touch exactly the two chunks");

    let summit_sample = SampleIx::new(summit.sample.i, summit.sample.j);
    let west = distance_to_drop_mm(world, summit_sample, -1, ASYMMETRY_DROP_MM).expect("the hill drops to the west");
    let east = distance_to_drop_mm(world, summit_sample, 1, ASYMMETRY_DROP_MM).expect("the hill drops to the east");

    let fixture = Fixture {
        doc: DOC,
        fixture_version: 1,
        exercise_id: EXERCISE_ID,
        frame: "local metres: x east, y north, z up; no geographic transformation",
        cell_mm: spec.cell_mm,
        z_quantum_mm: spec.z_quantum_mm,
        landmarks: vec![summit, ford, gate],
        valley_yard_stop: StopRecord {
            stop_id: VALLEY_YARD_STOP,
            chainage_um: stop.chainage_um,
            x_mm: stop_pos.x_mm,
            y_mm: stop_pos.y_mm,
            ground_z_mm: stop_pos.z_mm,
        },
        expected_relations: vec![
            Relation { a: MAST_HILL_SUMMIT, b: YARD_GATE, x: "greater", y: "greater", height: "greater" },
            Relation { a: LOW_FORD, b: YARD_GATE, x: "less", y: "less", height: "less" },
        ],
        mast_hill_asymmetry: Asymmetry {
            drop_mm: ASYMMETRY_DROP_MM,
            west_distance_mm: west,
            east_distance_mm: east,
            east_over_west_permille: east * 1_000 / west,
        },
        straddled_chunks: straddled.iter().copied().map(chunk_ref).collect(),
        chunk_boundary: Boundary { axis: "x", position_mm: boundary_x },
        brush_example: BrushExample {
            centre: YARD_GATE,
            radius_mm: BRUSH_RADIUS_MM,
            touches_chunks: touched.into_iter().map(chunk_ref).collect(),
        },
        entities: records,
    };
    let mut text = serde_json::to_string_pretty(&fixture).expect("the fixture serialises");
    text.push('\n');
    text
}
