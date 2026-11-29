//! Network access: an injectable [`Fetcher`] (the real one is `ureq`), Overpass mirror rotation with
//! back-off and jitter, cache-first class fetching with bbox tiling, and the DEM tile download.
//!
//! Nothing here runs in the desktop app: `gor-area` is a separate executable.

use crate::error::{AreaError, Cancel, Clock, Reporter};
use crate::cache::{CacheManager, DEFAULT_CACHE_MAX_MB, Evicted};
use crate::extract::{ExtractIndex, ExtractMode};
use crate::osm::{self, ClassDef};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Overpass mirrors tried in rotation. The first three are the ones named by the owner and were
/// answering when this was written; see the README for the mirrors checked and rejected.
pub const DEFAULT_MIRRORS: [&str; 4] = [
    "https://overpass-api.de/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
    "https://z.overpass-api.de/api/interpreter",
];

/// The credential-free AWS Open Data bucket of Copernicus GLO-30.
pub const DEM_BASE_URL: &str = "https://copernicus-dem-30m.s3.amazonaws.com/";

/// Item search of the Element 84 Earth Search STAC API (Sentinel-2 L2A Cloud Optimized GeoTIFFs on AWS Open Data;
/// no credentials).
pub const STAC_SEARCH_URL: &str = "https://earth-search.aws.element84.com/v1/search";

/// The polite, anonymous user agent.
pub fn user_agent() -> String {
    format!("gor-area/{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetError {
    Timeout(String),
    Connect(String),
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Timeout(s) => write!(f, "timeout ({s})"),
            NetError::Connect(s) => write!(f, "connection failed ({s})"),
            NetError::Other(s) => write!(f, "{s}"),
        }
    }
}

/// HTTP access, injected so tests never touch the network.
pub trait Fetcher: Send + Sync {
    fn get(&self, url: &str, timeout: Duration) -> Result<HttpReply, NetError>;
    /// POST `application/x-www-form-urlencoded`.
    fn post_form(&self, url: &str, body: &str, timeout: Duration) -> Result<HttpReply, NetError>;
    /// POST `application/json` (the STAC item search).
    fn post_json(&self, url: &str, body: &str, timeout: Duration) -> Result<HttpReply, NetError>;
    /// GET bytes `start..start + len` of a file (`Range: bytes=start-end`). A server answers 206 with at most
    /// `len` bytes (fewer at the end of the file) or 416 when `start` is past the end.
    fn get_range(&self, url: &str, start: u64, len: u64, timeout: Duration) -> Result<HttpReply, NetError>;
}

/// The real HTTP client (rustls).
pub struct UreqFetcher {
    agent: ureq::Agent,
}

impl UreqFetcher {
    pub fn new() -> Self {
        let cfg = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(user_agent())
            .timeout_connect(Some(Duration::from_secs(20)))
            // Trust the operating system's certificate store (Windows: schannel roots), so a machine behind a
            // TLS-inspecting proxy or antivirus that the user already trusts works.
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build();
        UreqFetcher { agent: ureq::Agent::new_with_config(cfg) }
    }

    fn finish(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<HttpReply, NetError> {
        Self::finish_limited(resp, 512 * 1024 * 1024)
    }

    /// Read the reply body, at most `limit` bytes (more is an error, never a silent truncation).
    fn finish_limited(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>, limit: u64) -> Result<HttpReply, NetError> {
        match resp {
            Ok(mut r) => {
                let status = r.status().as_u16();
                let retry_after = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(Duration::from_secs);
                let body = r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| Self::map_err(&e))?;
                Ok(HttpReply { status, body, retry_after })
            }
            Err(e) => Err(Self::map_err(&e)),
        }
    }

    fn map_err(e: &ureq::Error) -> NetError {
        match e {
            ureq::Error::Timeout(t) => NetError::Timeout(t.to_string()),
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => NetError::Connect(e.to_string()),
            ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => NetError::Timeout(io.to_string()),
            other => NetError::Other(other.to_string()),
        }
    }
}

impl Default for UreqFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetcher for UreqFetcher {
    fn get(&self, url: &str, timeout: Duration) -> Result<HttpReply, NetError> {
        Self::finish(self.agent.get(url).config().timeout_global(Some(timeout)).build().call())
    }

    fn post_form(&self, url: &str, body: &str, timeout: Duration) -> Result<HttpReply, NetError> {
        Self::finish(
            self.agent
                .post(url)
                .config()
                .timeout_global(Some(timeout))
                .build()
                .header("Content-Type", "application/x-www-form-urlencoded")
                .send(body),
        )
    }

    fn post_json(&self, url: &str, body: &str, timeout: Duration) -> Result<HttpReply, NetError> {
        Self::finish(
            self.agent
                .post(url)
                .config()
                .timeout_global(Some(timeout))
                .build()
                .header("Content-Type", "application/json")
                .header("Accept", "application/geo+json, application/json")
                .send(body),
        )
    }

    fn get_range(&self, url: &str, start: u64, len: u64, timeout: Duration) -> Result<HttpReply, NetError> {
        let end = start + len.max(1) - 1;
        // A server that ignores the range would send the whole file: the limit stops that early.
        Self::finish_limited(
            self.agent
                .get(url)
                .config()
                .timeout_global(Some(timeout))
                .build()
                .header("Range", format!("bytes={start}-{end}"))
                .call(),
            len + 64 * 1024,
        )
    }
}

/// Percent-encode a form value.
pub fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Tunables of the network layer.
#[derive(Clone, Debug)]
pub struct NetConfig {
    pub mirrors: Vec<String>,
    pub dem_base_url: String,
    /// Total wall time for the whole run's network work.
    pub max_wall: Duration,
    /// Per Overpass request (the query itself has `[timeout:90]`).
    pub request_timeout: Duration,
    pub dem_timeout: Duration,
    /// Attempts per Overpass request before giving up (rotating over the mirrors).
    pub max_attempts: usize,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// Pause after a successful request, to stay polite.
    pub politeness: Duration,
    /// Cache size cap in MiB for dem + osm + viewport tiles (0 = unlimited); least recently used tiles go first.
    pub cache_max_mb: u64,
    /// STAC item search endpoint for the satellite imagery.
    pub stac_url: String,
    /// Per STAC search and per image range request.
    pub imagery_timeout: Duration,
}

