//! Builds the on-disk spatial index from a PBF extract in a few streaming passes with bounded memory.
//!
//! 1. Backwards from the end of the file (the file is sorted nodes, ways, relations): relations first (which ways
//!    do multipolygons need?), then ways. Kept ways go to a temporary file; every node id they reference goes to a
//!    sorted, de-duplicated spill (runs of `spill_nodes` ids on disk).
//! 2. Forwards through the nodes: a merge against the sorted needed ids writes `nodes.bin` (sorted records of
//!    id, lat, lon); tagged infrastructure nodes (towers, poles, places, military, substations) are kept directly.
//! 3. The temporary ways are read back once and resolved against `nodes.bin` (sparse index + block cache); member
//!    ways of relations are kept in memory to assemble the relations.
//! 4. Elements are bucketed by tile, then each bucket is sorted and written as one compressed file per tile and
//!    kind (`tiles/<ix>/<iy><b|r|o|l>.gax`) plus `manifest.json`, which is written last.
//!
//! Version 2 adds the map-layer elements (land cover, all highways, rail, trees; file kind `l`). A version-1
//! index still serves every other class.

use crate::error::{AreaError, Cancel, Event, Reporter};
use crate::extract::md5;
use crate::extract::model::*;
use crate::extract::pbf::{self, BlobKind, BlobMeta, PbfError, RelMember, Sink, Want};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const INDEX_VERSION: u32 = 2;
/// The oldest index version this build still reads (without the map-layer classes).
pub const MIN_INDEX_VERSION: u32 = 1;
pub const STEP: &str = "extract-index";
const NODE_REC: usize = 16;
const BLOCK_RECS: usize = 256;

#[derive(Clone, Debug)]
pub struct IndexOptions {
    pub pbf: PathBuf,
    /// The index is written to `<cache_dir>/extract/`.
    pub cache_dir: PathBuf,
    /// Needed node ids held in memory before a sorted run is spilled to disk (8 bytes each).
    pub spill_nodes: usize,
    /// Blocks (4 KiB) of `nodes.bin` cached while resolving ways.
    pub node_cache_blocks: usize,
    /// Tile buckets of the final sort.
    pub buckets: usize,
    /// MD5 of the PBF when already known (e.g. verified by the download); computed otherwise.
    pub md5: Option<String>,
}

impl IndexOptions {
    pub fn new(pbf: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Self {
        IndexOptions { pbf: pbf.into(), cache_dir: cache_dir.into(), spill_nodes: 16_000_000, node_cache_blocks: 16_384, buckets: 256, md5: None }
    }
}

#[derive(Clone, Debug, Default)]
pub struct IndexReport {
    pub osm_timestamp: String,
    pub pbf_bytes: u64,
    pub pbf_md5: String,
    pub index_dir: PathBuf,
    pub tiles: u64,
    pub tile_files: u64,
    pub index_bytes: u64,
    pub nodes_scanned: u64,
    pub nodes_kept: u64,
    pub ways_kept: u64,
    pub relations_kept: u64,
    pub needed_nodes: u64,
    pub spill_runs: usize,
    pub seconds: f64,
}

fn err(path: &Path, what: impl std::fmt::Display) -> AreaError {
    AreaError::new(STEP, format!("{}: {what}", path.display()), "download the extract again (gor-area extract download) and run the index again")
}

fn perr(path: &Path, e: &PbfError) -> AreaError {
    err(path, e)
}

fn ioe(what: &str, path: &Path, e: &std::io::Error) -> AreaError {
    AreaError::io(STEP, what, path, e)
}

fn pio(e: std::io::Error) -> PbfError {
    PbfError::Io(e.to_string())
}

// ---- needed-node spill ----------------------------------------------------------------------------------

struct Spill {
    buf: Vec<i64>,
    limit: usize,
    dir: PathBuf,
    runs: Vec<PathBuf>,
}

impl Spill {
    fn push(&mut self, id: i64) -> Result<(), PbfError> {
        self.buf.push(id);
        if self.buf.len() >= self.limit { self.flush() } else { Ok(()) }
    }
    fn flush(&mut self) -> Result<(), PbfError> {
        if self.buf.is_empty() {
            return Ok(());
        }
        self.buf.sort_unstable();
        self.buf.dedup();
        let path = self.dir.join(format!("needed_{:04}.run", self.runs.len()));
        let mut w = BufWriter::new(File::create(&path).map_err(pio)?);
        for id in &self.buf {
            w.write_all(&id.to_le_bytes()).map_err(pio)?;
        }
        w.flush().map_err(pio)?;
        self.runs.push(path);
        self.buf.clear();
        Ok(())
    }
}

/// K-way merge of the sorted runs, each id once.
struct Needed {
    readers: Vec<(BufReader<File>, Option<i64>)>,
}

impl Needed {
    fn open(runs: &[PathBuf]) -> std::io::Result<Needed> {
        let mut readers = Vec::new();
        for r in runs {
            let mut br = BufReader::with_capacity(1 << 16, File::open(r)?);
            let head = Self::read(&mut br);
            readers.push((br, head));
        }
        Ok(Needed { readers })
    }
    fn read(r: &mut BufReader<File>) -> Option<i64> {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).ok().map(|()| i64::from_le_bytes(b))
    }
    fn next(&mut self) -> Option<i64> {
        let min = self.readers.iter().filter_map(|(_, h)| *h).min()?;
        for (r, h) in &mut self.readers {
            if *h == Some(min) {
                *h = Self::read(r);
            }
        }
        Some(min)
    }
}

