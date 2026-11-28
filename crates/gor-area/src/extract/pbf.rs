//! A small streaming reader for OpenStreetMap PBF files (the `fileformat.proto` / `osmformat.proto` wire format):
//! blob scanning without decompression, zlib blobs, header block, and a callback visitor over the nodes, dense
//! nodes, ways and relations of a primitive block. Pure Rust (`flate2` with the miniz_oxide backend).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MAX_HEADER_BYTES: u32 = 64 * 1024;
pub const MAX_BLOB_BYTES: u32 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PbfError {
    Io(String),
    Corrupt(String),
}

impl std::fmt::Display for PbfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PbfError::Io(s) => write!(f, "read error: {s}"),
            PbfError::Corrupt(s) => write!(f, "not a valid or complete PBF file: {s}"),
        }
    }
}

fn corrupt<T>(msg: impl Into<String>) -> Result<T, PbfError> {
    Err(PbfError::Corrupt(msg.into()))
}

fn io(e: &std::io::Error) -> PbfError {
    PbfError::Io(e.to_string())
}

// ---- protobuf wire ------------------------------------------------------------------------------

pub struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Rd { b, p: 0 }
    }
    pub fn done(&self) -> bool {
        self.p >= self.b.len()
    }
    pub fn varint(&mut self) -> Result<u64, PbfError> {
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let Some(&byte) = self.b.get(self.p) else { return corrupt("a varint runs past the end of its message") };
            self.p += 1;
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
            if shift > 63 {
                return corrupt("a varint is longer than 10 bytes");
            }
        }
    }
    /// Next field: `(number, wire type)`.
    pub fn field(&mut self) -> Result<Option<(u32, u8)>, PbfError> {
        if self.done() {
            return Ok(None);
        }
        let t = self.varint()?;
        Ok(Some(((t >> 3) as u32, (t & 7) as u8)))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8], PbfError> {
        let n = self.varint()? as usize;
        if n > self.b.len() - self.p {
            return corrupt("a length-delimited field runs past the end of its message");
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    pub fn skip(&mut self, wire: u8) -> Result<(), PbfError> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => self.p += 8,
            2 => {
                self.bytes()?;
            }
            5 => self.p += 4,
            w => return corrupt(format!("unsupported protobuf wire type {w}")),
        }
        if self.p > self.b.len() {
            return corrupt("a field runs past the end of its message");
        }
        Ok(())
    }
}

pub fn zigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn packed(b: &[u8], out: &mut Vec<u64>) -> Result<(), PbfError> {
    out.clear();
    let mut r = Rd::new(b);
    while !r.done() {
        out.push(r.varint()?);
    }
    Ok(())
}

fn packed_delta(b: &[u8], out: &mut Vec<i64>) -> Result<(), PbfError> {
    out.clear();
    let mut r = Rd::new(b);
    let mut acc = 0i64;
    while !r.done() {
        acc = acc.wrapping_add(zigzag(r.varint()?));
        out.push(acc);
    }
    Ok(())
}

// ---- blobs ----------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobKind {
    Header,
    Data,
    Other,
}

#[derive(Clone, Debug)]
pub struct BlobMeta {
    pub kind: BlobKind,
    /// Offset of the blob body (after the BlobHeader).
    pub data_offset: u64,
    pub data_size: u32,
}

/// Walk the BlobHeaders of a file, seeking over the bodies (no decompression).
pub fn scan_blobs(path: &Path) -> Result<Vec<BlobMeta>, PbfError> {
    let mut f = std::fs::File::open(path).map_err(|e| io(&e))?;
    let total = f.metadata().map_err(|e| io(&e))?.len();
    let mut pos = 0u64;
    let mut out = Vec::new();
    while pos < total {
        let mut len4 = [0u8; 4];
        if total - pos < 4 {
            return corrupt(format!("truncated: {} stray byte(s) at offset {pos}", total - pos));
        }
        f.read_exact(&mut len4).map_err(|e| io(&e))?;
        let hl = u32::from_be_bytes(len4);
        if hl == 0 || hl > MAX_HEADER_BYTES {
            return corrupt(format!("bad BlobHeader length {hl} at offset {pos}"));
        }
        if total - pos - 4 < u64::from(hl) {
            return corrupt(format!("truncated inside a BlobHeader at offset {pos}"));
        }
        let mut hb = vec![0u8; hl as usize];
        f.read_exact(&mut hb).map_err(|e| io(&e))?;
        let (mut kind, mut size) = (BlobKind::Other, None);
        let mut r = Rd::new(&hb);
        while let Some((n, w)) = r.field()? {
            match (n, w) {
                (1, 2) => {
                    kind = match r.bytes()? {
                        b"OSMHeader" => BlobKind::Header,
                        b"OSMData" => BlobKind::Data,
                        _ => BlobKind::Other,
                    }
                }
                (3, 0) => size = Some(r.varint()? as u32),
                (_, w) => r.skip(w)?,
            }
        }
        let Some(size) = size else { return corrupt(format!("a BlobHeader at offset {pos} has no datasize")) };
        if size > MAX_BLOB_BYTES {
            return corrupt(format!("blob of {size} bytes at offset {pos} exceeds the 32 MiB limit"));
        }
        let data_offset = pos + 4 + u64::from(hl);
        if data_offset + u64::from(size) > total {
            return corrupt(format!("truncated: the blob at offset {data_offset} needs {size} bytes but the file ends at {total}"));
        }
        out.push(BlobMeta { kind, data_offset, data_size: size });
        pos = data_offset + u64::from(size);
        f.seek(SeekFrom::Start(pos)).map_err(|e| io(&e))?;
    }
    if out.first().map(|m| m.kind) != Some(BlobKind::Header) {
        return corrupt("the first blob is not an OSMHeader");
    }
    Ok(out)
}

