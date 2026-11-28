//! Resumable download of the Geofabrik extract: HEAD for the size, a `.md5` file for the checksum, range requests
//! of 64 MiB appended to a `.part` file (so an interrupted run continues), size and MD5 verified, atomic rename.

use crate::error::{AreaError, Cancel, Clock, Event, Reporter};
use crate::extract::md5;
use crate::extract::pbf;
use crate::net::{NetError, user_agent};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const STEP: &str = "extract-download";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub final_url: String,
    pub len: u64,
    pub accept_ranges: bool,
    pub etag: String,
}

/// HTTP for the download, injected so tests never touch the network.
pub trait Downloader: Send + Sync {
    /// HEAD, following redirects; the answer names the final URL.
    fn head(&self, url: &str) -> Result<Head, NetError>;
    /// `Range: bytes=start-end` of `url` (no redirects). Returns the status (206 or 200) and the body.
    fn get_range(&self, url: &str, start: u64, end: u64) -> Result<(u16, Box<dyn Read + Send>), NetError>;
    fn get_text(&self, url: &str) -> Result<(u16, String), NetError>;
}

/// The real client (rustls, the operating system's certificate store), redirects handled here.
pub struct UreqDownloader {
    agent: ureq::Agent,
}

impl UreqDownloader {
    pub fn new() -> Self {
        let cfg = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(user_agent())
            .timeout_connect(Some(Duration::from_secs(30)))
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build();
        UreqDownloader { agent: ureq::Agent::new_with_config(cfg) }
    }

    fn map(e: &ureq::Error) -> NetError {
        match e {
            ureq::Error::Timeout(t) => NetError::Timeout(t.to_string()),
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => NetError::Connect(e.to_string()),
            other => NetError::Other(other.to_string()),
        }
    }
}

impl Default for UreqDownloader {
    fn default() -> Self {
        Self::new()
    }
}

fn join_location(base: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme_end = base.find("://").map_or(0, |i| i + 3);
    let host_end = base[scheme_end..].find('/').map_or(base.len(), |i| i + scheme_end);
    if loc.starts_with('/') {
        format!("{}{loc}", &base[..host_end])
    } else {
        let dir_end = base.rfind('/').map_or(base.len(), |i| i + 1);
        format!("{}{loc}", &base[..dir_end])
    }
}

impl Downloader for UreqDownloader {
    fn head(&self, url: &str) -> Result<Head, NetError> {
        let mut cur = url.to_string();
        for _ in 0..6 {
            let r = self.agent.head(&cur).config().timeout_global(Some(Duration::from_secs(60))).build().call().map_err(|e| Self::map(&e))?;
            let status = r.status().as_u16();
            let h = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
            if (301..=308).contains(&status) {
                let Some(loc) = h("location") else { return Err(NetError::Other(format!("HTTP {status} without a Location"))) };
                cur = join_location(&cur, &loc);
                continue;
            }
            if status != 200 {
                return Err(NetError::Other(format!("HTTP {status} for {cur}")));
            }
            let len = h("content-length").and_then(|v| v.trim().parse::<u64>().ok()).ok_or_else(|| NetError::Other("the server did not say how big the file is".into()))?;
            return Ok(Head {
                final_url: cur,
                len,
                accept_ranges: h("accept-ranges").is_some_and(|v| v.eq_ignore_ascii_case("bytes")),
                etag: h("etag").unwrap_or_default(),
            });
        }
        Err(NetError::Other("too many redirects".into()))
    }

    fn get_range(&self, url: &str, start: u64, end: u64) -> Result<(u16, Box<dyn Read + Send>), NetError> {
        let r = self
            .agent
            .get(url)
            .header("Range", format!("bytes={start}-{end}"))
            .header("Accept-Encoding", "identity")
            .config()
            .timeout_global(Some(Duration::from_secs(20 * 60)))
            .build()
            .call()
            .map_err(|e| Self::map(&e))?;
        let status = r.status().as_u16();
        if !matches!(status, 200 | 206) {
            return Err(NetError::Other(format!("HTTP {status}")));
        }
        Ok((status, Box::new(r.into_body().into_reader())))
    }

    fn get_text(&self, url: &str) -> Result<(u16, String), NetError> {
        let mut cur = url.to_string();
        for _ in 0..6 {
            let mut r = self.agent.get(&cur).config().timeout_global(Some(Duration::from_secs(60))).build().call().map_err(|e| Self::map(&e))?;
            let status = r.status().as_u16();
            if (301..=308).contains(&status) {
                let loc = r.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string).unwrap_or_default();
                cur = join_location(&cur, &loc);
                continue;
            }
            let text = r.body_mut().with_config().limit(1 << 20).read_to_string().map_err(|e| Self::map(&e))?;
            return Ok((status, text));
        }
        Err(NetError::Other("too many redirects".into()))
    }
}