// ---- bucketed output ----------------------------------------------------------------------------------------

struct Emitter {
    dir: PathBuf,
    writers: Vec<Option<BufWriter<File>>>,
    kept: [u64; 3],
}

/// Keys that make a relation worth keeping (then judged by `files_of`).
const REL_KEYS: [&str; 8] = ["building", "natural", "landuse", "power", "military", "leisure", "water", "waterway"];
/// Keys that make a way worth keeping.
const WAY_KEYS: [&str; 10] = ["building", "highway", "power", "natural", "waterway", "landuse", "military", "leisure", "railway", "water"];
/// Keys that make a node worth keeping.
const NODE_KEYS: [&str; 6] = ["power", "place", "military", "landuse", "building", "natural"];

impl Emitter {
    fn bucket_of(&self, ix: i64, iy: i64) -> usize {
        (ix.wrapping_mul(73_856_093) ^ iy.wrapping_mul(19_349_663)).rem_euclid(self.writers.len() as i64) as usize
    }

    fn emit(&mut self, r: &Rec) -> Result<(), PbfError> {
        let files = files_of(r.kind, &r.tags);
        if files.is_empty() {
            return Ok(());
        }
        let enc = r.encode();
        let tiles = tiles_of(r);
        if tiles.is_empty() {
            return Ok(());
        }
        self.kept[r.kind as usize] += 1;
        for (ix, iy) in tiles {
            let b = self.bucket_of(ix, iy);
            if self.writers[b].is_none() {
                let p = self.dir.join(format!("bucket_{b:03}.tmp"));
                self.writers[b] = Some(BufWriter::with_capacity(1 << 15, File::create(p).map_err(pio)?));
            }
            let w = self.writers[b].as_mut().expect("just created");
            for &f in &files {
                let len = (4 + 4 + 1 + 1 + 8 + enc.len()) as u32;
                w.write_all(&len.to_le_bytes()).map_err(pio)?;
                w.write_all(&(ix as i32).to_le_bytes()).map_err(pio)?;
                w.write_all(&(iy as i32).to_le_bytes()).map_err(pio)?;
                w.write_all(&[f, r.kind]).map_err(pio)?;
                w.write_all(&r.id.to_le_bytes()).map_err(pio)?;
                w.write_all(&enc).map_err(pio)?;
            }
        }
        Ok(())
    }
}

// ---- pass 1 sinks --------------------------------------------------------------------------------------------------

struct RelRec {
    id: i64,
    tags: Tags,
    members: Vec<(i64, String)>,
}

struct RelSink<'a> {
    rels: &'a mut Vec<RelRec>,
    member_ways: &'a mut HashSet<i64>,
}

fn kept_tags(tags: &[(&str, &str)]) -> Tags {
    tags.iter().filter(|(k, _)| keep_tag(k)).map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
}