impl Default for NetConfig {
    fn default() -> Self {
        NetConfig {
            mirrors: DEFAULT_MIRRORS.iter().map(|s| (*s).to_string()).collect(),
            dem_base_url: DEM_BASE_URL.to_string(),
            max_wall: Duration::from_secs(15 * 60),
            request_timeout: Duration::from_secs(120),
            dem_timeout: Duration::from_secs(600),
            max_attempts: 12,
            base_backoff: Duration::from_secs(4),
            max_backoff: Duration::from_secs(90),
            politeness: Duration::from_millis(1500),
            cache_max_mb: DEFAULT_CACHE_MAX_MB,
            stac_url: STAC_SEARCH_URL.to_string(),
            imagery_timeout: Duration::from_secs(120),
        }
    }
}

/// What the run downloaded and how hard it was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetStats {
    pub requests: u64,
    pub retries: u64,
    pub bytes_down: u64,
    pub dem_bytes: u64,
    pub osm_bytes: u64,
    /// STAC search answers and satellite-image byte ranges.
    pub imagery_bytes: u64,
    /// The mirror that answered each class (or each part of a tiled class, last one wins).
    pub mirror_by_class: BTreeMap<String, String>,
    /// One line per retry, for the report.
    pub retry_log: Vec<String>,
    /// Tiles / classes / DEM files served from the cache, and fetched from the network.
    pub cache_hits: u64,
    pub cache_downloads: u64,
    /// Served from the offline extract index.
    pub extract_served: u64,
    pub cache_evicted_files: u64,
    pub cache_evicted_bytes: u64,
}

/// The cache directory layout: `dem/<tile>.tif`, `osm/<class>.json`, `retrieved.json`, `cancel`.
#[derive(Clone, Debug)]
pub struct Cache {
    pub dir: PathBuf,
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Cache { dir: dir.into() }
    }
    pub fn dem_path(&self, tile: &str) -> PathBuf {
        self.dir.join("dem").join(format!("{tile}.tif"))
    }
    pub fn osm_path(&self, class: &str) -> PathBuf {
        self.dir.join("osm").join(format!("{class}.json"))
    }
    pub fn part_path(&self, class: &str, key: &str) -> PathBuf {
        self.dir.join("osm").join("parts").join(class).join(format!("{key}.json"))
    }
    /// One map-viewport tile: `viewport/t<ix>_<iy>.json`.
    pub fn viewport_path(&self, ix: i64, iy: i64) -> PathBuf {
        self.dir.join("viewport").join(format!("t{ix}_{iy}.json"))
    }
    /// One cached STAC search answer: `imagery/stac/<key>.json`.
    pub fn stac_path(&self, key: &str) -> PathBuf {
        self.dir.join("imagery").join("stac").join(format!("{key}.json"))
    }
    /// The cached byte ranges of one remote image file: `imagery/cog/<scene>/<asset>/`.
    pub fn cog_dir(&self, scene: &str, asset: &str) -> PathBuf {
        self.dir.join("imagery").join("cog").join(scene).join(asset)
    }
    pub fn cancel_path(&self) -> PathBuf {
        self.dir.join("cancel")
    }
    pub fn retrieved_path(&self) -> PathBuf {
        self.dir.join("retrieved.json")
    }
}

/// Network context of one run.
pub struct Net<'a> {
    pub fetcher: &'a dyn Fetcher,
    pub clock: &'a dyn Clock,
    pub cancel: &'a Cancel,
    pub reporter: &'a dyn Reporter,
    pub cfg: NetConfig,
    pub offline: bool,
    /// The offline OSM source (a Geofabrik extract index); when set, OSM classes never touch Overpass.
    pub extract: Option<&'a ExtractIndex>,
    pub extract_mode: ExtractMode,
    overpass_down: AtomicBool,
    pinned: Mutex<HashSet<PathBuf>>,
    stats: Mutex<NetStats>,
    rng: Mutex<u64>,
    sticky: AtomicUsize,
}

enum Outcome {
    Ok(Vec<u8>),
    Retry { why: String, wait: Option<Duration>, runtime: bool },
    Fatal(String),
}

/// Result of one Overpass request series.
pub enum Reply {
    Body(Vec<u8>),
    /// The server kept reporting `runtime error`/timeouts: ask for a smaller region.
    TooBig,
}

impl<'a> Net<'a> {
    pub fn new(
        fetcher: &'a dyn Fetcher,
        clock: &'a dyn Clock,
        cancel: &'a Cancel,
        reporter: &'a dyn Reporter,
        cfg: NetConfig,
        offline: bool,
    ) -> Self {
        Net {
            fetcher,
            clock,
            cancel,
            reporter,
            cfg,
            offline,
            extract: None,
            extract_mode: ExtractMode::Off,
            overpass_down: AtomicBool::new(false),
            pinned: Mutex::new(HashSet::new()),
            stats: Mutex::new(NetStats::default()),
            rng: Mutex::new(0x9E37_79B9_7F4A_7C15),
            sticky: AtomicUsize::new(0),
        }
    }

    /// Serve OSM data from a local extract index instead of Overpass.
    pub fn with_extract(mut self, extract: Option<&'a ExtractIndex>, mode: ExtractMode) -> Self {
        self.extract = extract;
        self.extract_mode = if extract.is_some() { mode } else { ExtractMode::Off };
        self
    }

    /// Mark a cache file as used now and keep it safe from eviction for the rest of this run.
    pub fn used(&self, cache: &Cache, path: &Path) {
        CacheManager::new(&cache.dir, self.cfg.cache_max_mb).touch(path);
        self.pinned.lock().unwrap().insert(path.to_path_buf());
    }

    fn hit(&self, cache: &Cache, path: &Path) {
        self.stats.lock().unwrap().cache_hits += 1;
        self.used(cache, path);
    }

    fn downloaded(&self, cache: &Cache, path: &Path) {
        self.stats.lock().unwrap().cache_downloads += 1;
        self.used(cache, path);
    }

    /// Evict least recently used tiles above the cap (never the ones this run used). Call once at the end of a run.
    pub fn finish_cache(&self, cache: &Cache) -> Evicted {
        let ev = CacheManager::new(&cache.dir, self.cfg.cache_max_mb).enforce(&self.pinned.lock().unwrap());
        let mut st = self.stats.lock().unwrap();
        st.cache_evicted_files += ev.files;
        st.cache_evicted_bytes += ev.bytes;
        ev
    }