// ---- free disk space ----------------------------------------------------------------------------------------------

/// Free bytes on the drive that holds `dir` (asks the operating system's own tools; no unsafe code).
pub fn system_free_bytes(dir: &Path) -> Result<u64, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let out = if cfg!(windows) {
        // `dir /-c` ends with "<n> Dir(s) <bytes> bytes free" (words vary with the language, the numbers do not).
        std::process::Command::new("cmd").args(["/C", "dir", "/-c"]).current_dir(dir).output()
    } else {
        std::process::Command::new("df").args(["-Pk", "."]).current_dir(dir).output()
    }
    .map_err(|e| format!("cannot ask the system for free disk space: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if cfg!(windows) {
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        let nums: Vec<u64> = last.split_whitespace().filter(|t| t.bytes().all(|b| b.is_ascii_digit())).filter_map(|t| t.parse().ok()).collect();
        nums.last().copied().ok_or_else(|| format!("cannot read the free space from '{}'", last.trim()))
    } else {
        let line = text.lines().nth(1).unwrap_or("");
        line.split_whitespace().nth(3).and_then(|v| v.parse::<u64>().ok()).map(|k| k * 1024).ok_or_else(|| format!("cannot read the free space from '{}'", line.trim()))
    }
}

// ---- the download -------------------------------------------------------------------------------------------------------

pub struct DownloadOptions {
    pub url: String,
    pub dest: PathBuf,
    /// Bytes per range request.
    pub chunk: u64,
    /// Attempts per range request before giving up (the part file is kept; run again to resume).
    pub max_attempts: u32,
    /// The caller has seen the size and agreed; without it the size is reported and nothing is downloaded.
    pub confirmed: bool,
}

impl DownloadOptions {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        DownloadOptions { url: url.into(), dest: dest.into(), chunk: 64 << 20, max_attempts: 8, confirmed: true }
    }
}

#[derive(Clone, Debug)]
pub struct SourceRecord {
    pub pbf: PathBuf,
    pub bytes: u64,
    pub md5: String,
    pub osm_timestamp: String,
    pub url: String,
    /// Bytes fetched by this run (0 when the file was already there).
    pub downloaded: u64,
    pub resumed_from: u64,
}

impl SourceRecord {
    pub fn to_json(&self) -> Value {
        json!({"pbf": self.pbf.display().to_string(), "bytes": self.bytes, "md5": self.md5, "osm_timestamp": self.osm_timestamp, "url": self.url})
    }
}

fn fail(msg: impl Into<String>, remedy: impl Into<String>) -> AreaError {
    AreaError::new(STEP, msg, remedy)
}

fn ev(rep: &dyn Reporter, detail: impl Into<String>, done: u64, total: u64) {
    rep.event(&Event { step: STEP, detail: detail.into(), done, total });
}