impl Sink for RelSink<'_> {
    fn node(&mut self, _: i64, _: i64, _: i64, _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
    fn way(&mut self, _: i64, _: &[i64], _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
    fn relation(&mut self, id: i64, members: &[RelMember], tags: &[(&str, &str)]) -> Result<(), PbfError> {
        if !tags.iter().any(|(k, _)| REL_KEYS.contains(k)) {
            return Ok(());
        }
        let t = kept_tags(tags);
        if files_of(T_REL, &t).is_empty() {
            return Ok(());
        }
        let m: Vec<(i64, String)> = members.iter().filter(|m| m.kind == 1).map(|m| (m.id, m.role.to_string())).collect();
        if m.is_empty() {
            return Ok(());
        }
        self.member_ways.extend(m.iter().map(|x| x.0));
        self.rels.push(RelRec { id, tags: t, members: m });
        Ok(())
    }
}

struct WaySink<'a> {
    member_ways: &'a HashSet<i64>,
    out: &'a mut BufWriter<File>,
    spill: &'a mut Spill,
    scratch: Vec<u8>,
    kept: u64,
}

impl Sink for WaySink<'_> {
    fn node(&mut self, _: i64, _: i64, _: i64, _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
    fn relation(&mut self, _: i64, _: &[RelMember], _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
    fn way(&mut self, id: i64, refs: &[i64], tags: &[(&str, &str)]) -> Result<(), PbfError> {
        let member = self.member_ways.contains(&id);
        if !member && !tags.iter().any(|(k, _)| WAY_KEYS.contains(k)) {
            return Ok(());
        }
        let t = kept_tags(tags);
        if !member && files_of(T_WAY, &t).is_empty() {
            return Ok(());
        }
        let rec = Rec { kind: T_WAY, id, tags: t, nodes: refs.to_vec(), pts: Vec::new(), members: Vec::new() };
        self.scratch.clear();
        self.scratch.push(u8::from(member));
        self.scratch.extend_from_slice(&rec.encode());
        self.out.write_all(&(self.scratch.len() as u32).to_le_bytes()).map_err(pio)?;
        self.out.write_all(&self.scratch).map_err(pio)?;
        for r in refs {
            self.spill.push(*r)?;
        }
        self.kept += 1;
        Ok(())
    }
}

// ---- pass 2 sink ------------------------------------------------------------------------------------------------------

struct NodeSink<'a> {
    needed: &'a mut Needed,
    cur: Option<i64>,
    out: &'a mut BufWriter<File>,
    sparse: &'a mut Vec<i64>,
    written: u64,
    scanned: u64,
    last: i64,
    emitter: &'a mut Emitter,
}

impl Sink for NodeSink<'_> {
    fn node(&mut self, id: i64, lat: i64, lon: i64, tags: &[(&str, &str)]) -> Result<(), PbfError> {
        if self.scanned > 0 && id <= self.last {
            return Err(PbfError::Corrupt(format!("node {id} follows node {} (the nodes are not sorted by id)", self.last)));
        }
        self.last = id;
        self.scanned += 1;
        while self.cur.is_some_and(|c| c < id) {
            self.cur = self.needed.next();
        }
        if self.cur == Some(id) {
            if self.written.is_multiple_of(BLOCK_RECS as u64) {
                self.sparse.push(id);
            }
            self.out.write_all(&id.to_le_bytes()).map_err(pio)?;
            self.out.write_all(&(lat as i32).to_le_bytes()).map_err(pio)?;
            self.out.write_all(&(lon as i32).to_le_bytes()).map_err(pio)?;
            self.written += 1;
            self.cur = self.needed.next();
        }
        if !tags.is_empty() && tags.iter().any(|(k, _)| NODE_KEYS.contains(k)) {
            let t = kept_tags(tags);
            if !files_of(T_NODE, &t).is_empty() {
                self.emitter.emit(&Rec { kind: T_NODE, id, tags: t, nodes: vec![], pts: vec![(lat as i32, lon as i32)], members: vec![] })?;
            }
        }
        Ok(())
    }
    fn way(&mut self, _: i64, _: &[i64], _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
    fn relation(&mut self, _: i64, _: &[RelMember], _: &[(&str, &str)]) -> Result<(), PbfError> {
        Ok(())
    }
}

// ---- node store ----------------------------------------------------------------------------------------------------------

struct NodeStore {
    file: File,
    sparse: Vec<i64>,
    count: u64,
    cache: HashMap<usize, Vec<u8>>,
    cap: usize,
}