    fn serve_extract(&self, class: &str, bbox: osm::BBox) -> Result<serde_json::Value, AreaError> {
        let ex = self.extract.expect("extract mode needs an index");
        let doc = ex.class_doc(class, bbox)?;
        let mut st = self.stats.lock().unwrap();
        st.extract_served += 1;
        st.mirror_by_class.insert(class.to_string(), "extract".to_string());
        Ok(doc)
    }

    /// May a failed Overpass request be answered from the extract instead?
    fn fall_back(&self, e: &AreaError, bbox: osm::BBox) -> bool {
        self.extract_mode == ExtractMode::Fallback
            && e.kind == crate::error::Kind::Failure
            && self.extract.is_some_and(|x| x.covers(&bbox))
    }

    pub fn stats(&self) -> NetStats {
        self.stats.lock().unwrap().clone()
    }

    /// Jitter factor in `[0, 1)` (xorshift; the sequence only affects waiting, never the data).
    fn jitter(&self) -> f64 {
        let mut s = self.rng.lock().unwrap();
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        (*s >> 11) as f64 / (1u64 << 53) as f64
    }

    fn wall_exceeded(&self) -> bool {
        self.clock.elapsed() > self.cfg.max_wall
    }

    fn wall_error(&self, step: &'static str, what: &str, last: &str) -> AreaError {
        AreaError::new(
            step,
            format!(
                "gave up on {what} after the {} minute network time limit; last problem: {last}",
                self.cfg.max_wall.as_secs() / 60
            ),
            "run the same command again (everything fetched so far is cached) or raise --max-wall-minutes",
        )
    }

    /// Wait before the next attempt. `round_done` is true when every mirror has been tried once
    /// since the last long wait.
    fn wait(&self, round: u32, round_done: bool, hint: Option<Duration>) -> bool {
        let mut d = if round_done {
            let exp = self.cfg.base_backoff.as_secs_f64() * 2f64.powi(round.min(10) as i32);
            Duration::from_secs_f64(exp.min(self.cfg.max_backoff.as_secs_f64()))
        } else {
            Duration::from_secs(1)
        };
        d = d.mul_f64(1.0 + 0.5 * self.jitter());
        if let Some(h) = hint {
            d = d.max(h.min(self.cfg.max_backoff * 2));
        }
        self.clock.sleep(d, self.cancel)
    }

    fn classify_overpass(&self, mirror: &str, r: Result<HttpReply, NetError>) -> Outcome {
        match r {
            Err(e) => Outcome::Retry { why: format!("{mirror}: {e}"), wait: None, runtime: matches!(e, NetError::Timeout(_)) },
            Ok(rep) => match rep.status {
                200 => {
                    let v: Result<serde_json::Value, _> = serde_json::from_slice(&rep.body);
                    match v {
                        Err(_) => {
                            let head = String::from_utf8_lossy(&rep.body[..rep.body.len().min(80)]).replace('\n', " ");
                            Outcome::Retry { why: format!("{mirror}: 200 but not JSON ({head})"), wait: None, runtime: false }
                        }
                        Ok(doc) => {
                            let remark = doc.get("remark").and_then(|r| r.as_str()).unwrap_or("");
                            if remark.contains("runtime error") || remark.contains("timed out") || remark.contains("out of memory") {
                                Outcome::Retry {
                                    why: format!("{mirror}: server remark: {remark}"),
                                    wait: None,
                                    runtime: true,
                                }
                            } else if doc.get("elements").is_none() {
                                Outcome::Retry { why: format!("{mirror}: reply has no elements"), wait: None, runtime: false }
                            } else {
                                Outcome::Ok(rep.body)
                            }
                        }
                    }
                }
                429 => Outcome::Retry {
                    why: format!("{mirror}: 429 too many requests"),
                    wait: Some(rep.retry_after.unwrap_or(Duration::from_secs(10))),
                    runtime: false,
                },
                504 => Outcome::Retry { why: format!("{mirror}: 504 gateway timeout"), wait: rep.retry_after, runtime: false },
                400 => Outcome::Fatal(format!(
                    "{mirror}: 400 bad request: {}",
                    String::from_utf8_lossy(&rep.body[..rep.body.len().min(200)]).replace('\n', " ")
                )),
                s => Outcome::Retry { why: format!("{mirror}: HTTP {s}"), wait: rep.retry_after, runtime: false },
            },
        }
    }

    /// POST one Overpass query, rotating mirrors with back-off. `allow_split` turns repeated
    /// `runtime error`/timeout answers into [`Reply::TooBig`] instead of an error.
    pub fn overpass_request(&self, class: &str, query: &str, allow_split: bool) -> Result<Reply, AreaError> {
        let step = osm::step_of(class);
        let n = self.cfg.mirrors.len().max(1);
        let form = format!("data={}", form_encode(query));
        let mut last = String::from("no attempt made");
        let mut runtime_errors = 0usize;
        for attempt in 0..self.cfg.max_attempts {
            self.cancel.check(step)?;
            if self.wall_exceeded() {
                return Err(self.wall_error(step, &format!("OSM class '{class}'"), &last));
            }
            let idx = (self.sticky.load(Ordering::Relaxed) + attempt) % n;
            let mirror = self.cfg.mirrors[idx].clone();
            self.stats.lock().unwrap().requests += 1;
            let reply = self.fetcher.post_form(&mirror, &form, self.cfg.request_timeout);
            if let Ok(r) = &reply {
                self.stats.lock().unwrap().bytes_down += r.body.len() as u64;
            }
            match self.classify_overpass(&mirror, reply) {
                Outcome::Ok(body) => {
                    self.sticky.store(idx, Ordering::Relaxed);
                    let mut st = self.stats.lock().unwrap();
                    st.osm_bytes += body.len() as u64;
                    st.mirror_by_class.insert(class.to_string(), mirror);
                    drop(st);
                    if !self.cfg.politeness.is_zero() {
                        self.clock.sleep(self.cfg.politeness, self.cancel);
                    }
                    return Ok(Reply::Body(body));
                }
                Outcome::Fatal(msg) => {
                    return Err(AreaError::new(
                        step,
                        format!("Overpass rejected the query for class '{class}': {msg}"),
                        "this is a bug in the query; report it with the message above",
                    ));
                }
                Outcome::Retry { why, wait, runtime } => {
                    last = why.clone();
                    if runtime {
                        runtime_errors += 1;
                    }
                    {
                        let mut st = self.stats.lock().unwrap();
                        st.retries += 1;
                        st.retry_log.push(format!("{class}: attempt {}: {why}", attempt + 1));
                    }
                    self.reporter.note(&format!("  {class}: attempt {} failed ({why}); trying the next mirror", attempt + 1));
                    if allow_split && runtime_errors >= n.min(3) {
                        return Ok(Reply::TooBig);
                    }
                    let round_done = (attempt + 1) % n == 0;
                    if !self.wait((attempt / n) as u32, round_done, wait) {
                        return Err(AreaError::cancelled(step));
                    }
                }
            }
        }
        Err(AreaError::new(
            step,
            format!(
                "all {} Overpass mirrors failed for OSM class '{class}' after {} attempts; last problem: {last}",
                n, self.cfg.max_attempts
            ),
            "check the internet connection and run the same command again later; classes already fetched are cached",
        ))
    }

