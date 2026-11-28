//! Test support, public so the integration tests can use it: a small PBF *writer* for synthetic extracts and a
//! scripted range server. Nothing here touches the network.

use crate::extract::download::{Downloader, Head};
use crate::net::NetError;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Mutex;

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zz(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn field_bytes(out: &mut Vec<u8>, field: u32, b: &[u8]) {
    varint(out, u64::from(field << 3 | 2));
    varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

fn field_varint(out: &mut Vec<u8>, field: u32, v: u64) {
    varint(out, u64::from(field << 3));
    varint(out, v);
}

fn packed(vals: impl IntoIterator<Item = u64>) -> Vec<u8> {
    let mut o = Vec::new();
    for v in vals {
        varint(&mut o, v);
    }
    o
}

fn delta_zz(vals: &[i64]) -> Vec<u8> {
    let mut prev = 0i64;
    packed(vals.iter().map(|v| {
        let d = v - prev;
        prev = *v;
        zz(d)
    }))
}

type TagList = Vec<(String, String)>;

#[derive(Clone, Debug)]
pub struct TNode {
    pub id: i64,
    pub lat_e7: i64,
    pub lon_e7: i64,
    pub tags: TagList,
}

#[derive(Clone, Debug)]
pub struct TWay {
    pub id: i64,
    pub refs: Vec<i64>,
    pub tags: TagList,
}

#[derive(Clone, Debug)]
pub struct TRel {
    pub id: i64,
    /// (member type 0 node / 1 way / 2 relation, id, role)
    pub members: Vec<(u8, i64, String)>,
    pub tags: TagList,
}

/// Builds a valid, sorted PBF in memory.
#[derive(Clone, Debug)]
pub struct PbfBuilder {
    pub nodes: Vec<TNode>,
    pub ways: Vec<TWay>,
    pub rels: Vec<TRel>,
    /// `osmosis_replication_timestamp`.
    pub timestamp: Option<i64>,
    /// Entities per primitive block (small values give many blocks).
    pub per_block: usize,
    /// Declare `Sort.Type_then_ID` in the header.
    pub sorted_flag: bool,
    /// Store blobs uncompressed.
    pub raw: bool,
    /// Header bounding box (west, south, east, north) in degrees.
    pub bbox: Option<(f64, f64, f64, f64)>,
}

impl Default for PbfBuilder {
    fn default() -> Self {
        PbfBuilder { nodes: vec![], ways: vec![], rels: vec![], timestamp: Some(1_795_900_000), per_block: 8000, sorted_flag: true, raw: false, bbox: None }
    }
}

fn tl(tags: &[(&str, &str)]) -> TagList {
    tags.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
}

struct Strings {
    list: Vec<String>,
    map: HashMap<String, u64>,
}

impl Strings {
    fn new() -> Self {
        Strings { list: vec![String::new()], map: HashMap::new() }
    }
    fn id(&mut self, s: &str) -> u64 {
        if s.is_empty() {
            return 0;
        }
        if let Some(i) = self.map.get(s) {
            return *i;
        }
        self.list.push(s.to_string());
        let i = (self.list.len() - 1) as u64;
        self.map.insert(s.to_string(), i);
        i
    }
    fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        for s in &self.list {
            field_bytes(&mut o, 1, s.as_bytes());
        }
        o
    }
}

impl PbfBuilder {
    pub fn node(&mut self, id: i64, lat: f64, lon: f64, tags: &[(&str, &str)]) -> &mut Self {
        self.nodes.push(TNode { id, lat_e7: (lat * 1e7).round() as i64, lon_e7: (lon * 1e7).round() as i64, tags: tl(tags) });
        self
    }
    pub fn way(&mut self, id: i64, refs: &[i64], tags: &[(&str, &str)]) -> &mut Self {
        self.ways.push(TWay { id, refs: refs.to_vec(), tags: tl(tags) });
        self
    }
    pub fn relation(&mut self, id: i64, members: &[(u8, i64, &str)], tags: &[(&str, &str)]) -> &mut Self {
        self.rels.push(TRel { id, members: members.iter().map(|(k, i, r)| (*k, *i, (*r).to_string())).collect(), tags: tl(tags) });
        self
    }

    fn blob(&self, kind: &str, body: &[u8]) -> Vec<u8> {
        let mut blob = Vec::new();
        if self.raw {
            field_bytes(&mut blob, 1, body);
        } else {
            field_varint(&mut blob, 2, body.len() as u64);
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
            z.write_all(body).expect("memory write");
            field_bytes(&mut blob, 3, &z.finish().expect("memory write"));
        }
        let mut hdr = Vec::new();
        field_bytes(&mut hdr, 1, kind.as_bytes());
        field_varint(&mut hdr, 3, blob.len() as u64);
        let mut out = (hdr.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&blob);
        out
    }

    fn header(&self) -> Vec<u8> {
        let mut h = Vec::new();
        if let Some((w, s, e, n)) = self.bbox {
            let mut b = Vec::new();
            for (f, v) in [(1, w), (2, e), (3, n), (4, s)] {
                field_varint(&mut b, f, zz((v * 1e9).round() as i64));
            }
            field_bytes(&mut h, 1, &b);
        }
        field_bytes(&mut h, 4, b"OsmSchema-V0.6");
        field_bytes(&mut h, 4, b"DenseNodes");
        if self.sorted_flag {
            field_bytes(&mut h, 5, b"Sort.Type_then_ID");
        }
        field_bytes(&mut h, 16, b"gor-area-test");
        if let Some(t) = self.timestamp {
            field_varint(&mut h, 32, t as u64);
        }
        self.blob("OSMHeader", &h)
    }

    fn block(group: &[u8], st: &Strings) -> Vec<u8> {
        let mut b = Vec::new();
        field_bytes(&mut b, 1, &st.encode());
        field_bytes(&mut b, 2, group);
        b
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = self.header();
        let per = self.per_block.max(1);
        let mut nodes = self.nodes.clone();
        nodes.sort_by_key(|n| n.id);
        for chunk in nodes.chunks(per) {
            let mut st = Strings::new();
            let mut kv = Vec::new();
            for n in chunk {
                for (k, v) in &n.tags {
                    kv.push(st.id(k));
                    kv.push(st.id(v));
                }
                kv.push(0);
            }
            let mut d = Vec::new();
            field_bytes(&mut d, 1, &delta_zz(&chunk.iter().map(|n| n.id).collect::<Vec<_>>()));
            field_bytes(&mut d, 8, &delta_zz(&chunk.iter().map(|n| n.lat_e7).collect::<Vec<_>>()));
            field_bytes(&mut d, 9, &delta_zz(&chunk.iter().map(|n| n.lon_e7).collect::<Vec<_>>()));
            if chunk.iter().any(|n| !n.tags.is_empty()) {
                field_bytes(&mut d, 10, &packed(kv));
            }
            let mut g = Vec::new();
            field_bytes(&mut g, 2, &d);
            out.extend_from_slice(&self.blob("OSMData", &Self::block(&g, &st)));
        }
        let mut ways = self.ways.clone();
        ways.sort_by_key(|w| w.id);
        for chunk in ways.chunks(per) {
            let mut st = Strings::new();
            let mut g = Vec::new();
            for w in chunk {
                let keys: Vec<u64> = w.tags.iter().map(|(k, _)| st.id(k)).collect();
                let vals: Vec<u64> = w.tags.iter().map(|(_, v)| st.id(v)).collect();
                let mut m = Vec::new();
                field_varint(&mut m, 1, w.id as u64);
                field_bytes(&mut m, 2, &packed(keys));
                field_bytes(&mut m, 3, &packed(vals));
                field_bytes(&mut m, 8, &delta_zz(&w.refs));
                field_bytes(&mut g, 3, &m);
            }
            out.extend_from_slice(&self.blob("OSMData", &Self::block(&g, &st)));
        }
        let mut rels = self.rels.clone();
        rels.sort_by_key(|r| r.id);
        for chunk in rels.chunks(per) {
            let mut st = Strings::new();
            let mut g = Vec::new();
            for r in chunk {
                let keys: Vec<u64> = r.tags.iter().map(|(k, _)| st.id(k)).collect();
                let vals: Vec<u64> = r.tags.iter().map(|(_, v)| st.id(v)).collect();
                let roles: Vec<u64> = r.members.iter().map(|m| st.id(&m.2)).collect();
                let mut m = Vec::new();
                field_varint(&mut m, 1, r.id as u64);
                field_bytes(&mut m, 2, &packed(keys));
                field_bytes(&mut m, 3, &packed(vals));
                field_bytes(&mut m, 8, &packed(roles));
                field_bytes(&mut m, 9, &delta_zz(&r.members.iter().map(|x| x.1).collect::<Vec<_>>()));
                field_bytes(&mut m, 10, &packed(r.members.iter().map(|x| u64::from(x.0))));
                field_bytes(&mut g, 4, &m);
            }
            out.extend_from_slice(&self.blob("OSMData", &Self::block(&g, &st)));
        }
        out
    }
}

// ---- a scripted range server ---------------------------------------------------------------------------------------

/// Serves `data` with `Range` support. `drops` lists, per request in order, how many bytes to deliver before the
/// connection breaks (a request beyond the list is served fully).
pub struct FakeRangeServer {
    pub data: Vec<u8>,
    pub final_url: String,
    pub md5_text: Option<String>,
    pub accept_ranges: bool,
    pub drops: Mutex<Vec<usize>>,
    /// (start, end) of every ranged request.
    pub requests: Mutex<Vec<(u64, u64)>>,
}

impl FakeRangeServer {
    pub fn new(data: Vec<u8>, name: &str) -> Self {
        let md5 = crate::extract::md5::md5_hex(&data);
        FakeRangeServer {
            md5_text: Some(format!("{md5}  {name}\n")),
            final_url: format!("https://example.invalid/europe/{name}"),
            data,
            accept_ranges: true,
            drops: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
        }
    }
}

struct Breaking {
    inner: std::io::Cursor<Vec<u8>>,
    left: usize,
}

impl Read for Breaking {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Err(std::io::Error::other("connection reset by peer"));
        }
        let n = buf.len().min(self.left);
        let got = self.inner.read(&mut buf[..n])?;
        self.left -= got;
        Ok(got)
    }
}

impl Downloader for FakeRangeServer {
    fn head(&self, _url: &str) -> Result<Head, NetError> {
        Ok(Head { final_url: self.final_url.clone(), len: self.data.len() as u64, accept_ranges: self.accept_ranges, etag: "\"fake\"".into() })
    }
    fn get_range(&self, _url: &str, start: u64, end: u64) -> Result<(u16, Box<dyn Read + Send>), NetError> {
        self.requests.lock().expect("lock").push((start, end));
        let end = (end as usize).min(self.data.len() - 1);
        let body = self.data[start as usize..=end].to_vec();
        let drop_after = {
            let mut d = self.drops.lock().expect("lock");
            if d.is_empty() { None } else { Some(d.remove(0)) }
        };
        match drop_after {
            Some(n) => Ok((206, Box::new(Breaking { inner: std::io::Cursor::new(body), left: n }))),
            None => Ok((206, Box::new(std::io::Cursor::new(body)))),
        }
    }
    fn get_text(&self, url: &str) -> Result<(u16, String), NetError> {
        if url.ends_with(".md5") {
            return match &self.md5_text {
                Some(t) => Ok((200, t.clone())),
                None => Ok((404, String::new())),
            };
        }
        Ok((404, String::new()))
    }
}