impl NodeStore {
    fn get(&mut self, id: i64) -> std::io::Result<Option<(i32, i32)>> {
        let k = self.sparse.partition_point(|&s| s <= id);
        if k == 0 {
            return Ok(None);
        }
        let blk = k - 1;
        if !self.cache.contains_key(&blk) {
            if self.cache.len() >= self.cap {
                self.cache.clear();
            }
            let first = (blk * BLOCK_RECS) as u64;
            let n = (self.count - first).min(BLOCK_RECS as u64) as usize;
            let mut b = vec![0u8; n * NODE_REC];
            self.file.seek(SeekFrom::Start(first * NODE_REC as u64))?;
            self.file.read_exact(&mut b)?;
            self.cache.insert(blk, b);
        }
        let b = &self.cache[&blk];
        let (mut lo, mut hi) = (0usize, b.len() / NODE_REC);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let r = &b[mid * NODE_REC..(mid + 1) * NODE_REC];
            let rid = i64::from_le_bytes(r[..8].try_into().expect("8 bytes"));
            match rid.cmp(&id) {
                std::cmp::Ordering::Equal => {
                    return Ok(Some((i32::from_le_bytes(r[8..12].try_into().expect("4")), i32::from_le_bytes(r[12..16].try_into().expect("4")))));
                }
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        Ok(None)
    }
}

// ---- the build ----------------------------------------------------------------------------------------------------------

fn ev(rep: &dyn Reporter, detail: impl Into<String>, done: u64, total: u64) {
    rep.event(&Event { step: STEP, detail: detail.into(), done, total });
}

pub fn extract_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("extract")
}

fn read_exact_opt(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        let n = r.read(&mut buf[got..])?;
        if n == 0 {
            return if got == 0 { Ok(false) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) };
        }
        got += n;
    }
    Ok(true)
}

pub fn build_index(opts: &IndexOptions, cancel: &Cancel, rep: &dyn Reporter) -> Result<IndexReport, AreaError> {
    let started = Instant::now();
    let pbf_path = &opts.pbf;
    let new_dir = opts.cache_dir.join("extract.new");
    let work = opts.cache_dir.join("extract.work");
    for d in [&new_dir, &work] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).map_err(|e| ioe("cannot create", d, &e))?;
    }
    let result = build_inner(opts, cancel, rep, &new_dir, &work);
    let _ = std::fs::remove_dir_all(&work);
    match result {
        Ok(mut r) => {
            let final_dir = extract_dir(&opts.cache_dir);
            let _ = std::fs::remove_dir_all(&final_dir);
            std::fs::rename(&new_dir, &final_dir).map_err(|e| ioe("cannot move the finished index into place", &final_dir, &e))?;
            r.index_dir = final_dir;
            r.seconds = started.elapsed().as_secs_f64();
            Ok(r)
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&new_dir);
            let _ = pbf_path;
            Err(e)
        }
    }
}

