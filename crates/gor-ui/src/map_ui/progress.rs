//! The progress lines `gor-area ... --progress json` writes on stdout, one JSON object per line.
//!
//! The format is the one in `crates/gor-area/README.md`:
//!
//! ```text
//! {"step":"dem","detail":"tile N50E029","done":1,"total":1}
//! {"step":"done","detail":"<pack dir>","done":1,"total":1,"pack":..,"summary":..,"downloaded_bytes":n,...}
//! {"step":"error","failed_step":"<step>","message":"..","remedy":".."}
//! ```
//!
//! Anything that is not such an object (an empty line, a stray log line) parses to `None` and is ignored.

use serde_json::Value;

/// One parsed line.
#[derive(Clone, Debug, PartialEq)]
pub enum ProgressLine {
    /// A step is under way: `done` of `total` units.
    Step { step: String, detail: String, done: u64, total: u64 },
    /// The closing line of a successful run.
    Done { detail: String, pack: Option<String>, downloaded_bytes: Option<u64> },
    /// The closing line of a failed (or cancelled) run.
    Error { failed_step: String, message: String, remedy: String },
}

/// Parse one stdout line.
pub fn parse_progress_line(line: &str) -> Option<ProgressLine> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let step = text("step")?;
    match step.as_str() {
        "done" => Some(ProgressLine::Done {
            detail: text("detail").unwrap_or_default(),
            pack: text("pack"),
            downloaded_bytes: v.get("downloaded_bytes").and_then(Value::as_u64),
        }),
        "error" => Some(ProgressLine::Error {
            failed_step: text("failed_step").unwrap_or_default(),
            message: text("message").unwrap_or_else(|| "the tool reported an error".into()),
            remedy: text("remedy").unwrap_or_default(),
        }),
        _ => {
            let done = v.get("done").and_then(Value::as_u64)?;
            let total = v.get("total").and_then(Value::as_u64)?;
            Some(ProgressLine::Step { step, detail: text("detail").unwrap_or_default(), done, total })
        }
    }
}

/// The name of a build step as the confirm panel shows it.
pub fn step_title(step: &str) -> &'static str {
    match step {
        "plan" => "Planning the download",
        "dem" => "Elevation tiles (Copernicus DEM GLO-30)",
        "osm-power" => "Power towers, poles and lines (OpenStreetMap)",
        "osm-buildings" => "Buildings (OpenStreetMap)",
        "osm-roads" => "Roads and places (OpenStreetMap)",
        "build-terrain" => "Building the terrain",
        "build-world" => "Building the world",
        "write" => "Writing the field",
        "verify" => "Checking the field",
        "viewport" => "Map tiles",
        "hillshade" => "Shaded relief",
        _ => "Working",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_step_line() {
        assert_eq!(
            parse_progress_line(r#"{"step":"dem","detail":"tile N50E029","done":1,"total":1}"#),
            Some(ProgressLine::Step { step: "dem".into(), detail: "tile N50E029".into(), done: 1, total: 1 })
        );
    }

    #[test]
    fn parses_the_closing_lines() {
        let done = r#"{"step":"done","detail":"C:\\p\\areas\\x","done":1,"total":1,"pack":"C:\\p\\areas\\x","downloaded_bytes":123,"has_route":true}"#;
        assert_eq!(
            parse_progress_line(done),
            Some(ProgressLine::Done { detail: "C:\\p\\areas\\x".into(), pack: Some("C:\\p\\areas\\x".into()), downloaded_bytes: Some(123) })
        );
        let err = r#"{"step":"error","failed_step":"osm-roads","message":"all mirrors busy","remedy":"try again later"}"#;
        assert_eq!(
            parse_progress_line(err),
            Some(ProgressLine::Error { failed_step: "osm-roads".into(), message: "all mirrors busy".into(), remedy: "try again later".into() })
        );
    }

    #[test]
    fn ignores_everything_else() {
        for junk in ["", "   ", "plain log text", "{not json", r#"{"detail":"no step"}"#, r#"{"step":"dem","detail":"x"}"#] {
            assert_eq!(parse_progress_line(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn every_documented_step_has_a_title() {
        for s in ["plan", "dem", "osm-power", "osm-buildings", "osm-roads", "build-terrain", "build-world", "write", "verify"] {
            assert_ne!(step_title(s), "Working", "{s}");
        }
    }
}