    /// Fetch (or read from the cache) the merged OSM document of one class.
    ///
    /// `tile_m`: when `Some`, the bbox is split into tiles of about that size and the answers merged
    /// by OSM id. Each tile is cached on its own so an interrupted run resumes.
    pub fn osm_class(
        &self,
        cache: &Cache,
        class: &ClassDef,
        bbox: osm::BBox,
        tile_m: Option<f64>,
        counter: &mut dyn FnMut(&str),
    ) -> Result<serde_json::Value, AreaError> {
        if self.extract_mode == ExtractMode::Only {
            return self.serve_extract(class.name, bbox);
        }
        if self.overpass_down.load(Ordering::Relaxed) && self.extract.is_some_and(|x| x.covers(&bbox)) && self.extract_mode == ExtractMode::Fallback {
            return self.serve_extract(class.name, bbox);
        }
        match self.osm_class_live(cache, class, bbox, tile_m, counter) {
            Err(e) if self.fall_back(&e, bbox) => {
                self.reporter.note(&format!("  Overpass failed for '{}' ({}); using the registered extract", class.name, e.message));
                self.overpass_down.store(true, Ordering::Relaxed);
                self.serve_extract(class.name, bbox)
            }
            r => r,
        }
    }

    fn osm_class_live(
        &self,
        cache: &Cache,
        class: &ClassDef,
        bbox: osm::BBox,
        tile_m: Option<f64>,
        counter: &mut dyn FnMut(&str),
    ) -> Result<serde_json::Value, AreaError> {
        let step = osm::step_of(class.name);
        let final_path = cache.osm_path(class.name);
        if let Ok(bytes) = std::fs::read(&final_path)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
                && v.get("elements").is_some() {
                    self.hit(cache, &final_path);
                    return Ok(v);
                }
        if self.offline {
            return Err(AreaError::new(
                step,
                format!("--offline: OSM class '{}' is not in the cache ({})", class.name, final_path.display()),
                "run once without --offline, or point --cache-dir at a cache that has this class",
            ));
        }
        let regions = match tile_m {
            Some(m) => bbox.tiles(m),
            None => vec![bbox],
        };
        if regions.len() == 1 {
            let doc = self.region(cache, class, regions[0], 0, false, counter)?;
            write_bytes(step, &final_path, &doc.raw)?;
            self.downloaded(cache, &final_path);
            return Ok(doc.value);
        }
        let mut docs = Vec::new();
        let total = regions.len();
        for (k, r) in regions.iter().enumerate() {
            counter(&format!("{} part {}/{}", class.name, k + 1, total));
            docs.push(self.region(cache, class, *r, 0, true, counter)?.value);
        }
        let merged = osm::merge_docs(docs);
        let raw = serde_json::to_vec(&merged).map_err(|e| AreaError::new(step, e.to_string(), "report this bug"))?;
        write_bytes(step, &final_path, &raw)?;
        self.downloaded(cache, &final_path);
        Ok(merged)
    }

    /// Fetch (or read from `path`) one Overpass answer for `bbox`; returns the document and whether it was cached.
    pub fn osm_single(
        &self,
        cache: &Cache,
        path: &Path,
        class: &ClassDef,
        bbox: osm::BBox,
        counter: &mut dyn FnMut(&str),
    ) -> Result<(serde_json::Value, bool), AreaError> {
        if self.extract_mode == ExtractMode::Only {
            return Ok((self.serve_extract(class.name, bbox)?, true));
        }
        if self.overpass_down.load(Ordering::Relaxed) && self.extract_mode == ExtractMode::Fallback && self.extract.is_some_and(|x| x.covers(&bbox)) && !path.exists() {
            // A tile already cached stays preferred; otherwise do not wait for Overpass again.
            return Ok((self.serve_extract(class.name, bbox)?, true));
        }
        match self.osm_single_live(cache, path, class, bbox, counter) {
            Err(e) if self.fall_back(&e, bbox) => {
                self.reporter.note(&format!("  Overpass failed for map tile {} ({}); using the registered extract", bbox.key(), e.message));
                self.overpass_down.store(true, Ordering::Relaxed);
                Ok((self.serve_extract(class.name, bbox)?, true))
            }
            r => r,
        }
    }

    fn osm_single_live(
        &self,
        cache: &Cache,
        path: &Path,
        class: &ClassDef,
        bbox: osm::BBox,
        counter: &mut dyn FnMut(&str),
    ) -> Result<(serde_json::Value, bool), AreaError> {
        let step = osm::step_of(class.name);
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && v.get("elements").is_some()
        {
            self.hit(cache, path);
            return Ok((v, true));
        }
        if self.offline {
            return Err(AreaError::new(
                step,
                format!("--offline: map tile {} is not in the cache ({})", bbox.key(), path.display()),
                "pan online once to cache this tile, or point --cache-dir at a cache that has it",
            ));
        }
        let doc = self.region(cache, class, bbox, 0, false, counter)?;
        write_bytes(step, path, &doc.raw)?;
        self.downloaded(cache, path);
        Ok((doc.value, false))
    }