/// Read and decompress one blob body.
pub fn read_blob(f: &mut std::fs::File, m: &BlobMeta) -> Result<Vec<u8>, PbfError> {
    f.seek(SeekFrom::Start(m.data_offset)).map_err(|e| io(&e))?;
    let mut raw = vec![0u8; m.data_size as usize];
    f.read_exact(&mut raw).map_err(|e| io(&e))?;
    let mut r = Rd::new(&raw);
    let (mut plain, mut zlib, mut raw_size): (Option<&[u8]>, Option<&[u8]>, usize) = (None, None, 0);
    while let Some((n, w)) = r.field()? {
        match (n, w) {
            (1, 2) => plain = Some(r.bytes()?),
            (2, 0) => raw_size = r.varint()? as usize,
            (3, 2) => zlib = Some(r.bytes()?),
            (4..=7, _) => return corrupt("the blob uses an unsupported compression (only raw and zlib are read)"),
            (_, w) => r.skip(w)?,
        }
    }
    if let Some(p) = plain {
        return Ok(p.to_vec());
    }
    let Some(z) = zlib else { return corrupt("a blob has no data") };
    if raw_size > MAX_BLOB_BYTES as usize * 2 {
        return corrupt(format!("a blob claims {raw_size} uncompressed bytes"));
    }
    let mut out = Vec::with_capacity(raw_size);
    flate2::read::ZlibDecoder::new(z).read_to_end(&mut out).map_err(|e| PbfError::Corrupt(format!("zlib data is damaged ({e})")))?;
    if out.len() != raw_size {
        return corrupt(format!("a blob inflates to {} bytes but declares {raw_size}", out.len()));
    }
    Ok(out)
}

/// Read and decompress blobs on a helper thread, in the order of `metas`, with a small look-ahead.
/// Dropping the receiver stops the thread.
pub fn stream_blobs(path: &Path, metas: Vec<BlobMeta>) -> std::sync::mpsc::Receiver<Result<Vec<u8>, PbfError>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(3);
    let path: PathBuf = path.to_path_buf();
    std::thread::spawn(move || {
        let mut f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                let _ = tx.send(Err(io(&e)));
                return;
            }
        };
        for m in &metas {
            let r = read_blob(&mut f, m);
            let bad = r.is_err();
            if tx.send(r).is_err() || bad {
                return;
            }
        }
    });
    rx
}

// ---- header block ------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderInfo {
    pub required: Vec<String>,
    pub optional: Vec<String>,
    pub writing_program: String,
    /// `osmosis_replication_timestamp`: seconds since the epoch.
    pub replication_timestamp: Option<i64>,
    /// `HeaderBBox` (west, south, east, north) in 1e-7 degree.
    pub bbox_e7: Option<(i64, i64, i64, i64)>,
}

pub fn parse_header(b: &[u8]) -> Result<HeaderInfo, PbfError> {
    let mut h = HeaderInfo::default();
    let mut r = Rd::new(b);
    while let Some((n, w)) = r.field()? {
        match (n, w) {
            (1, 2) => {
                let mut b = Rd::new(r.bytes()?);
                let (mut l, mut rt, mut t, mut bt) = (0i64, 0i64, 0i64, 0i64);
                while let Some((n2, w2)) = b.field()? {
                    match (n2, w2) {
                        (1, 0) => l = zigzag(b.varint()?),
                        (2, 0) => rt = zigzag(b.varint()?),
                        (3, 0) => t = zigzag(b.varint()?),
                        (4, 0) => bt = zigzag(b.varint()?),
                        (_, w2) => b.skip(w2)?,
                    }
                }
                h.bbox_e7 = Some((l / 100, bt / 100, rt / 100, t / 100));
            }
            (4, 2) => h.required.push(String::from_utf8_lossy(r.bytes()?).into_owned()),
            (5, 2) => h.optional.push(String::from_utf8_lossy(r.bytes()?).into_owned()),
            (16, 2) => h.writing_program = String::from_utf8_lossy(r.bytes()?).into_owned(),
            (32, 0) => h.replication_timestamp = Some(r.varint()? as i64),
            (_, w) => r.skip(w)?,
        }
    }
    Ok(h)
}