fn build_inner(opts: &IndexOptions, cancel: &Cancel, rep: &dyn Reporter, out_dir: &Path, work: &Path) -> Result<IndexReport, AreaError> {
    let path = opts.pbf.as_path();
    let pe = |e: PbfError| perr(path, &e);
    let pio_e = |e: PbfError| match e {
        PbfError::Io(s) => err(path, format!("read error: {s}")),
        other => perr(path, &other),
    };
    let meta = std::fs::metadata(path).map_err(|e| ioe("cannot open the extract", path, &e))?;

    // ---- header ----
    ev(rep, "reading the file structure", 0, 1);
    let blobs = pbf::scan_blobs(path).map_err(pe)?;
    let mut f0 = File::open(path).map_err(|e| ioe("cannot open", path, &e))?;
    let header = pbf::parse_header(&pbf::read_blob(&mut f0, &blobs[0]).map_err(pe)?).map_err(pe)?;
    for r in &header.required {
        if !matches!(r.as_str(), "OsmSchema-V0.6" | "DenseNodes" | "HistoricalInformation") {
            return Err(err(path, format!("the file requires the unsupported PBF feature '{r}'")));
        }
    }
    if !header.optional.iter().any(|o| o == "Sort.Type_then_ID") {
        return Err(err(path, "the file is not sorted by type then id (no Sort.Type_then_ID in its header); Geofabrik extracts are"));
    }
    let data: Vec<BlobMeta> = blobs.iter().filter(|b| b.kind == BlobKind::Data).cloned().collect();
    if data.is_empty() {
        return Err(err(path, "the file has no data blocks"));
    }
    let osm_timestamp = header.replication_timestamp.map(iso_from_epoch).unwrap_or_default();
    let md5 = match &opts.md5 {
        Some(m) => m.clone(),
        None => {
            ev(rep, "checksum of the extract", 0, meta.len());
            md5::md5_file(path, |d| {
                if d % (64 << 20) < (1 << 20) {
                    ev(rep, "checksum of the extract", d, meta.len());
                }
            })
            .map_err(|e| ioe("cannot read", path, &e))?
        }
    };
    let total_blocks = data.len() as u64;

    // ---- pass 1: relations, then ways (backwards) ----
    let mut member_ways: HashSet<i64> = HashSet::new();
    let mut rels: Vec<RelRec> = Vec::new();
    let ways_path = work.join("ways.tmp");
    let mut ways_out = BufWriter::with_capacity(1 << 20, File::create(&ways_path).map_err(|e| ioe("cannot create", &ways_path, &e))?);
    let mut spill = Spill { buf: Vec::new(), limit: opts.spill_nodes.max(1), dir: work.to_path_buf(), runs: Vec::new() };
    let mut ways_kept = 0u64;
    {
        let rx = pbf::stream_blobs(path, data.iter().rev().cloned().collect());
        let mut done = 0u64;
        let mut ways_started = false;
        for blk in rx {
            cancel.check(STEP)?;
            let blk = blk.map_err(pio_e)?;
            done += 1;
            let present = pbf::visit_block(
                &blk,
                Want { nodes: false, ways: false, relations: true },
                &mut RelSink { rels: &mut rels, member_ways: &mut member_ways },
            )
            .map_err(pe)?;
            if present.ways {
                ways_started = true;
                let mut ws = WaySink { member_ways: &member_ways, out: &mut ways_out, spill: &mut spill, scratch: Vec::new(), kept: 0 };
                pbf::visit_block(&blk, Want { nodes: false, ways: true, relations: false }, &mut ws).map_err(pe)?;
                ways_kept += ws.kept;
            }
            if present.nodes {
                break;
            }
            if done.is_multiple_of(16) {
                ev(rep, if ways_started { "pass 1/3: ways" } else { "pass 1/3: relations" }, done, total_blocks);
            }
        }
    }
    ways_out.flush().map_err(|e| ioe("cannot write", &ways_path, &e))?;
    drop(ways_out);
    spill.flush().map_err(pe)?;
    rels.sort_by_key(|r| r.id);
    let spill_runs = spill.runs.len();

    // ---- pass 2: nodes (forwards) ----
    let nodes_path = work.join("nodes.bin");
    let bucket_dir = work.join("buckets");
    std::fs::create_dir_all(&bucket_dir).map_err(|e| ioe("cannot create", &bucket_dir, &e))?;
    let nb = opts.buckets.max(1);
    let mut emitter = Emitter { dir: bucket_dir.clone(), writers: (0..nb).map(|_| None).collect(), kept: [0; 3] };
    let mut sparse: Vec<i64> = Vec::new();
    let (nodes_scanned, nodes_written);
    {
        let mut needed = Needed::open(&spill.runs).map_err(|e| ioe("cannot read the node spill", work, &e))?;
        let cur = needed.next();
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&nodes_path).map_err(|e| ioe("cannot create", &nodes_path, &e))?);
        let mut sink = NodeSink { needed: &mut needed, cur, out: &mut out, sparse: &mut sparse, written: 0, scanned: 0, last: i64::MIN, emitter: &mut emitter };
        let rx = pbf::stream_blobs(path, data.clone());
        let mut done = 0u64;
        for blk in rx {
            cancel.check(STEP)?;
            let blk = blk.map_err(pio_e)?;
            done += 1;
            let present = pbf::visit_block(&blk, Want { nodes: true, ways: false, relations: false }, &mut sink).map_err(pe)?;
            if !present.nodes || present.ways || present.relations {
                break;
            }
            if done.is_multiple_of(16) {
                ev(rep, "pass 2/3: nodes", done, total_blocks);
            }
        }
        nodes_scanned = sink.scanned;
        nodes_written = sink.written;
        out.flush().map_err(|e| ioe("cannot write", &nodes_path, &e))?;
    }
    for r in &spill.runs {
        let _ = std::fs::remove_file(r);
    }

    // ---- pass 3: resolve the ways and relations ----
    ev(rep, "pass 3/3: resolving ways", 0, ways_kept);
    let mut store = NodeStore { file: File::open(&nodes_path).map_err(|e| ioe("cannot read", &nodes_path, &e))?, sparse, count: nodes_written, cache: HashMap::new(), cap: opts.node_cache_blocks.max(1) };
    let mut member_geom: HashMap<i64, Vec<(i32, i32)>> = HashMap::new();
    {
        let mut rd = BufReader::with_capacity(1 << 20, File::open(&ways_path).map_err(|e| ioe("cannot read", &ways_path, &e))?);
        let mut done = 0u64;
        let mut buf = Vec::new();
        loop {
            let mut l = [0u8; 4];
            if !read_exact_opt(&mut rd, &mut l).map_err(|e| ioe("cannot read", &ways_path, &e))? {
                break;
            }
            buf.resize(u32::from_le_bytes(l) as usize, 0);
            rd.read_exact(&mut buf).map_err(|e| ioe("cannot read", &ways_path, &e))?;
            let member = buf[0] == 1;
            let mut rec = Rec::decode(&buf[1..]).map_err(pe)?;
            let (mut nodes, mut pts) = (Vec::with_capacity(rec.nodes.len()), Vec::with_capacity(rec.nodes.len()));
            for n in &rec.nodes {
                if let Some(p) = store.get(*n).map_err(|e| ioe("cannot read", &nodes_path, &e))? {
                    nodes.push(*n);
                    pts.push(p);
                }
            }
            done += 1;
            if done.is_multiple_of(200_000) {
                cancel.check(STEP)?;
                ev(rep, "pass 3/3: resolving ways", done, ways_kept);
            }
            if pts.len() < 2 {
                continue;
            }
            rec.nodes = nodes;
            rec.pts = pts;
            if member {
                member_geom.insert(rec.id, rec.pts.clone());
            }
            emitter.emit(&rec).map_err(pe)?;
        }
    }
    drop(store);
    let mut relations_kept = 0u64;
    for r in rels {
        let members: Vec<RMember> =
            r.members.iter().filter_map(|(id, role)| member_geom.get(id).map(|p| RMember { id: *id, role: role.clone(), pts: p.clone() })).collect();
        if members.is_empty() {
            continue;
        }
        relations_kept += 1;
        emitter.emit(&Rec { kind: T_REL, id: r.id, tags: r.tags, nodes: vec![], pts: vec![], members }).map_err(pe)?;
    }
    drop(member_geom);
    for w in emitter.writers.iter_mut().flatten() {
        w.flush().map_err(|e| ioe("cannot write", &bucket_dir, &e))?;
    }
    emitter.writers.iter_mut().for_each(|w| *w = None);
    let _ = std::fs::remove_file(&ways_path);
    let _ = std::fs::remove_file(&nodes_path);

    // ---- finalise: sort buckets into tile files ----
    cancel.check(STEP)?;
    let mut counts: BTreeMap<String, [u32; 4]> = BTreeMap::new();
    let (mut tile_files, mut index_bytes) = (0u64, 0u64);
    for b in 0..nb {
        if b % 8 == 0 {
            cancel.check(STEP)?;
            ev(rep, "writing tile files", b as u64, nb as u64);
        }
        let p = bucket_dir.join(format!("bucket_{b:03}.tmp"));
        let Ok(bytes) = std::fs::read(&p) else { continue };
        let (files, n_bytes) = write_bucket(&bytes, out_dir, &mut counts).map_err(|e| ioe("cannot write tile files in", out_dir, &e))?;
        tile_files += files;
        index_bytes += n_bytes;
        let _ = std::fs::remove_file(&p);
    }
    let kept = emitter.kept;
    let coverage: Option<[i64; 4]> = header.bbox_e7.map(|(w, s, e, n)| [w, s, e, n]).or_else(|| {
        let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
        for k in counts.keys() {
            let mut it = k.split('_').filter_map(|v| v.parse::<i64>().ok());
            if let (Some(ix), Some(iy)) = (it.next(), it.next()) {
                (x0, x1, y0, y1) = (x0.min(ix), x1.max(ix), y0.min(iy), y1.max(iy));
            }
        }
        (x0 <= x1).then_some([x0 * TILE_E7, y0 * TILE_E7, (x1 + 1) * TILE_E7, (y1 + 1) * TILE_E7])
    });
    let manifest = serde_json::json!({
        "version": INDEX_VERSION,
        "complete": true,
        "tile_e7": TILE_E7,
        "osm_timestamp": osm_timestamp,
        "source": {
            "file": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "bytes": meta.len(),
            "md5": md5,
            "writing_program": header.writing_program,
        },
        "attribution": format!("© OpenStreetMap contributors (ODbL 1.0). Extract: Geofabrik GmbH, {}", osm_timestamp.get(..10).unwrap_or("date unknown")),
        "stats": {
            "nodes_scanned": nodes_scanned, "nodes_resolved": nodes_written,
            "kept_nodes": kept[0], "kept_ways": kept[1], "kept_relations": kept[2],
        },
        "tile_files": tile_files,
        "coverage_e7": coverage,
        "tile_counts": counts,
    });
    let mut text = serde_json::to_string_pretty(&manifest).expect("a Value serialises");
    text.push('\n');
    index_bytes += text.len() as u64;
    let mp = out_dir.join("manifest.json");
    std::fs::write(&mp, text).map_err(|e| ioe("cannot write", &mp, &e))?;
    ev(rep, "done", 1, 1);
    Ok(IndexReport {
        osm_timestamp,
        pbf_bytes: meta.len(),
        pbf_md5: md5,
        index_dir: out_dir.to_path_buf(),
        tiles: counts.len() as u64,
        tile_files,
        index_bytes,
        nodes_scanned,
        nodes_kept: kept[0],
        ways_kept: kept[1],
        relations_kept,
        needed_nodes: nodes_written,
        spill_runs,
        seconds: 0.0,
    })
}