    fn region(
        &self,
        cache: &Cache,
        class: &ClassDef,
        bbox: osm::BBox,
        depth: u32,
        cache_part: bool,
        counter: &mut dyn FnMut(&str),
    ) -> Result<RawDoc, AreaError> {
        let step = osm::step_of(class.name);
        // A single un-tiled region is cached as the class file itself by the caller; parts are cached here.
        let key = bbox.key();
        let part = cache.part_path(class.name, &key);
        if cache_part
            && let Ok(bytes) = std::fs::read(&part)
                && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    self.used(cache, &part);
                    return Ok(RawDoc { raw: bytes, value });
                }
        let query = osm::query(class, &bbox);
        match self.overpass_request(class.name, &query, depth < 2)? {
            Reply::Body(raw) => {
                let value: serde_json::Value = serde_json::from_slice(&raw)
                    .map_err(|e| AreaError::new(step, format!("Overpass reply is not JSON: {e}"), "run again"))?;
                if cache_part {
                    write_bytes(step, &part, &raw)?;
                    self.used(cache, &part);
                }
                Ok(RawDoc { raw, value })
            }
            Reply::TooBig => {
                self.reporter.note(&format!("  {}: the server cannot answer this region in one query; splitting it", class.name));
                let mut docs = Vec::new();
                for (k, q) in bbox.quadrants().iter().enumerate() {
                    counter(&format!("{} split {}/4", class.name, k + 1));
                    docs.push(self.region(cache, class, *q, depth + 1, true, counter)?.value);
                }
                let merged = osm::merge_docs(docs);
                let raw = serde_json::to_vec(&merged).map_err(|e| AreaError::new(step, e.to_string(), "report this bug"))?;
                if cache_part {
                    write_bytes(step, &part, &raw)?;
                }
                Ok(RawDoc { raw, value: merged })
            }
        }
    }

    /// Fetch (or read from the cache) one DEM tile; returns the cache path.
    pub fn dem_tile(&self, cache: &Cache, name: &str) -> Result<PathBuf, AreaError> {
        let path = cache.dem_path(name);
        if path.exists() {
            self.hit(cache, &path);
            return Ok(path);
        }
        if self.offline {
            return Err(AreaError::new(
                "dem",
                format!("--offline: DEM tile '{name}' is not in the cache ({})", path.display()),
                "run once without --offline, or point --cache-dir at a cache that has this tile",
            ));
        }
        let url = format!("{}{name}/{name}.tif", self.cfg.dem_base_url);
        let mut last = String::from("no attempt made");
        for attempt in 0..6u32 {
            self.cancel.check("dem")?;
            if self.wall_exceeded() {
                return Err(self.wall_error("dem", &format!("DEM tile {name}"), &last));
            }
            self.stats.lock().unwrap().requests += 1;
            match self.fetcher.get(&url, self.cfg.dem_timeout) {
                Ok(rep) if rep.status == 200 => {
                    let mut st = self.stats.lock().unwrap();
                    st.bytes_down += rep.body.len() as u64;
                    st.dem_bytes += rep.body.len() as u64;
                    drop(st);
                    write_bytes("dem", &path, &rep.body)?;
                    self.downloaded(cache, &path);
                    return Ok(path);
                }
                Ok(rep) if rep.status == 404 || rep.status == 403 => {
                    return Err(AreaError::new(
                        "dem",
                        format!("DEM tile {name} does not exist in the bucket (HTTP {}); Copernicus omits tiles that are all sea", rep.status),
                        "choose an area on land",
                    ));
                }
                Ok(rep) => last = format!("HTTP {}", rep.status),
                Err(e) => last = e.to_string(),
            }
            {
                let mut st = self.stats.lock().unwrap();
                st.retries += 1;
                st.retry_log.push(format!("dem {name}: attempt {}: {last}", attempt + 1));
            }
            self.reporter.note(&format!("  DEM {name}: attempt {} failed ({last})", attempt + 1));
            if !self.wait(attempt, true, None) {
                return Err(AreaError::cancelled("dem"));
            }
        }
        Err(AreaError::new(
            "dem",
            format!("could not download DEM tile {name} from {url}; last problem: {last}"),
            "check the internet connection and run the same command again; nothing partial is kept",
        ))
    }

    fn note_retry(&self, what: &str, attempt: u32, last: &str) {
        {
            let mut st = self.stats.lock().unwrap();
            st.retries += 1;
            st.retry_log.push(format!("{what}: attempt {}: {last}", attempt + 1));
        }
        self.reporter.note(&format!("  {what}: attempt {} failed ({last})", attempt + 1));
    }

    fn count_imagery_bytes(&self, n: usize) {
        let mut st = self.stats.lock().unwrap();
        st.bytes_down += n as u64;
        st.imagery_bytes += n as u64;
    }

    /// One STAC item search (`POST` of `body` to [`NetConfig::stac_url`]), cache first: the answer is kept as
    /// `imagery/stac/<key>.json`, the key being a hash of the endpoint and the request, so the same request is
    /// answered from the cache (and `--offline` works). Timeouts, 429 and 5xx are retried with back-off; any other
    /// 4xx is a bug in the query. Returns the item collection and whether it came from the cache.
    pub fn stac_search(&self, cache: &Cache, body: &str) -> Result<(serde_json::Value, bool), AreaError> {
        const STEP: &str = "imagery-search";
        let url = self.cfg.stac_url.clone();
        let key: String = gor_core::canon::sha256_hex(format!("{url}\n{body}").as_bytes()).chars().take(20).collect();
        let path = cache.stac_path(&key);
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && v.get("features").is_some_and(serde_json::Value::is_array)
        {
            self.hit(cache, &path);
            return Ok((v, true));
        }
        if self.offline {
            return Err(AreaError::new(
                STEP,
                format!("--offline: this satellite scene search is not in the cache ({})", path.display()),
                "run once without --offline (with the same --date-range and --max-cloud), or point --cache-dir at a cache that has it",
            ));
        }
        let mut last = String::from("no attempt made");
        for attempt in 0..6u32 {
            self.cancel.check(STEP)?;
            if self.wall_exceeded() {
                return Err(self.wall_error(STEP, "the satellite scene search", &last));
            }
            self.stats.lock().unwrap().requests += 1;
            let mut hint = None;
            match self.fetcher.post_json(&url, body, self.cfg.imagery_timeout) {
                Ok(rep) if rep.status == 200 => {
                    self.count_imagery_bytes(rep.body.len());
                    match serde_json::from_slice::<serde_json::Value>(&rep.body) {
                        Ok(v) if v.get("features").is_some_and(serde_json::Value::is_array) => {
                            write_bytes(STEP, &path, &rep.body)?;
                            self.downloaded(cache, &path);
                            return Ok((v, false));
                        }
                        _ => last = format!("{url}: HTTP 200 but not a STAC item collection"),
                    }
                }
                Ok(rep) if (400..500).contains(&rep.status) && !matches!(rep.status, 408 | 429) => {
                    let head = String::from_utf8_lossy(&rep.body[..rep.body.len().min(300)]).replace('\n', " ");
                    return Err(AreaError::new(
                        STEP,
                        format!("the STAC search at {url} rejected the query (HTTP {}): {head}", rep.status),
                        "this is a bug in the query (or the service changed); report it with the message above",
                    ));
                }
                Ok(rep) => {
                    last = format!("{url}: HTTP {}", rep.status);
                    hint = rep.retry_after;
                }
                Err(e) => last = format!("{url}: {e}"),
            }
            self.note_retry("imagery search", attempt, &last);
            if !self.wait(attempt, true, hint) {
                return Err(AreaError::cancelled(STEP));
            }
        }
        Err(AreaError::new(
            STEP,
            format!("the satellite scene search failed after 6 attempts; last problem: {last}"),
            "check the internet connection and run the same command again later",
        ))
    }

    /// Bytes `start..start + len` of a remote file, with retries (timeouts, 429, 5xx). Fewer bytes come back at the
    /// end of the file and none past it. Never cached here: [`crate::imagery::RemoteFile`] keeps the ranges.
    pub fn range(&self, step: &'static str, url: &str, start: u64, len: u64) -> Result<Vec<u8>, AreaError> {
        if self.offline {
            return Err(AreaError::new(
                step,
                format!("--offline: bytes {start}..{} of {url} are not in the cache", start + len),
                "run once without --offline, or point --cache-dir at a cache that has this scene",
            ));
        }
        let mut last = String::from("no attempt made");
        for attempt in 0..6u32 {
            self.cancel.check(step)?;
            if self.wall_exceeded() {
                return Err(self.wall_error(step, &format!("the satellite image {url}"), &last));
            }
            self.stats.lock().unwrap().requests += 1;
            let mut hint = None;
            match self.fetcher.get_range(url, start, len, self.cfg.imagery_timeout) {
                Ok(rep) if rep.status == 206 && rep.body.len() as u64 <= len => {
                    self.count_imagery_bytes(rep.body.len());
                    return Ok(rep.body);
                }
                Ok(rep) if rep.status == 416 => return Ok(Vec::new()),
                // A small file sent whole is the same bytes.
                Ok(rep) if rep.status == 200 && start == 0 && rep.body.len() as u64 <= len => {
                    self.count_imagery_bytes(rep.body.len());
                    return Ok(rep.body);
                }
                Ok(rep) if matches!(rep.status, 200 | 206) => {
                    return Err(AreaError::new(
                        step,
                        format!("{url} did not honour the byte-range request (HTTP {}, {} bytes for {len} asked)", rep.status, rep.body.len()),
                        "the image server does not support range requests; report this with the message above",
                    ));
                }
                Ok(rep) if matches!(rep.status, 403 | 404 | 410) => {
                    return Err(AreaError::new(
                        step,
                        format!("the satellite image {url} is not available (HTTP {})", rep.status),
                        "run again later; if it persists, pick another scene with --date-range",
                    ));
                }
                Ok(rep) => {
                    last = format!("HTTP {}", rep.status);
                    hint = rep.retry_after;
                }
                Err(e) => last = e.to_string(),
            }
            self.note_retry("imagery range", attempt, &last);
            if !self.wait(attempt, true, hint) {
                return Err(AreaError::cancelled(step));
            }
        }
        Err(AreaError::new(
            step,
            format!("could not read bytes {start}..{} of {url}; last problem: {last}", start + len),
            "check the internet connection and run the same command again; ranges already read are cached",
        ))
    }

    /// Record a satellite-image range served from the cache (it stays safe from eviction for this run).
    pub fn imagery_cache_hit(&self, cache: &Cache, path: &Path) {
        self.hit(cache, path);
    }

    /// Record a satellite-image range just written to the cache.
    pub fn imagery_cache_write(&self, cache: &Cache, path: &Path) {
        self.downloaded(cache, path);
    }
}