/// The header block of a file.
pub fn read_header(path: &Path) -> Result<HeaderInfo, PbfError> {
    let blobs = scan_blobs(path)?;
    let mut f = std::fs::File::open(path).map_err(|e| io(&e))?;
    parse_header(&read_blob(&mut f, &blobs[0])?)
}

// ---- primitive blocks ----------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Want {
    pub nodes: bool,
    pub ways: bool,
    pub relations: bool,
}

/// Which entity types the block holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Present {
    pub nodes: bool,
    pub ways: bool,
    pub relations: bool,
}

pub struct RelMember<'a> {
    /// 0 node, 1 way, 2 relation.
    pub kind: u8,
    pub id: i64,
    pub role: &'a str,
}

pub trait Sink {
    /// Coordinates in 1e-7 degree.
    fn node(&mut self, id: i64, lat_e7: i64, lon_e7: i64, tags: &[(&str, &str)]) -> Result<(), PbfError>;
    fn way(&mut self, id: i64, refs: &[i64], tags: &[(&str, &str)]) -> Result<(), PbfError>;
    fn relation(&mut self, id: i64, members: &[RelMember], tags: &[(&str, &str)]) -> Result<(), PbfError>;
}

struct Strings<'a>(Vec<&'a str>);

impl<'a> Strings<'a> {
    fn get(&self, i: u64) -> Result<&'a str, PbfError> {
        match self.0.get(i as usize) {
            Some(s) => Ok(s),
            None => corrupt("a string table index is out of range"),
        }
    }
}

struct Ctx<'a> {
    st: Strings<'a>,
    gran: i64,
    lat_off: i64,
    lon_off: i64,
}

impl Ctx<'_> {
    fn e7(&self, off: i64, raw: i64) -> i64 {
        (off + self.gran * raw + 50).div_euclid(100)
    }
}

fn fill_tags<'a>(ctx: &Ctx<'a>, keys: &[u64], vals: &[u64], out: &mut Vec<(&'a str, &'a str)>) -> Result<(), PbfError> {
    out.clear();
    if keys.len() != vals.len() {
        return corrupt("an element has different numbers of tag keys and values");
    }
    for (k, v) in keys.iter().zip(vals) {
        out.push((ctx.st.get(*k)?, ctx.st.get(*v)?));
    }
    Ok(())
}

