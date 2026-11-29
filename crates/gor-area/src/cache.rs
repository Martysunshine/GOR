//! Cache manager: a size cap with least-recently-used eviction at tile granularity, shared by the viewport cache
//! (`viewport/t<ix>_<iy>.json`), the build cache (`dem/*.tif`, `osm/<class>.json`, `osm/parts/**`), the satellite-image
//! cache (`imagery/stac/*.json` searches and `imagery/cog/**/*.bin` byte ranges) and a status /
//! clear report that also counts the optional offline extract (`extract/`, never evicted automatically).
//!
//! Recency is the file's modification time, which every use refreshes (`touch`), so it survives between runs and
//! between processes. Files used within `protect_recent`, and files pinned by the running build or viewport, are
//! never evicted. The clock is injectable, so tests are deterministic.

use crate::error::AreaError;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const DEFAULT_CACHE_MAX_MB: u64 = 2048;
/// Files used this recently are not evicted (they may belong to a build in another process).
pub const PROTECT_RECENT: Duration = Duration::from_secs(10 * 60);

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Dem,
    Osm,
    Viewport,
    Imagery,
    Extract,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Dem, Kind::Osm, Kind::Viewport, Kind::Imagery, Kind::Extract];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Dem => "dem",
            Kind::Osm => "osm",
            Kind::Viewport => "viewport",
            Kind::Imagery => "imagery",
            Kind::Extract => "extract",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
    pub bytes: u64,
    pub used: SystemTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evicted {
    pub files: u64,
    pub bytes: u64,
}

type KindStat = (u64, u64, Option<SystemTime>, Option<SystemTime>);

pub struct CacheManager {
    root: PathBuf,
    /// 0 = unlimited.
    pub cap_bytes: u64,
    now: Box<dyn Fn() -> SystemTime + Send + Sync>,
    pub protect_recent: Duration,
}

fn walk(dir: &Path, kind: Kind, ext: &[&str], out: &mut Vec<Entry>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            walk(&p, kind, ext, out);
        } else if ext.is_empty() || p.extension().and_then(|x| x.to_str()).is_some_and(|x| ext.contains(&x)) {
            out.push(Entry { path: p, kind, bytes: m.len(), used: m.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
        }
    }
}

impl CacheManager {
    pub fn new(root: impl Into<PathBuf>, cap_mb: u64) -> Self {
        Self::with_clock(root, cap_mb, Box::new(SystemTime::now))
    }

    pub fn with_clock(root: impl Into<PathBuf>, cap_mb: u64, now: Box<dyn Fn() -> SystemTime + Send + Sync>) -> Self {
        CacheManager { root: root.into(), cap_bytes: cap_mb.saturating_mul(1 << 20), now, protect_recent: PROTECT_RECENT }
    }

    /// Every cache file with its size and last use.
    pub fn entries(&self) -> Vec<Entry> {
        let mut v = Vec::new();
        walk(&self.root.join("dem"), Kind::Dem, &["tif"], &mut v);
        walk(&self.root.join("osm"), Kind::Osm, &["json"], &mut v);
        walk(&self.root.join("viewport"), Kind::Viewport, &["json"], &mut v);
        walk(&self.root.join("imagery"), Kind::Imagery, &["json", "bin"], &mut v);
        walk(&self.root.join("extract"), Kind::Extract, &[], &mut v);
        v.sort_by(|a, b| a.path.cmp(&b.path));
        v
    }