struct RawDoc {
    raw: Vec<u8>,
    value: serde_json::Value,
}

/// Write a file through a `.part` sibling so a crash never leaves a truncated cache entry.
pub fn write_bytes(step: &'static str, path: &Path, bytes: &[u8]) -> Result<(), AreaError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| AreaError::io(step, "cannot create", parent, &e))?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::write(&part, bytes).map_err(|e| AreaError::io(step, "cannot write", &part, &e))?;
    std::fs::rename(&part, path).map_err(|e| AreaError::io(step, "cannot move into place", path, &e))?;
    Ok(())
}

/// A scripted [`Fetcher`] for tests: per-URL (and optionally per-request-body) queues of replies;
/// the last reply of a queue repeats.
pub mod testing {
    use super::*;

    type Script = Vec<(String, String, Vec<Result<HttpReply, NetError>>)>;

    #[derive(Default)]
    pub struct FakeFetcher {
        script: Mutex<Script>,
        /// Files served to range requests: `(url part, bytes)`.
        files: Mutex<Vec<(String, Vec<u8>)>>,
        pub log: Mutex<Vec<(String, String)>>,
    }

    impl FakeFetcher {
        /// Serve `bytes` to range requests for URLs containing `url_part` (206, or 416 past the end). A scripted
        /// reply for the same URL (see [`FakeFetcher::on`]) is used instead while its queue has more than one entry,
        /// so a test can make the first attempts fail.
        pub fn serve(&self, url_part: &str, bytes: Vec<u8>) {
            self.files.lock().unwrap().push((url_part.to_string(), bytes));
        }
        /// Range requests made so far (logged with a body `range <start>+<len>`).
        pub fn range_calls(&self) -> usize {
            self.log.lock().unwrap().iter().filter(|(_, b)| b.starts_with("range ")).count()
        }
        fn scripted_first(&self, url: &str) -> Option<Result<HttpReply, NetError>> {
            let mut s = self.script.lock().unwrap();
            for (part, _, q) in s.iter_mut() {
                if url.contains(part.as_str()) && q.len() > 1 {
                    return Some(q.remove(0));
                }
            }
            None
        }
        /// Replies for URLs containing `url_part`.
        pub fn on(&self, url_part: &str, replies: Vec<Result<HttpReply, NetError>>) {
            self.on_body(url_part, "", replies);
        }
        /// Replies for URLs containing `url_part` whose request body contains `body_part`.
        pub fn on_body(&self, url_part: &str, body_part: &str, replies: Vec<Result<HttpReply, NetError>>) {
            self.script.lock().unwrap().push((url_part.to_string(), body_part.to_string(), replies));
        }
        fn answer(&self, url: &str, body: &str) -> Result<HttpReply, NetError> {
            self.log.lock().unwrap().push((url.to_string(), body.to_string()));
            let mut s = self.script.lock().unwrap();
            for (part, bpart, q) in s.iter_mut() {
                if url.contains(part.as_str()) && body.contains(bpart.as_str()) {
                    return if q.len() > 1 { q.remove(0) } else { q[0].clone() };
                }
            }
            Err(NetError::Connect(format!("no scripted reply for {url}")))
        }
        pub fn calls_to(&self, url_part: &str) -> usize {
            self.log.lock().unwrap().iter().filter(|(u, _)| u.contains(url_part)).count()
        }
    }