fn parse_md5(text: &str) -> Option<String> {
    let t = text.split_whitespace().next()?.to_ascii_lowercase();
    (t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

/// The replication timestamp of a PBF as ISO text (empty when absent).
pub fn pbf_timestamp(path: &Path) -> Result<String, AreaError> {
    let h = pbf::read_header(path).map_err(|e| fail(format!("{}: {e}", path.display()), "download the file again"))?;
    Ok(h.replication_timestamp.map(crate::extract::index::iso_from_epoch).unwrap_or_default())
}

fn write_source(dest: &Path, rec: &SourceRecord) -> Result<(), AreaError> {
    let p = dest.join("extract-source.json");
    let mut text = serde_json::to_string_pretty(&rec.to_json()).expect("a Value serialises");
    text.push('\n');
    std::fs::write(&p, text).map_err(|e| AreaError::io(STEP, "cannot write", &p, &e))
}

/// Register an already downloaded PBF (no network): size, MD5 (checked against an adjacent `.md5` file when
/// there is one) and the replication timestamp from the header.
pub fn register(file: &Path, dest: &Path, rep: &dyn Reporter) -> Result<SourceRecord, AreaError> {
    let meta = std::fs::metadata(file).map_err(|e| AreaError::io(STEP, "cannot open", file, &e))?;
    ev(rep, "checksum", 0, meta.len());
    let sum = md5::md5_file(file, |d| {
        if d % (64 << 20) < (1 << 20) {
            ev(rep, "checksum", d, meta.len());
        }
    })
    .map_err(|e| AreaError::io(STEP, "cannot read", file, &e))?;
    let mut sidecar = file.as_os_str().to_owned();
    sidecar.push(".md5");
    if let Ok(t) = std::fs::read_to_string(&sidecar)
        && let Some(expected) = parse_md5(&t)
        && expected != sum
    {
        return Err(fail(
            format!("{} has MD5 {sum} but its .md5 file says {expected}", file.display()),
            "download the file again; it is damaged or incomplete",
        ));
    }
    let ts = pbf_timestamp(file)?;
    std::fs::create_dir_all(dest).map_err(|e| AreaError::io(STEP, "cannot create", dest, &e))?;
    let rec = SourceRecord { pbf: file.to_path_buf(), bytes: meta.len(), md5: sum, osm_timestamp: ts, url: String::new(), downloaded: 0, resumed_from: 0 };
    write_source(dest, &rec)?;
    Ok(rec)
}

pub fn download(
    opts: &DownloadOptions,
    dl: &dyn Downloader,
    free: &dyn Fn(&Path) -> Result<u64, String>,
    clock: &dyn Clock,
    cancel: &Cancel,
    rep: &dyn Reporter,
) -> Result<SourceRecord, AreaError> {
    ev(rep, "asking the server for the file size", 0, 1);
    let head = dl
        .head(&opts.url)
        .map_err(|e| fail(format!("cannot reach {}: {e}", opts.url), "check the internet connection and run the same command again"))?;
    let name = head.final_url.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("extract.osm.pbf").to_string();
    let (final_path, part, part_meta) = (opts.dest.join(&name), opts.dest.join(format!("{name}.part")), opts.dest.join(format!("{name}.part.json")));
    std::fs::create_dir_all(&opts.dest).map_err(|e| AreaError::io(STEP, "cannot create", &opts.dest, &e))?;

    // The published checksum first: no checksum, no download.
    let md5_url = format!("{}.md5", head.final_url);
    let expected = match dl.get_text(&md5_url) {
        Ok((200, t)) => parse_md5(&t).ok_or_else(|| fail(format!("{md5_url} does not contain an MD5 sum"), "try again later"))?,
        Ok((s, _)) => return Err(fail(format!("{md5_url} answered HTTP {s}; the download cannot be verified"), "try again later or use another --url")),
        Err(e) => return Err(fail(format!("cannot fetch {md5_url}: {e}"), "check the internet connection and run the same command again")),
    };

    // Already here and correct?
    if final_path.exists() && std::fs::metadata(&final_path).map(|m| m.len()).ok() == Some(head.len) {
        ev(rep, "checking the file that is already there", 0, head.len);
        if md5::md5_file(&final_path, |_| {}).ok().as_deref() == Some(expected.as_str()) {
            let rec = SourceRecord { pbf: final_path.clone(), bytes: head.len, md5: expected, osm_timestamp: pbf_timestamp(&final_path)?, url: head.final_url.clone(), downloaded: 0, resumed_from: head.len };
            write_source(&opts.dest, &rec)?;
            ev(rep, "already downloaded and verified", head.len, head.len);
            return Ok(rec);
        }
    }

    if !opts.confirmed {
        rep.note(&format!("  {name}: {:.0} MB ({}), needs about {:.0} MB of free disk while indexing", head.len as f64 / 1e6, head.final_url, head.len as f64 * 3.0 / 1e6));
        return Err(AreaError::usage(
            format!("{name} is {:.0} MB; nothing was downloaded", head.len as f64 / 1e6),
            "pass --yes to download it (the offline extract is optional; live Overpass needs no download)",
        ));
    }

    // Resume or restart.
    let want_meta = json!({"url": head.final_url, "len": head.len, "etag": head.etag});
    let part_len = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let same = std::fs::read_to_string(&part_meta).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) == Some(want_meta.clone());
    let mut pos = if same && part_len <= head.len && head.accept_ranges { part_len } else { 0 };
    if pos == 0 {
        let _ = std::fs::remove_file(&part);
    }
    let needed = head.len.saturating_mul(3).saturating_sub(pos);
    match free(&opts.dest) {
        Ok(f) if f >= needed => {}
        Ok(f) => {
            return Err(fail(
                format!(
                    "{} is {:.0} MB and needs 3x that free on the drive of {} ({:.0} MB), but only {:.0} MB is free",
                    name,
                    head.len as f64 / 1e6,
                    opts.dest.display(),
                    needed as f64 / 1e6,
                    f as f64 / 1e6
                ),
                "free some disk space or choose another --dest",
            ));
        }
        Err(e) => return Err(fail(format!("cannot check the free disk space: {e}"), "free some disk space, or choose another --dest")),
    }
    std::fs::write(&part_meta, serde_json::to_string(&want_meta).expect("json")).map_err(|e| AreaError::io(STEP, "cannot write", &part_meta, &e))?;
    let resumed_from = pos;
    let mut downloaded = 0u64;
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| AreaError::io(STEP, "cannot open", &part, &e))?;
    ev(rep, if pos > 0 { format!("resuming at {} MB", pos / 1_000_000) } else { "downloading".to_string() }, pos, head.len);
    let mut attempt = 0u32;
    let mut last_report = pos;
    while pos < head.len {
        cancel.check(STEP)?;
        let end = (pos + opts.chunk).min(head.len) - 1;
        let step_result: Result<(), String> = (|| {
            let (status, mut body) = dl.get_range(&head.final_url, pos, end).map_err(|e| e.to_string())?;
            if status == 200 && pos > 0 {
                return Err("the server ignored the Range header".to_string());
            }
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                if cancel.is_cancelled() {
                    return Err("cancelled".into());
                }
                let n = body.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                let n = n.min((head.len - pos) as usize);
                out.write_all(&buf[..n]).map_err(|e| format!("cannot write {}: {e}", part.display()))?;
                pos += n as u64;
                downloaded += n as u64;
                if pos - last_report >= (4 << 20) || pos == head.len {
                    last_report = pos;
                    ev(rep, "downloading", pos, head.len);
                }
                if pos > end && status == 206 {
                    break;
                }
                if pos == head.len {
                    break;
                }
            }
            if pos <= end && pos < head.len {
                return Err(format!("the connection closed after {pos} of {} bytes", head.len));
            }
            Ok(())
        })();
        match step_result {
            Ok(()) => attempt = 0,
            Err(m) if m == "cancelled" => {
                let _ = out.flush();
                return Err(AreaError::cancelled(STEP));
            }
            Err(m) => {
                let _ = out.flush();
                attempt += 1;
                if attempt >= opts.max_attempts || m.starts_with("cannot write") || m.contains("ignored the Range") {
                    return Err(fail(
                        format!("the download stopped at {pos} of {} bytes: {m}", head.len),
                        "run the same command again; it resumes where it stopped",
                    ));
                }
                rep.note(&format!("  download interrupted at {pos} bytes ({m}); retrying ({attempt}/{})", opts.max_attempts));
                // The file is the truth for where to continue.
                pos = out.metadata().map(|m| m.len()).unwrap_or(pos);
                let wait = Duration::from_secs((2u64 << attempt.min(5)).min(60));
                if !clock.sleep(wait, cancel) {
                    return Err(AreaError::cancelled(STEP));
                }
            }
        }
    }
    out.flush().map_err(|e| AreaError::io(STEP, "cannot write", &part, &e))?;
    drop(out);

    // Verify, then publish atomically.
    let got_len = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if got_len != head.len {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&part_meta);
        return Err(fail(format!("the file has {got_len} bytes but the server announced {}; the partial download was deleted", head.len), "run the same command again"));
    }
    ev(rep, "verifying the MD5 checksum", 0, head.len);
    let sum = md5::md5_file(&part, |d| {
        if d % (64 << 20) < (1 << 20) {
            ev(rep, "verifying the MD5 checksum", d, head.len);
        }
    })
    .map_err(|e| AreaError::io(STEP, "cannot read", &part, &e))?;
    if sum != expected {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&part_meta);
        return Err(fail(
            format!("MD5 mismatch for {name}: expected {expected}, got {sum}; the partial download was deleted"),
            "run the same command again to download it afresh",
        ));
    }
    let _ = std::fs::remove_file(&final_path);
    std::fs::rename(&part, &final_path).map_err(|e| AreaError::io(STEP, "cannot move into place", &final_path, &e))?;
    let _ = std::fs::remove_file(&part_meta);
    let rec = SourceRecord { pbf: final_path.clone(), bytes: head.len, md5: sum, osm_timestamp: pbf_timestamp(&final_path)?, url: head.final_url, downloaded, resumed_from };
    write_source(&opts.dest, &rec)?;
    ev(rep, "done", head.len, head.len);
    Ok(rec)
}
