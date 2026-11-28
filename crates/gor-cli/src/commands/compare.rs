//! `compare <baseline-run> <variant-run> [--format text|json|csv] [--demo-answers]`.
//!
//! The same `gor_analysis` implementation the desktop app uses: the metrics,
//! the locked-input check, the deltas, the recorded causes and the three demo
//! answers. A cause is stated only when a matching event exists in the
//! variant's log.

use super::fail;
use crate::runs::load_run;
use gor_analysis::{Comparison, InputKind, RunMetrics, cause_phrase, demo_answers, metrics_csv, revision_label};
use std::io::Write;
use std::path::Path;

/// Output format of `compare`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareFormat {
    Text,
    Json,
    Csv,
}

/// Prefix every line of a one-run CSV with its role, so two runs share one table.
fn with_role(role: &str, csv: &str, first_run: bool) -> String {
    let mut out = String::new();
    for (i, line) in csv.lines().enumerate() {
        if i == 0 {
            if first_run {
                out.push_str(&format!("role,{line}\n"));
            }
        } else {
            out.push_str(&format!("{role},{line}\n"));
        }
    }
    out
}

fn text(c: &Comparison, baseline_at: &str, variant_at: &str, demo: bool, out: &mut dyn Write) {
    let _ = writeln!(out, "baseline  {baseline_at}");
    let _ = writeln!(out, "variant   {variant_at}");
    for line in c.summary_lines() {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "inputs (Locked = identical on both sides, Changed = differs):");
    for d in &c.inputs {
        match d.kind {
            InputKind::Locked => {
                let _ = writeln!(out, "  Locked   {} = {}", d.field, d.baseline);
            }
            InputKind::Changed => {
                let _ = writeln!(out, "  Changed  {}: {} -> {}", d.field, d.baseline, d.variant);
            }
        }
    }
    let _ = writeln!(out, "metric deltas (variant minus baseline):");
    for d in &c.deltas {
        let scope = d.vehicle.as_ref().map_or_else(|| "run".to_string(), ToString::to_string);
        let _ = writeln!(out, "  {scope} {}: {} -> {} ({:+})", d.metric.key(), d.baseline, d.variant, d.delta);
    }
    let _ = writeln!(out, "causes (stated only when the variant's event log records them):");
    if c.missed_stops.is_empty() {
        let _ = writeln!(out, "  none: every inspection the baseline completed was also completed in the variant");
    }
    for m in &c.missed_stops {
        let _ = writeln!(
            out,
            "  {} missed {} (baseline completed it at tick {}): {}",
            m.vehicle_id,
            m.stop_id,
            m.baseline_completed_tick,
            cause_phrase(&m.cause)
        );
    }
    if demo {
        let _ = writeln!(out, "demonstration answers:");
        for line in demo_answers(c).text_lines() {
            let _ = writeln!(out, "  {line}");
        }
    }
    let _ = writeln!(out, "{}", gor_core::INDICATIVE_LABEL);
}

/// `compare`
pub fn compare(
    home: &Path,
    baseline: &str,
    variant: &str,
    format: CompareFormat,
    demo: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let (b, b_at) = match load_run(home, baseline) {
        Ok(r) => r,
        Err(e) => return fail(err, format!("baseline run: {e}")),
    };
    let (v, v_at) = match load_run(home, variant) {
        Ok(r) => r,
        Err(e) => return fail(err, format!("variant run: {e}")),
    };
    let comparison = Comparison::new(&b, &v);
    match format {
        CompareFormat::Text => {
            let describe = |r: &gor_sim::RunRecord, at: &Path| {
                format!(
                    "{}  {}  event digest {}",
                    at.display(),
                    revision_label(r.manifest.plan.exercise.revision_id.as_ref().map(ToString::to_string).as_deref()),
                    r.summary.event_digest
                )
            };
            text(&comparison, &describe(&b, &b_at), &describe(&v, &v_at), demo, out);
        }
        CompareFormat::Json => {
            let mut doc = serde_json::Map::new();
            let parse = |s: String| serde_json::from_str::<serde_json::Value>(&s).unwrap_or(serde_json::Value::Null);
            doc.insert("comparison".into(), parse(comparison.to_json()));
            if demo {
                doc.insert("demo_answers".into(), parse(demo_answers(&comparison).to_json()));
            }
            match serde_json::to_string_pretty(&serde_json::Value::Object(doc)) {
                Ok(s) => {
                    let _ = writeln!(out, "{s}");
                }
                Err(e) => return fail(err, e),
            }
        }
        CompareFormat::Csv => {
            let _ = write!(out, "{}", with_role("baseline", &metrics_csv(&RunMetrics::from_record(&b)), true));
            let _ = write!(out, "{}", with_role("variant", &metrics_csv(&RunMetrics::from_record(&v)), false));
        }
    }
    0
}