    impl Fetcher for FakeFetcher {
        fn get(&self, url: &str, _: Duration) -> Result<HttpReply, NetError> {
            self.answer(url, "")
        }
        fn post_form(&self, url: &str, body: &str, _: Duration) -> Result<HttpReply, NetError> {
            self.answer(url, body)
        }
        fn post_json(&self, url: &str, body: &str, _: Duration) -> Result<HttpReply, NetError> {
            self.answer(url, body)
        }
        fn get_range(&self, url: &str, start: u64, len: u64, _: Duration) -> Result<HttpReply, NetError> {
            let tag = format!("range {start}+{len}");
            if let Some(r) = self.scripted_first(url) {
                self.log.lock().unwrap().push((url.to_string(), tag));
                return r;
            }
            let file = self.files.lock().unwrap().iter().find(|(p, _)| url.contains(p.as_str())).map(|(_, b)| b.clone());
            match file {
                Some(bytes) => {
                    self.log.lock().unwrap().push((url.to_string(), tag));
                    let n = bytes.len() as u64;
                    if start >= n {
                        return Ok(HttpReply { status: 416, body: Vec::new(), retry_after: None });
                    }
                    let end = (start + len).min(n);
                    Ok(HttpReply { status: 206, body: bytes[start as usize..end as usize].to_vec(), retry_after: None })
                }
                None => self.answer(url, &tag),
            }
        }
    }