/// Decode one primitive block and call the sink for the wanted entity types.
pub fn visit_block(data: &[u8], want: Want, sink: &mut dyn Sink) -> Result<Present, PbfError> {
    let mut strings: Vec<&[u8]> = Vec::new();
    let mut groups: Vec<&[u8]> = Vec::new();
    let (mut gran, mut lat_off, mut lon_off) = (100i64, 0i64, 0i64);
    let mut r = Rd::new(data);
    while let Some((n, w)) = r.field()? {
        match (n, w) {
            (1, 2) => {
                let mut s = Rd::new(r.bytes()?);
                while let Some((n2, w2)) = s.field()? {
                    if (n2, w2) == (1, 2) {
                        strings.push(s.bytes()?);
                    } else {
                        s.skip(w2)?;
                    }
                }
            }
            (2, 2) => groups.push(r.bytes()?),
            (17, 0) => gran = r.varint()? as i64,
            (19, 0) => lat_off = r.varint()? as i64,
            (20, 0) => lon_off = r.varint()? as i64,
            (_, w) => r.skip(w)?,
        }
    }
    let ctx = Ctx { st: Strings(strings.iter().map(|s| std::str::from_utf8(s).unwrap_or("")).collect()), gran, lat_off, lon_off };
    let mut present = Present::default();
    let (mut keys, mut vals, mut tags): (Vec<u64>, Vec<u64>, Vec<(&str, &str)>) = (Vec::new(), Vec::new(), Vec::new());
    let (mut ids, mut lats, mut lons, mut refs): (Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut kv: Vec<u64> = Vec::new();
    let mut roles: Vec<u64> = Vec::new();
    let mut kinds: Vec<u64> = Vec::new();
    for g in groups {
        let mut gr = Rd::new(g);
        while let Some((n, w)) = gr.field()? {
            match (n, w) {
                (1, 2) => {
                    present.nodes = true;
                    let body = gr.bytes()?;
                    if !want.nodes {
                        continue;
                    }
                    let (mut id, mut lat, mut lon) = (0i64, 0i64, 0i64);
                    let mut nr = Rd::new(body);
                    keys.clear();
                    vals.clear();
                    while let Some((n2, w2)) = nr.field()? {
                        match (n2, w2) {
                            (1, 0) => id = zigzag(nr.varint()?),
                            (2, 2) => packed(nr.bytes()?, &mut keys)?,
                            (3, 2) => packed(nr.bytes()?, &mut vals)?,
                            (8, 0) => lat = zigzag(nr.varint()?),
                            (9, 0) => lon = zigzag(nr.varint()?),
                            (_, w2) => nr.skip(w2)?,
                        }
                    }
                    fill_tags(&ctx, &keys, &vals, &mut tags)?;
                    sink.node(id, ctx.e7(ctx.lat_off, lat), ctx.e7(ctx.lon_off, lon), &tags)?;
                }
                (2, 2) => {
                    present.nodes = true;
                    let body = gr.bytes()?;
                    if !want.nodes {
                        continue;
                    }
                    ids.clear();
                    lats.clear();
                    lons.clear();
                    kv.clear();
                    let mut dr = Rd::new(body);
                    while let Some((n2, w2)) = dr.field()? {
                        match (n2, w2) {
                            (1, 2) => packed_delta(dr.bytes()?, &mut ids)?,
                            (8, 2) => packed_delta(dr.bytes()?, &mut lats)?,
                            (9, 2) => packed_delta(dr.bytes()?, &mut lons)?,
                            (10, 2) => packed(dr.bytes()?, &mut kv)?,
                            (_, w2) => dr.skip(w2)?,
                        }
                    }
                    if ids.len() != lats.len() || ids.len() != lons.len() {
                        return corrupt("dense nodes have different numbers of ids and coordinates");
                    }
                    let mut at = 0usize;
                    for i in 0..ids.len() {
                        tags.clear();
                        while at < kv.len() && kv[at] != 0 {
                            if at + 1 >= kv.len() {
                                return corrupt("dense node tags end in the middle of a pair");
                            }
                            tags.push((ctx.st.get(kv[at])?, ctx.st.get(kv[at + 1])?));
                            at += 2;
                        }
                        if at < kv.len() {
                            at += 1; // the 0 terminator
                        }
                        sink.node(ids[i], ctx.e7(ctx.lat_off, lats[i]), ctx.e7(ctx.lon_off, lons[i]), &tags)?;
                    }
                }
                (3, 2) => {
                    present.ways = true;
                    let body = gr.bytes()?;
                    if !want.ways {
                        continue;
                    }
                    let mut id = 0i64;
                    keys.clear();
                    vals.clear();
                    refs.clear();
                    let mut wr = Rd::new(body);
                    while let Some((n2, w2)) = wr.field()? {
                        match (n2, w2) {
                            (1, 0) => id = wr.varint()? as i64,
                            (2, 2) => packed(wr.bytes()?, &mut keys)?,
                            (3, 2) => packed(wr.bytes()?, &mut vals)?,
                            (8, 2) => packed_delta(wr.bytes()?, &mut refs)?,
                            (_, w2) => wr.skip(w2)?,
                        }
                    }
                    fill_tags(&ctx, &keys, &vals, &mut tags)?;
                    sink.way(id, &refs, &tags)?;
                }
                (4, 2) => {
                    present.relations = true;
                    let body = gr.bytes()?;
                    if !want.relations {
                        continue;
                    }
                    let mut id = 0i64;
                    keys.clear();
                    vals.clear();
                    roles.clear();
                    kinds.clear();
                    ids.clear();
                    let mut rr = Rd::new(body);
                    while let Some((n2, w2)) = rr.field()? {
                        match (n2, w2) {
                            (1, 0) => id = rr.varint()? as i64,
                            (2, 2) => packed(rr.bytes()?, &mut keys)?,
                            (3, 2) => packed(rr.bytes()?, &mut vals)?,
                            (8, 2) => packed(rr.bytes()?, &mut roles)?,
                            (9, 2) => packed_delta(rr.bytes()?, &mut ids)?,
                            (10, 2) => packed(rr.bytes()?, &mut kinds)?,
                            (_, w2) => rr.skip(w2)?,
                        }
                    }
                    if roles.len() != ids.len() || kinds.len() != ids.len() {
                        return corrupt("a relation has different numbers of member ids, roles and types");
                    }
                    fill_tags(&ctx, &keys, &vals, &mut tags)?;
                    let mut members = Vec::with_capacity(ids.len());
                    for i in 0..ids.len() {
                        members.push(RelMember { kind: kinds[i] as u8, id: ids[i], role: ctx.st.get(roles[i])? });
                    }
                    sink.relation(id, &members, &tags)?;
                }
                (_, w) => gr.skip(w)?,
            }
        }
    }
    Ok(present)
}
