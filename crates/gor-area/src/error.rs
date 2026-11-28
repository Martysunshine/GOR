//! Errors, progress reporting and cancellation shared by every step.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How a failure maps to the process exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Bad arguments (exit 2).
    Usage,
    /// Anything that went wrong while working (exit 1).
    Failure,
    /// The user (or the app) cancelled; nothing was left behind (exit 1).
    Cancelled,
}

/// A failure that names the step and a remedy.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
#[error("{step}: {message}. Remedy: {remedy}")]
pub struct AreaError {
    pub kind: Kind,
    pub step: &'static str,
    pub message: String,
    pub remedy: String,
}

impl AreaError {
    pub fn new(step: &'static str, message: impl Into<String>, remedy: impl Into<String>) -> Self {
        AreaError { kind: Kind::Failure, step, message: message.into(), remedy: remedy.into() }
    }
    pub fn usage(message: impl Into<String>, remedy: impl Into<String>) -> Self {
        AreaError { kind: Kind::Usage, step: "plan", message: message.into(), remedy: remedy.into() }
    }
    pub fn cancelled(step: &'static str) -> Self {
        AreaError {
            kind: Kind::Cancelled,
            step,
            message: "cancelled".into(),
            remedy: "run the same command again; downloaded data stays in the cache and is reused".into(),
        }
    }
    pub fn io(step: &'static str, what: &str, path: &Path, e: &std::io::Error) -> Self {
        AreaError::new(
            step,
            format!("{what} {}: {e}", path.display()),
            "check that the folder exists, is writable and the disk is not full",
        )
    }
    /// The closing JSON object of the progress protocol: `{"step":"error","message":..,"remedy":..}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"step": "error", "failed_step": self.step, "message": self.message, "remedy": self.remedy})
    }
    pub fn exit_code(&self) -> i32 {
        if self.kind == Kind::Usage { 2 } else { 1 }
    }
}

/// One progress event (`{"step":..,"detail":..,"done":..,"total":..}` on stdout with `--progress json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub step: &'static str,
    pub detail: String,
    pub done: u64,
    pub total: u64,
}

impl Event {
    /// The JSON line (keys in a fixed order, no trailing newline).
    pub fn to_json_line(&self) -> String {
        serde_json::json!({"step": self.step, "detail": self.detail, "done": self.done, "total": self.total})
            .to_string()
    }
}

/// Receives progress events and human-readable notes.
pub trait Reporter: Send + Sync {
    fn event(&self, ev: &Event);
    /// Human text (stderr in the CLI).
    fn note(&self, text: &str);
    /// The closing line: `done` or `error` object (stdout JSON in json mode) and its human text.
    fn finish(&self, value: &serde_json::Value, human: &str);
}

/// JSON lines on stdout, human text on stderr.
pub struct JsonReporter;

impl Reporter for JsonReporter {
    fn event(&self, ev: &Event) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", ev.to_json_line());
        let _ = out.flush();
    }
    fn note(&self, text: &str) {
        eprintln!("{text}");
    }
    fn finish(&self, value: &serde_json::Value, human: &str) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{value}");
        let _ = out.flush();
        eprintln!("{human}");
    }
}

/// Everything on stderr; stdout stays free for results.
pub struct HumanReporter;

impl Reporter for HumanReporter {
    fn event(&self, ev: &Event) {
        if ev.total > 0 {
            eprintln!("[{}] {} ({}/{})", ev.step, ev.detail, ev.done, ev.total);
        } else {
            eprintln!("[{}] {}", ev.step, ev.detail);
        }
    }
    fn note(&self, text: &str) {
        eprintln!("{text}");
    }
    fn finish(&self, _: &serde_json::Value, human: &str) {
        eprintln!("{human}");
    }
}

/// Collects events and notes (tests).
#[derive(Default)]
pub struct VecReporter {
    pub events: Mutex<Vec<Event>>,
    pub notes: Mutex<Vec<String>>,
    pub finals: Mutex<Vec<serde_json::Value>>,
}

impl Reporter for VecReporter {
    fn event(&self, ev: &Event) {
        self.events.lock().unwrap().push(ev.clone());
    }
    fn note(&self, text: &str) {
        self.notes.lock().unwrap().push(text.to_string());
    }
    fn finish(&self, value: &serde_json::Value, _: &str) {
        self.finals.lock().unwrap().push(value.clone());
    }
}

/// Discards everything.
pub struct NullReporter;
impl Reporter for NullReporter {
    fn event(&self, _: &Event) {}
    fn note(&self, _: &str) {}
    fn finish(&self, _: &serde_json::Value, _: &str) {}
}

/// Cancellation: a flag (set from stdin closing or by a test) or a `cancel` file in the cache dir.
#[derive(Clone, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    file: Option<PathBuf>,
}

impl Cancel {
    pub fn new(file: Option<PathBuf>) -> Self {
        Cancel { flag: Arc::new(AtomicBool::new(false)), file }
    }
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst) || self.file.as_ref().is_some_and(|f| f.exists())
    }
    pub fn check(&self, step: &'static str) -> Result<(), AreaError> {
        if self.is_cancelled() { Err(AreaError::cancelled(step)) } else { Ok(()) }
    }
}

/// Time source, so that back-off and the wall-time limit are testable without waiting.
pub trait Clock: Send + Sync {
    /// Time since the tool started.
    fn elapsed(&self) -> Duration;
    /// Sleep, returning early (false) when cancelled.
    fn sleep(&self, d: Duration, cancel: &Cancel) -> bool;
}

/// The real clock.
pub struct SystemClock {
    start: std::time::Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        SystemClock { start: std::time::Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
    fn sleep(&self, d: Duration, cancel: &Cancel) -> bool {
        let end = std::time::Instant::now() + d;
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let now = std::time::Instant::now();
            if now >= end {
                return true;
            }
            std::thread::sleep((end - now).min(Duration::from_millis(200)));
        }
    }
}

/// A clock that never waits: `sleep` only advances virtual time (tests).
#[derive(Default)]
pub struct FakeClock {
    now: Mutex<Duration>,
    pub sleeps: Mutex<Vec<Duration>>,
}

impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, d: Duration, cancel: &Cancel) -> bool {
        if cancel.is_cancelled() {
            return false;
        }
        *self.now.lock().unwrap() += d;
        self.sleeps.lock().unwrap().push(d);
        true
    }
}

/// Today's date (UTC) as `YYYY-MM-DD`, without a calendar dependency.
pub fn today_iso() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    civil_from_days((secs / 86_400) as i64)
}

pub(crate) fn civil_from_days(z: i64) -> String {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), "1970-01-01");
        assert_eq!(civil_from_days(20_785), "2026-11-28");
        assert_eq!(civil_from_days(19_782), "2024-02-29");
    }

    #[test]
    fn json_line_has_the_documented_keys() {
        let ev = Event { step: "dem", detail: "tile N50E030".into(), done: 3, total: 12 };
        let v: serde_json::Value = serde_json::from_str(&ev.to_json_line()).unwrap();
        assert_eq!(v["step"], "dem");
        assert_eq!(v["detail"], "tile N50E030");
        assert_eq!(v["done"], 3);
        assert_eq!(v["total"], 12);
    }

    #[test]
    fn cancel_file_and_flag() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cancel::new(Some(dir.path().join("cancel")));
        assert!(c.check("dem").is_ok());
        std::fs::write(dir.path().join("cancel"), b"").unwrap();
        assert_eq!(c.check("dem").unwrap_err().kind, Kind::Cancelled);
        let c2 = Cancel::new(None);
        c2.cancel();
        assert!(c2.is_cancelled());
    }
}