    /// Mark a file as used now.
    pub fn touch(&self, path: &Path) {
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
            let _ = f.set_modified((self.now)());
        }
    }

    /// Delete least-recently-used tiles until the evictable kinds (dem, osm, viewport, imagery) fit the cap. The extract is
    /// never evicted; `pinned` files and files used within `protect_recent` stay.
    pub fn enforce(&self, pinned: &HashSet<PathBuf>) -> Evicted {
        let mut ev = Evicted::default();
        if self.cap_bytes == 0 {
            return ev;
        }
        let mut list: Vec<Entry> = self.entries().into_iter().filter(|e| e.kind != Kind::Extract).collect();
        let mut total: u64 = list.iter().map(|e| e.bytes).sum();
        if total <= self.cap_bytes {
            return ev;
        }
        let now = (self.now)();
        list.sort_by(|a, b| a.used.cmp(&b.used).then(a.path.cmp(&b.path)));
        for e in list {
            if total <= self.cap_bytes {
                break;
            }
            let recent = now.duration_since(e.used).map_or(true, |d| d < self.protect_recent);
            if recent || pinned.contains(&e.path) {
                continue;
            }
            if std::fs::remove_file(&e.path).is_ok() {
                total -= e.bytes;
                ev.files += 1;
                ev.bytes += e.bytes;
            }
        }
        ev
    }

    pub fn status(&self) -> Value {
        let mut per: BTreeMap<&'static str, KindStat> = BTreeMap::new();
        for k in Kind::ALL {
            per.insert(k.name(), (0, 0, None, None));
        }
        for e in self.entries() {
            let s = per.get_mut(e.kind.name()).expect("all kinds present");
            s.0 += 1;
            s.1 += e.bytes;
            s.2 = Some(s.2.map_or(e.used, |o| o.min(e.used)));
            s.3 = Some(s.3.map_or(e.used, |o| o.max(e.used)));
        }
        let iso = |t: Option<SystemTime>| {
            t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(Value::Null, |d| json!(crate::extract::index::iso_from_epoch(d.as_secs() as i64)))
        };
        let mut kinds = serde_json::Map::new();
        let (mut total, mut evictable) = (0u64, 0u64);
        for (k, (files, bytes, old, new)) in &per {
            total += bytes;
            if *k != "extract" {
                evictable += bytes;
            }
            kinds.insert((*k).to_string(), json!({"files": files, "tiles": files, "bytes": bytes, "oldest_use": iso(*old), "newest_use": iso(*new)}));
        }
        json!({"cache_dir": self.root.display().to_string(), "cap_bytes": self.cap_bytes, "total_bytes": total, "evictable_bytes": evictable, "kinds": kinds})
    }

    /// Delete cache files (all kinds, or one) optionally only those not used for `older_than_days`.
    pub fn clear(&self, kind: Option<Kind>, older_than_days: Option<u64>) -> Result<Evicted, AreaError> {
        let now = (self.now)();
        let mut ev = Evicted::default();
        for e in self.entries() {
            if kind.is_some_and(|k| k != e.kind) {
                continue;
            }
            if let Some(d) = older_than_days {
                let age = now.duration_since(e.used).unwrap_or_default();
                if age < Duration::from_secs(d * 86_400) {
                    continue;
                }
            }
            std::fs::remove_file(&e.path).map_err(|x| AreaError::io("cache", "cannot delete", &e.path, &x))?;
            ev.files += 1;
            ev.bytes += e.bytes;
        }
        if kind == Some(Kind::Extract) || kind.is_none() && older_than_days.is_none() {
            let _ = std::fs::remove_dir_all(self.root.join("extract"));
        }
        Ok(ev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn clock(t: &Arc<AtomicU64>) -> Box<dyn Fn() -> SystemTime + Send + Sync> {
        let t = Arc::clone(t);
        Box::new(move || SystemTime::UNIX_EPOCH + Duration::from_secs(t.load(Ordering::SeqCst)))
    }

    fn put(root: &Path, rel: &str, n: usize) -> PathBuf {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![7u8; n]).unwrap();
        p
    }

    #[test]
    fn evicts_least_recently_used_tiles_but_never_pinned_or_recent_ones() {
        let d = tempfile::tempdir().unwrap();
        let t = Arc::new(AtomicU64::new(1_000_000));
        let m = CacheManager::with_clock(d.path(), 1, clock(&t)); // 1 MiB cap
        let a = put(d.path(), "viewport/t1_1.json", 400_000);
        let b = put(d.path(), "viewport/t1_2.json", 400_000);
        let c = put(d.path(), "osm/buildings.json", 400_000);
        let ex = put(d.path(), "extract/manifest.json", 5_000_000);
        for (p, at) in [(&a, 1_000_100u64), (&b, 1_000_200), (&c, 1_000_300)] {
            t.store(at, Ordering::SeqCst);
            m.touch(p);
        }
        t.store(1_000_300 + 3600, Ordering::SeqCst);
        // Touch a again: b is now the oldest.
        m.touch(&a);
        // Pin b: so the oldest evictable is c, not b.
        let pins: HashSet<PathBuf> = [b.clone()].into();
        let ev = m.enforce(&pins);
        assert_eq!(ev.files, 1);
        assert!(a.exists() && b.exists() && !c.exists(), "pinned b survives, older c goes");
        assert!(ex.exists(), "the extract is never evicted");
        // Without pins b (older than a) goes next once over the cap again.
        put(d.path(), "dem/x.tif", 300_000);
        t.store(1_000_300 + 7200, Ordering::SeqCst);
        let ev = m.enforce(&HashSet::new());
        assert!(ev.files >= 1 && !b.exists() && a.exists(), "{ev:?}");
        // Recently used files are protected even over the cap.
        let tiny = CacheManager::with_clock(d.path(), 0, clock(&t));
        assert_eq!(tiny.enforce(&HashSet::new()), Evicted::default(), "cap 0 means unlimited");
        let m2 = CacheManager::with_clock(d.path(), 1, clock(&t));
        let fresh = put(d.path(), "viewport/t9_9.json", 1_200_000);
        m2.touch(&fresh);
        m2.enforce(&HashSet::new());
        assert!(fresh.exists(), "used a moment ago");
    }

    #[test]
    fn status_and_clear_by_kind_and_age() {
        let d = tempfile::tempdir().unwrap();
        let t = Arc::new(AtomicU64::new(10 * 86_400));
        let m = CacheManager::with_clock(d.path(), 100, clock(&t));
        let old = put(d.path(), "viewport/t1_1.json", 100);
        let new = put(d.path(), "viewport/t1_2.json", 200);
        put(d.path(), "dem/a.tif", 1000);
        t.store(86_400, Ordering::SeqCst);
        m.touch(&old);
        t.store(9 * 86_400, Ordering::SeqCst);
        m.touch(&new);
        t.store(10 * 86_400, Ordering::SeqCst);
        let s = m.status();
        assert_eq!(s["kinds"]["viewport"]["files"], 2);
        assert_eq!(s["kinds"]["viewport"]["bytes"], 300);
        assert_eq!(s["kinds"]["dem"]["bytes"], 1000);
        assert_eq!(s["kinds"]["extract"]["files"], 0);
        assert_eq!(s["kinds"]["viewport"]["oldest_use"], "1970-01-02T00:00:00Z");
        let ev = m.clear(Some(Kind::Viewport), Some(5)).unwrap();
        assert_eq!(ev.files, 1);
        assert!(!old.exists() && new.exists());
        let ev = m.clear(Some(Kind::Dem), None).unwrap();
        assert_eq!(ev.bytes, 1000);
        assert_eq!(m.status()["kinds"]["viewport"]["files"], 1);
    }
}