    pub fn ok_bytes(body: Vec<u8>) -> Result<HttpReply, NetError> {
        Ok(HttpReply { status: 200, body, retry_after: None })
    }
    pub fn ok(body: &str) -> Result<HttpReply, NetError> {
        Ok(HttpReply { status: 200, body: body.as_bytes().to_vec(), retry_after: None })
    }
    pub fn status(code: u16) -> Result<HttpReply, NetError> {
        Ok(HttpReply { status: code, body: b"error".to_vec(), retry_after: None })
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::error::{FakeClock, NullReporter};

    const EMPTY_DOC: &str = r#"{"version":0.6,"osm3s":{"timestamp_osm_base":"2026-01-01T00:00:00Z"},"elements":[]}"#;

    fn net<'a>(f: &'a FakeFetcher, c: &'a FakeClock, cancel: &'a Cancel, offline: bool) -> Net<'a> {
        let cfg = NetConfig { politeness: Duration::ZERO, ..NetConfig::default() };
        Net::new(f, c, cancel, &NullReporter, cfg, offline)
    }

    fn tower_class() -> &'static ClassDef {
        osm::class("towers").unwrap()
    }

    fn bbox() -> osm::BBox {
        osm::BBox { south: 50.0, west: 30.0, north: 50.05, east: 30.05 }
    }

    #[test]
    fn rotates_mirrors_through_429_504_timeout_body_and_caches_on_success() {
        let f = FakeFetcher::default();
        f.on("//overpass-api.de", vec![status(429)]);
        f.on("kumi.systems", vec![status(504)]);
        f.on(
            "private.coffee",
            vec![ok(r#"{"remark":"runtime error: Query timed out in \"query\" at line 1 after 91 seconds.","elements":[]}"#)],
        );
        f.on("z.overpass-api.de", vec![ok(EMPTY_DOC)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let doc = n.osm_class(&cache, tower_class(), bbox(), None, &mut |_| {}).unwrap();
        assert!(doc["elements"].as_array().unwrap().is_empty());
        let st = n.stats();
        assert_eq!(st.requests, 4);
        assert_eq!(st.retries, 3);
        assert!(st.mirror_by_class["towers"].contains("z.overpass-api.de"));
        assert!(st.retry_log.iter().any(|l| l.contains("429")) && st.retry_log.iter().any(|l| l.contains("504")));
        assert!(st.retry_log.iter().any(|l| l.contains("runtime error")));
        // Second call is served from the cache: no new request.
        n.osm_class(&cache, tower_class(), bbox(), None, &mut |_| {}).unwrap();
        assert_eq!(n.stats().requests, 4);
        assert!(cache.osm_path("towers").exists());
        // The query carries the 90 s timeout and the bbox.
        let body = &f.log.lock().unwrap()[0].1;
        assert!(body.contains("%5Btimeout%3A90%5D"), "{body}");
    }

    #[test]
    fn backoff_grows_exponentially_after_a_full_round_and_429_honours_retry_after() {
        let f = FakeFetcher::default();
        f.on("interpreter", vec![Ok(HttpReply { status: 429, body: vec![], retry_after: Some(Duration::from_secs(30)) })]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let cfg = NetConfig { politeness: Duration::ZERO, max_attempts: 9, ..NetConfig::default() };
        let n = Net::new(&f, &clock, &cancel, &NullReporter, cfg, false);
        let dir = tempfile::tempdir().unwrap();
        let err = n.osm_class(&Cache::new(dir.path()), tower_class(), bbox(), None, &mut |_| {}).unwrap_err();
        assert!(err.message.contains("'towers'") && err.message.contains("all 4 Overpass mirrors failed"), "{err}");
        assert!(err.remedy.contains("again later"));
        let sleeps = clock.sleeps.lock().unwrap();
        assert_eq!(sleeps.len(), 9);
        // Every 429 waited at least the Retry-After of 30 s.
        assert!(sleeps.iter().all(|d| *d >= Duration::from_secs(30)), "{sleeps:?}");
    }

    #[test]
    fn short_waits_between_mirrors_long_waits_between_rounds() {
        let f = FakeFetcher::default();
        f.on("interpreter", vec![status(502)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let cfg = NetConfig { politeness: Duration::ZERO, max_attempts: 9, ..NetConfig::default() };
        let n = Net::new(&f, &clock, &cancel, &NullReporter, cfg, false);
        let dir = tempfile::tempdir().unwrap();
        n.osm_class(&Cache::new(dir.path()), tower_class(), bbox(), None, &mut |_| {}).unwrap_err();
        let s = clock.sleeps.lock().unwrap();
        let secs: Vec<f64> = s.iter().map(Duration::as_secs_f64).collect();
        // attempts 1-3 and 5-7 move to the next mirror quickly (1-1.5 s); 4 and 8 wait 4 s * 2^round (+ jitter).
        assert!(secs[0] < 1.6 && secs[1] < 1.6 && secs[2] < 1.6, "{secs:?}");
        assert!((4.0..=6.1).contains(&secs[3]), "{secs:?}");
        assert!((8.0..=12.1).contains(&secs[7]), "{secs:?}");
    }

    #[test]
    fn the_wall_time_limit_ends_the_run_with_a_clear_error() {
        let f = FakeFetcher::default();
        f.on("interpreter", vec![status(504)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let cfg = NetConfig {
            politeness: Duration::ZERO,
            max_wall: Duration::from_secs(60),
            max_attempts: 1000,
            ..NetConfig::default()
        };
        let n = Net::new(&f, &clock, &cancel, &NullReporter, cfg, false);
        let dir = tempfile::tempdir().unwrap();
        let err = n.osm_class(&Cache::new(dir.path()), tower_class(), bbox(), None, &mut |_| {}).unwrap_err();
        assert!(err.message.contains("network time limit") && err.message.contains("'towers'"), "{err}");
        assert!(err.remedy.contains("--max-wall-minutes"));
    }

    #[test]
    fn offline_names_the_missing_class_and_makes_no_request() {
        let f = FakeFetcher::default();
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, true);
        let dir = tempfile::tempdir().unwrap();
        let err = n.osm_class(&Cache::new(dir.path()), osm::class("roads").unwrap(), bbox(), None, &mut |_| {}).unwrap_err();
        assert!(err.message.contains("--offline") && err.message.contains("'roads'"), "{err}");
        assert_eq!(f.log.lock().unwrap().len(), 0);
        let err = n.dem_tile(&Cache::new(dir.path()), "Copernicus_DSM_COG_10_N50_00_E030_00_DEM").unwrap_err();
        assert!(err.message.contains("N50_00_E030"), "{err}");
    }

    #[test]
    fn a_syntax_error_is_not_retried() {
        let f = FakeFetcher::default();
        f.on("interpreter", vec![Ok(HttpReply { status: 400, body: b"parse error".to_vec(), retry_after: None })]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let err = n.osm_class(&Cache::new(dir.path()), tower_class(), bbox(), None, &mut |_| {}).unwrap_err();
        assert!(err.message.contains("rejected the query"));
        assert_eq!(f.log.lock().unwrap().len(), 1);
    }

    #[test]
    fn tiled_requests_are_cached_per_part_and_merged_by_id() {
        let f = FakeFetcher::default();
        let doc = |ids: &[u64]| {
            let els: Vec<String> =
                ids.iter().map(|i| format!(r#"{{"type":"node","id":{i},"lat":50.01,"lon":30.01,"tags":{{"power":"tower"}}}}"#)).collect();
            format!(r#"{{"osm3s":{{"timestamp_osm_base":"2026-01-01T00:00:0{}Z"}},"elements":[{}]}}"#, ids.len(), els.join(","))
        };
        f.on("interpreter", vec![ok(&doc(&[1, 2])), ok(&doc(&[2, 3]))]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let big = osm::BBox { south: 50.0, west: 30.0, north: 50.03, east: 30.09 }; // ~3.3 x 6.4 km
        let merged = n.osm_class(&cache, tower_class(), big, Some(4_000.0), &mut |_| {}).unwrap();
        let ids: Vec<u64> = merged["elements"].as_array().unwrap().iter().map(|e| e["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, vec![1, 2, 3]);
        assert_eq!(f.log.lock().unwrap().len(), 2);
        assert_eq!(merged["osm3s"]["timestamp_osm_base"], "2026-01-01T00:00:02Z");
        assert!(cache.osm_path("towers").exists());
    }

    #[test]
    fn repeated_server_timeouts_split_the_region_into_quadrants() {
        let f = FakeFetcher::default();
        let timeout = r#"{"remark":"runtime error: Query timed out","elements":[]}"#;
        // Whole-region requests fail; any later request (quadrants) succeeds.
        f.on("interpreter", vec![ok(timeout), ok(timeout), ok(timeout), ok(EMPTY_DOC)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let doc = n.osm_class(&Cache::new(dir.path()), osm::class("buildings").unwrap(), bbox(), None, &mut |_| {}).unwrap();
        assert!(doc["elements"].as_array().unwrap().is_empty());
        assert_eq!(f.log.lock().unwrap().len(), 3 + 4);
    }

    #[test]
    fn cancelling_stops_before_the_next_request() {
        let f = FakeFetcher::default();
        f.on("interpreter", vec![status(504)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        cancel.cancel();
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let err = n.osm_class(&Cache::new(dir.path()), tower_class(), bbox(), None, &mut |_| {}).unwrap_err();
        assert_eq!(err.kind, crate::error::Kind::Cancelled);
        assert_eq!(f.log.lock().unwrap().len(), 0);
    }

    #[test]
    fn dem_download_retries_then_caches_and_a_missing_tile_is_explained() {
        let f = FakeFetcher::default();
        f.on("N50_00_E030", vec![status(503), Ok(HttpReply { status: 200, body: b"II*\0data".to_vec(), retry_after: None })]);
        f.on("N44_00_E030", vec![status(404)]);
        let (clock, cancel) = (FakeClock::default(), Cancel::default());
        let n = net(&f, &clock, &cancel, false);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let p = n.dem_tile(&cache, "Copernicus_DSM_COG_10_N50_00_E030_00_DEM").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"II*\0data");
        assert_eq!(n.stats().dem_bytes, 8);
        assert_eq!(n.stats().retries, 1);
        let err = n.dem_tile(&cache, "Copernicus_DSM_COG_10_N44_00_E030_00_DEM").unwrap_err();
        assert!(err.message.contains("does not exist") && err.remedy.contains("land"), "{err}");
        // The URL is the bucket's layout.
        assert!(f.log.lock().unwrap()[0].0.ends_with("Copernicus_DSM_COG_10_N50_00_E030_00_DEM/Copernicus_DSM_COG_10_N50_00_E030_00_DEM.tif"));
    }

    #[test]
    fn user_agent_has_no_personal_data() {
        let ua = user_agent();
        assert!(ua.starts_with("gor-area/"));
        assert!(ua.chars().all(|c| c.is_ascii_alphanumeric() || "/.-".contains(c)), "{ua}");
    }
}