pub const TILE_MAGIC: &[u8; 4] = b"GAX1";

pub fn tile_path(dir: &Path, ix: i64, iy: i64, file: u8) -> PathBuf {
    dir.join("tiles").join(ix.to_string()).join(format!("{iy}{}.gax", FILE_LETTER[file as usize]))
}

/// Sort the records of one bucket and write one file per (tile, kind). Returns (files written, bytes).
fn write_bucket(bytes: &[u8], out_dir: &Path, counts: &mut BTreeMap<String, [u32; 4]>) -> std::io::Result<(u64, u64)> {
    struct Item {
        ix: i32,
        iy: i32,
        file: u8,
        kind: u8,
        id: i64,
        start: usize,
        end: usize,
    }
    let mut items: Vec<Item> = Vec::new();
    let mut p = 0usize;
    while p + 4 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[p..p + 4].try_into().expect("4")) as usize;
        let body = &bytes[p + 4..p + 4 + len];
        items.push(Item {
            ix: i32::from_le_bytes(body[0..4].try_into().expect("4")),
            iy: i32::from_le_bytes(body[4..8].try_into().expect("4")),
            file: body[8],
            kind: body[9],
            id: i64::from_le_bytes(body[10..18].try_into().expect("8")),
            start: p + 4 + 18,
            end: p + 4 + len,
        });
        p += 4 + len;
    }
    items.sort_by_key(|a| (a.ix, a.iy, a.file, a.kind, a.id));
    items.dedup_by(|b, a| (a.ix, a.iy, a.file, a.kind, a.id) == (b.ix, b.iy, b.file, b.kind, b.id));
    let (mut files, mut total) = (0u64, 0u64);
    let mut i = 0;
    while i < items.len() {
        let mut j = i;
        while j < items.len() && (items[j].ix, items[j].iy, items[j].file) == (items[i].ix, items[i].iy, items[i].file) {
            j += 1;
        }
        let mut payload = Vec::new();
        for it in &items[i..j] {
            put_varint(&mut payload, (it.end - it.start) as u64);
            payload.extend_from_slice(&bytes[it.start..it.end]);
        }
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        enc.write_all(&payload)?;
        let z = enc.finish()?;
        let mut out = Vec::with_capacity(z.len() + 12);
        out.extend_from_slice(TILE_MAGIC);
        out.push(items[i].file);
        out.extend_from_slice(&((j - i) as u32).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&z);
        let path = tile_path(out_dir, i64::from(items[i].ix), i64::from(items[i].iy), items[i].file);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, &out)?;
        files += 1;
        total += out.len() as u64;
        counts.entry(format!("{}_{}", items[i].ix, items[i].iy)).or_insert([0; 4])[items[i].file as usize] = (j - i) as u32;
        i = j;
    }
    Ok((files, total))
}

pub fn iso_from_epoch(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    format!("{}T{:02}:{:02}:{:02}Z", crate::error::civil_from_days(days), rem / 3600, rem % 3600 / 60, rem % 60)
}
