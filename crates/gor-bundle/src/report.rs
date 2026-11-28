//! `report.html`: one self-contained page for reading a bundle offline.
//!
//! Everything (CSS, JavaScript, recorded data) is inline. The page makes no
//! request of any kind: it has no `src` or `href` attribute, no stylesheet or
//! font link and no URL at all. Text from the run (names, IDs, labels) is
//! HTML-escaped when it is written into the markup and is inserted with
//! `textContent` by the script; the embedded data block escapes `<`, `>` and
//! `&` so it can never close its own `<script>` element.
//!
//! The output is a pure function of its inputs: no clock, no randomness.

use crate::format::{BundleKind, BundleManifest};
use gor_analysis::{Comparison, InputKind, RunMetrics, demo_answers};
use gor_core::INDICATIVE_LABEL;
use gor_core::event::{Event, EventKind};
use gor_core::ids::{RouteId, SegmentId, StopId};
use gor_core::snapshot::VehicleMode;
use gor_core::world::World;
use gor_scenario::Revision;
use gor_sim::{ObservationFate, ResolvedPath, RunRecord};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Most recorded ticks embedded for the scrubber (longer runs are sampled).
const MAX_FRAMES: usize = 20_000;
/// Most event rows and observation rows written per run.
const MAX_ROWS: usize = 5_000;

/// One run as the report sees it.
pub struct ReportRun<'a> {
    pub role: &'a str,
    pub record: &'a RunRecord,
}

/// Everything the report is made from.
pub struct ReportInput<'a> {
    pub bundle: &'a BundleManifest,
    pub runs: Vec<ReportRun<'a>>,
    pub comparison: Option<&'a Comparison>,
    pub world: &'a World,
    pub revisions: &'a [Revision],
    /// Checksums of the other files of the bundle (path to SHA-256).
    pub sums: &'a BTreeMap<String, String>,
}

/// Escape text for HTML element content and quoted attribute values.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && c != '\n' && c != '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `1234567` micro... as `Wh` with three decimals, rounded down: `uj / 3_600_000` mWh.
fn wh(uj: i64) -> String {
    let sign = if uj < 0 { "-" } else { "" };
    let mwh = uj.unsigned_abs() / 3_600_000;
    format!("{sign}{}.{:03} Wh", mwh / 1000, mwh % 1000)
}

fn signed(v: i64) -> String {
    if v > 0 { format!("+{v}") } else { v.to_string() }
}

fn short(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

/// The label a run carries: the revision's label, or "Baseline".
fn run_label(role: &str, record: &RunRecord, revisions: &[Revision]) -> String {
    match &record.manifest.plan.exercise.revision_id {
        None => "Baseline".to_string(),
        Some(id) => revisions
            .iter()
            .find(|r| &r.revision_id == id)
            .map_or_else(|| format!("{role} ({id})"), |r| r.label.clone()),
    }
}

fn mode_index(mode: VehicleMode) -> usize {
    match mode {
        VehicleMode::Waiting => 0,
        VehicleMode::Moving => 1,
        VehicleMode::Inspecting => 2,
        VehicleMode::Blocked => 3,
        VehicleMode::PausedOutage => 4,
        VehicleMode::Exhausted => 5,
        VehicleMode::Finished => 6,
    }
}

const MODES: [VehicleMode; 7] = [
    VehicleMode::Waiting,
    VehicleMode::Moving,
    VehicleMode::Inspecting,
    VehicleMode::Blocked,
    VehicleMode::PausedOutage,
    VehicleMode::Exhausted,
    VehicleMode::Finished,
];

/// A text for inside a `<script type="application/json">` element.
fn json_for_script(value: &serde_json::Value) -> String {
    let text = serde_json::to_string(value).expect("report data serialises");
    text.replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026").replace('\u{2028}', "\\u2028").replace(
        '\u{2029}',
        "\\u2029",
    )
}

// ---------------------------------------------------------------------------
// Plan view geometry (integer decimetres, y flipped so north is up)
// ---------------------------------------------------------------------------

struct View {
    minx: i64,
    y0: i64,
    width: i64,
    height: i64,
}

impl View {
    fn x(&self, x_mm: i64) -> i64 {
        x_mm.div_euclid(100) - self.minx
    }
    fn y(&self, y_mm: i64) -> i64 {
        self.y0 - y_mm.div_euclid(100)
    }
}

type NamedLine = (String, Vec<(i64, i64)>);

struct Layer {
    route: Vec<(i64, i64)>,
    air: Vec<Vec<(i64, i64)>>,
    stops: Vec<(String, i64, i64)>,
    closed: BTreeMap<usize, Vec<NamedLine>>,
}

fn collect_view(input: &ReportInput<'_>) -> (View, Layer) {
    // Which part of which route the vehicles use.
    let mut windows: BTreeMap<&RouteId, (i64, i64)> = BTreeMap::new();
    let mut stops: BTreeSet<&StopId> = BTreeSet::new();
    let mut air_paths: Vec<Vec<(i64, i64)>> = Vec::new();
    let mut seen_air: BTreeSet<String> = BTreeSet::new();
    for run in &input.runs {
        for v in &run.record.manifest.vehicles {
            match &v.path {
                ResolvedPath::Road { route_id, start_um, end_um, stops: s, .. } => {
                    let (lo, hi) = (*start_um.min(end_um), *start_um.max(end_um));
                    let w = windows.entry(route_id).or_insert((lo, hi));
                    w.0 = w.0.min(lo);
                    w.1 = w.1.max(hi);
                    stops.extend(s.iter().map(|x| &x.stop_id));
                }
                ResolvedPath::Air { waypoints, closed, .. } => {
                    let mut pts: Vec<(i64, i64)> = waypoints.iter().map(|w| (w.pos.x_mm, w.pos.y_mm)).collect();
                    if *closed && let Some(first) = pts.first().copied() {
                        pts.push(first);
                    }
                    let key = format!("{pts:?}");
                    if seen_air.insert(key) {
                        air_paths.push(pts);
                    }
                }
                ResolvedPath::Stationary => {}
            }
        }
    }

    const MARGIN_UM: i64 = 1_500_000_000;
    let mut route_pts: Vec<(i64, i64)> = Vec::new();
    for (route_id, (lo, hi)) in &windows {
        if let Some(route) = input.world.routes.get(*route_id) {
            for (i, p) in route.vertices().iter().enumerate() {
                let c = route.vertex_chainage_um(i);
                if c >= lo - MARGIN_UM && c <= hi + MARGIN_UM {
                    route_pts.push((p.x_mm, p.y_mm));
                }
            }
        }
    }
    let mut stop_pts: Vec<(String, (i64, i64))> = Vec::new();
    for id in &stops {
        if let Some(pos) = input.world.stop_pos(id) {
            let name = input.world.stops.get(*id).map_or_else(|| id.to_string(), |s| s.name.clone());
            stop_pts.push((name, (pos.x_mm, pos.y_mm)));
        }
    }

    let mut all: Vec<(i64, i64)> = route_pts.clone();
    all.extend(air_paths.iter().flatten().copied());
    all.extend(stop_pts.iter().map(|(_, p)| *p));
    let (mut minx, mut maxx, mut miny, mut maxy) = (0i64, 1_000_000i64, 0i64, 1_000_000i64);
    if let Some(first) = all.first() {
        (minx, maxx, miny, maxy) = (first.0, first.0, first.1, first.1);
        for (x, y) in &all {
            minx = minx.min(*x);
            maxx = maxx.max(*x);
            miny = miny.min(*y);
            maxy = maxy.max(*y);
        }
    }
    // Decimetres, with a margin of 6% (at least 20 m) all round.
    let (minx, maxx, miny, maxy) = (minx.div_euclid(100), maxx.div_euclid(100), miny.div_euclid(100), maxy.div_euclid(100));
    let pad = (((maxx - minx).max(maxy - miny)) / 16).max(200);
    let view = View { minx: minx - pad, y0: maxy + pad, width: (maxx - minx) + 2 * pad, height: (maxy - miny) + 2 * pad };

    let mut closed: BTreeMap<usize, Vec<NamedLine>> = BTreeMap::new();
    for (ri, run) in input.runs.iter().enumerate() {
        let mut done: BTreeSet<&SegmentId> = BTreeSet::new();
        for v in &run.record.manifest.vehicles {
            if let ResolvedPath::Road { route_id, closed_segments, .. } = &v.path
                && let Some(route) = input.world.routes.get(route_id)
            {
                for id in closed_segments {
                    if !done.insert(id) {
                        continue;
                    }
                    if let Some(index) = route.segment_index(id) {
                        let seg = &route.segments()[index];
                        let pts: Vec<(i64, i64)> = (seg.first_vertex..=seg.last_vertex)
                            .map(|i| route.vertices()[i as usize])
                            .map(|p| (view.x(p.x_mm), view.y(p.y_mm)))
                            .collect();
                        closed.entry(ri).or_default().push((id.to_string(), pts));
                    }
                }
            }
        }
    }
    let to_view = |pts: &[(i64, i64)]| -> Vec<(i64, i64)> { pts.iter().map(|(x, y)| (view.x(*x), view.y(*y))).collect() };
    let layer = Layer {
        route: to_view(&route_pts),
        air: air_paths.iter().map(|p| to_view(p)).collect(),
        stops: stop_pts.iter().map(|(n, (x, y))| (n.clone(), view.x(*x), view.y(*y))).collect(),
        closed,
    };
    (view, layer)
}

fn points(pts: &[(i64, i64)]) -> String {
    let mut s = String::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        let _ = write!(s, "{x},{y}");
    }
    s
}

// ---------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------

const CSS: &str = r#"
:root{--bg:#fbfbfa;--fg:#1d2330;--mute:#586074;--line:#cfd3dc;--card:#fff;--warn:#fff4d6;--warnfg:#5a4300;--hit:#ffe58a;--route:#6b7385;--closed:#d11f1f;--air:#2b6cb0;--stop:#1d2330;--c0:#b4400f;--c1:#0d6b7c;--c2:#6a3fb0;--c3:#3b7a1c}
@media (prefers-color-scheme:dark){:root:not([data-theme=light]){--bg:#14171d;--fg:#e6e9f0;--mute:#9aa3b5;--line:#343b4a;--card:#1b1f27;--warn:#3a2f10;--warnfg:#ffe9a8;--hit:#6b5a10;--route:#8d96aa;--closed:#ff6b6b;--air:#74b0ff;--stop:#e6e9f0;--c0:#ff9a62;--c1:#52d0e6;--c2:#b79bff;--c3:#8fdc6a}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:1100px;margin:0 auto;padding:16px}
h1{font-size:1.5rem;margin:.2em 0}h2{font-size:1.2rem;margin:1.6em 0 .5em;border-bottom:1px solid var(--line);padding-bottom:.2em}h3{font-size:1rem;margin:1em 0 .3em}
.banner{background:var(--warn);color:var(--warnfg);border:1px solid var(--line);border-radius:6px;padding:8px 12px;margin:8px 0}
.card{background:var(--card);border:1px solid var(--line);border-radius:6px;padding:8px 14px;margin:8px 0}
table{border-collapse:collapse;width:100%;font-size:.9rem}th,td{border:1px solid var(--line);padding:3px 7px;text-align:left;vertical-align:top}th{background:var(--card)}
td.n,th.n{text-align:right;font-variant-numeric:tabular-nums}
code,.mono{font-family:ui-monospace,Consolas,monospace;font-size:.85em;word-break:break-all}
.scroll{max-height:380px;overflow:auto;border:1px solid var(--line);border-radius:6px}
tr.hit td{background:var(--hit)}tr.chg td{font-weight:600}
.panels{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:12px}
svg{width:100%;height:auto;max-height:560px;background:var(--card);border:1px solid var(--line);border-radius:6px}
.route{fill:none;stroke:var(--route);stroke-width:2}.closed{fill:none;stroke:var(--closed);stroke-width:5}.air{fill:none;stroke:var(--air);stroke-width:1.5;stroke-dasharray:5 4}
.stop{fill:var(--stop)}.lbl{fill:var(--fg)}
.v0{fill:var(--c0)}.v1{fill:var(--c1)}.v2{fill:var(--c2)}.v3{fill:var(--c3)}
input[type=range]{width:100%}
.ctl{display:flex;gap:12px;flex-wrap:wrap;align-items:center;margin:6px 0}
.muted{color:var(--mute)}
"#;

const SCRIPT: &str = r#"
(function(){
var D=JSON.parse(document.getElementById('gor-data').textContent);
function $(id){return document.getElementById(id);}
var sl=$('scrub'),tl=$('tick-label'),prev=[],byTick={};
function addRow(t,row){if(t===null||t===''||isNaN(t))return;(byTick[t]=byTick[t]||[]).push(row);}
function indexRows(sel){var rows=document.querySelectorAll(sel);for(var i=0;i<rows.length;i++){var r=rows[i];addRow(r.getAttribute('data-tick'),r);addRow(r.getAttribute('data-cap'),r);addRow(r.getAttribute('data-del'),r);}}
indexRows('#obs tbody tr');indexRows('#ev tbody tr');
function energy(mwh){return (mwh/1000).toFixed(3)+' Wh';}
function set(i){
 var tick=D.ticks[i];
 tl.textContent='tick '+tick+' ('+(tick*D.tick_ms/1000)+' s)';
 D.runs.forEach(function(run,ri){
  var f=run.frames[i];
  $('svc-'+ri).textContent=run.service[i]?'available':'UNAVAILABLE';
  run.vehicles.forEach(function(v,vi){
   var s=f[vi],m=$('mk-'+ri+'-'+vi),t=$('tx-'+ri+'-'+vi);
   m.setAttribute('cx',s[0]);m.setAttribute('cy',s[1]);
   t.setAttribute('x',s[0]+D.lab);t.setAttribute('y',s[1]-D.lab);
   var c=$('rd-'+ri+'-'+vi).children;
   c[1].textContent=D.modes[s[2]];c[2].textContent=energy(s[3]);c[3].textContent=s[4]+' queued, '+s[5]+' lost';
   c[4].textContent=((s[0]+D.minx)/10).toFixed(1)+', '+((D.y0-s[1])/10).toFixed(1);
  });
 });
 for(var k=0;k<prev.length;k++)prev[k].classList.remove('hit');
 prev=(byTick[tick]||[]).slice();
 for(var j=0;j<prev.length;j++)prev[j].classList.add('hit');
}
sl.max=D.ticks.length-1;sl.value=0;
sl.addEventListener('input',function(){set(parseInt(sl.value,10));});
$('step-back').addEventListener('click',function(){sl.value=Math.max(0,parseInt(sl.value,10)-1);set(parseInt(sl.value,10));});
$('step-fwd').addEventListener('click',function(){sl.value=Math.min(parseInt(sl.max,10),parseInt(sl.value,10)+1);set(parseInt(sl.value,10));});
set(0);
var q=$('ev-filter'),boxes=document.querySelectorAll('#ev-kinds input');
function filter(){
 var text=q.value.toLowerCase(),on={};
 for(var i=0;i<boxes.length;i++)on[boxes[i].getAttribute('data-kind')]=boxes[i].checked;
 var rows=document.querySelectorAll('#ev tbody tr'),shown=0;
 for(var j=0;j<rows.length;j++){var r=rows[j];
  var ok=on[r.getAttribute('data-kind')]&&(text===''||r.textContent.toLowerCase().indexOf(text)>=0);
  r.hidden=!ok;if(ok)shown++;}
 $('ev-count').textContent=shown+' of '+rows.length+' events shown';
}
q.addEventListener('input',filter);
for(var b=0;b<boxes.length;b++)boxes[b].addEventListener('change',filter);
filter();
})();
"#;

/// Render the report.
pub fn render(input: &ReportInput<'_>) -> String {
    let b = input.bundle;
    let mut h = String::with_capacity(256 * 1024);
    let first = &input.runs[0].record;
    let labels: Vec<String> =
        input.runs.iter().map(|r| run_label(r.role, r.record, input.revisions)).collect();
    let title = match b.bundle_kind {
        BundleKind::Comparison if input.runs.len() == 2 => {
            format!("{} - {} compared with {}", first.manifest.plan.title, labels[0], labels[1])
        }
        _ => format!("{} - {}", first.manifest.plan.title, labels[0]),
    };

    let _ = writeln!(
        h,
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <title>{}</title>
<style>{CSS}</style>
</head>
<body>
<main>",
        esc(&title)
    );
    let _ = writeln!(h, "<h1>{}</h1>", esc(&title));
    let _ = writeln!(h, "<div class=\"banner\" role=\"note\"><strong>{}</strong></div>", esc(INDICATIVE_LABEL));
    let _ = writeln!(
        h,
        "<p class=\"muted\">Offline report for the bundle of exercise <code>{}</code> ({}). Everything on this page is \
         read from files inside the bundle; it needs no network. This page records what was simulated; it does not \
         claim a reproduction. A result is called <em>reproduced</em> only after the bundle's runs have been re-run \
         and matched.</p>",
        esc(&b.exercise.id),
        esc(&b.exercise.title)
    );

    // ---- What this bundle proves -------------------------------------------------
    h.push_str("<h2 id=\"proves\">What this bundle proves</h2>\n");
    let fallback;
    let cmp: &Comparison = match input.comparison {
        Some(c) => c,
        None => {
            fallback = Comparison::new(input.runs[0].record, input.runs[0].record);
            &fallback
        }
    };
    let answers = demo_answers(cmp);
    let lines = answers.text_lines();
    let heading = |tag: &str| match tag {
        "(a)" => "Why was an inspection missed?",
        "(b)" => "What was recorded while the service was unavailable?",
        _ => "When did those observations reach the dashboard?",
    };
    for tag in ["(a)", "(b)", "(c)"] {
        if input.comparison.is_none() && tag == "(a)" {
            continue;
        }
        let _ = writeln!(h, "<div class=\"card\"><h3>{} {}</h3><ul>", tag, heading(tag));
        for line in lines.iter().filter(|l| l.starts_with(tag)) {
            let _ = writeln!(h, "<li>{}</li>", esc(line.trim_start_matches(tag).trim_start()));
        }
        h.push_str("</ul></div>\n");
    }

    // ---- Runs --------------------------------------------------------------------
    h.push_str("<h2 id=\"runs\">Runs</h2>\n<div class=\"scroll\"><table><thead><tr><th>Role</th><th>Scenario</th><th>Plan</th><th>Seed</th><th>Weather</th><th>Duration</th><th>Events</th><th>Event digest</th><th>Manifest hash</th></tr></thead><tbody>\n");
    for (r, label) in input.runs.iter().zip(&labels) {
        let m = &r.record.manifest;
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td>{}</td><td class=\"n\">{} ticks of {} ms</td><td class=\"n\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td></tr>",
            esc(r.role),
            esc(label),
            esc(&m.plan.title),
            m.plan.seed,
            m.plan.weather.key(),
            r.record.summary.final_tick,
            m.plan.tick_ms,
            r.record.summary.event_count,
            esc(short(&r.record.summary.event_digest)),
            esc(short(&r.record.summary.manifest_hash)),
        );
    }
    h.push_str("</tbody></table></div>\n");
    h.push_str("<h3>Vehicles</h3>\n<div class=\"scroll\"><table><thead><tr><th>Vehicle</th><th>Name</th><th>Profile</th><th>Profile hash</th><th>Task</th></tr></thead><tbody>\n");
    let mut shown_vehicle: BTreeSet<(String, String)> = BTreeSet::new();
    for r in &input.runs {
        for a in &r.record.manifest.plan.vehicles {
            if !shown_vehicle.insert((a.vehicle_id.to_string(), a.profile_hash.clone())) {
                continue;
            }
            let profile = r.record.manifest.profiles.get(&a.profile_hash);
            let pname = profile.map_or_else(|| a.profile_id.to_string(), |p| format!("{} ({})", p.display_name, p.profile_id));
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"mono\">{}</td><td>{}</td></tr>",
                esc(a.vehicle_id.as_str()),
                esc(&a.name),
                esc(&pname),
                esc(short(&a.profile_hash)),
                esc(a.task.key())
            );
        }
    }
    h.push_str("</tbody></table></div>\n");

    // ---- Metrics -----------------------------------------------------------------
    h.push_str("<h2 id=\"metrics\">Metrics</h2>\n");
    if let Some(c) = input.comparison {
        let _ = writeln!(
            h,
            "<p>Baseline: <strong>{}</strong>. Variant: <strong>{}</strong>. Delta = variant - baseline. Energy is in microjoules (uJ).</p>",
            esc(&labels[0]),
            esc(&labels[1])
        );
        h.push_str("<div class=\"scroll\"><table><thead><tr><th>Scope</th><th>Metric</th><th class=\"n\">Baseline</th><th class=\"n\">Variant</th><th class=\"n\">Delta</th></tr></thead><tbody>\n");
        for d in &c.deltas {
            let scope = d.vehicle.as_ref().map_or_else(|| "run".to_string(), ToString::to_string);
            let energy = d.metric == gor_analysis::DeltaMetric::EnergyUsedUj;
            let cell = |v: i64| if energy { format!("{v} ({})", wh(v)) } else { v.to_string() };
            let _ = writeln!(
                h,
                "<tr{}><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                if d.delta != 0 { " class=\"chg\"" } else { "" },
                esc(&scope),
                d.metric.key(),
                cell(d.baseline),
                cell(d.variant),
                signed(d.delta)
            );
        }
        h.push_str("</tbody></table></div>\n");
        h.push_str("<h3>Comparison summary</h3>\n<ul>\n");
        for line in c.summary_lines() {
            let _ = writeln!(h, "<li>{}</li>", esc(line.trim()));
        }
        h.push_str("</ul>\n");
    } else {
        let m = RunMetrics::from_record(input.runs[0].record);
        h.push_str("<div class=\"scroll\"><table><thead><tr><th>Scope</th><th>Inspections</th><th class=\"n\">Energy used</th><th class=\"n\">Observations captured</th><th class=\"n\">Delivered</th><th class=\"n\">Delayed</th><th class=\"n\">Overflow</th><th class=\"n\">Undelivered</th></tr></thead><tbody>\n");
        let row = |h: &mut String, scope: &str, insp: String, used: i64, o: &gor_analysis::ObservationCounts| {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                esc(scope),
                esc(&insp),
                wh(used),
                o.captured,
                o.delivered,
                o.delayed,
                o.overflow,
                o.undelivered
            );
        };
        row(&mut h, "run", m.inspections.label(), m.energy_used_uj, &m.observations);
        for v in &m.vehicles {
            row(&mut h, v.vehicle_id.as_str(), v.inspections.label(), v.energy_used_uj, &v.observations);
        }
        h.push_str("</tbody></table></div>\n");
    }

    // ---- Input differences -----------------------------------------------------
    if let Some(c) = input.comparison {
        h.push_str("<h2 id=\"inputs\">Comparison inputs</h2>\n");
        let _ = writeln!(
            h,
            "<p>{}</p>",
            if c.is_matched() {
                "Matched: every common input (profiles, schedule, seed, duration, weather, model) is locked and identical; only the scenario edit differs."
            } else {
                "Not matched: at least one common input differs besides the scenario edit."
            }
        );
        h.push_str("<div class=\"scroll\"><table><thead><tr><th>Input</th><th>Baseline</th><th>Variant</th><th>State</th></tr></thead><tbody>\n");
        for d in &c.inputs {
            let changed = d.kind == InputKind::Changed;
            let _ = writeln!(
                h,
                "<tr{}><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td>{}</td></tr>",
                if changed { " class=\"chg\"" } else { "" },
                esc(&d.field),
                esc(&d.baseline),
                esc(&d.variant),
                if changed { "changed" } else { "locked" }
            );
        }
        h.push_str("</tbody></table></div>\n");
    }

    // ---- Replay scrubber -----------------------------------------------------------
    let (view, layer) = collect_view(input);
    let total_ticks = input.runs.iter().map(|r| r.record.states.len()).min().unwrap_or(1);
    let step = total_ticks.div_ceil(MAX_FRAMES).max(1);
    let mut ticks: Vec<usize> = (0..total_ticks).step_by(step).collect();
    if ticks.last() != Some(&(total_ticks - 1)) {
        ticks.push(total_ticks - 1);
    }
    let marker_r = (view.width.max(view.height) / 150).max(40);
    h.push_str("<h2 id=\"replay\">Replay from the recorded states</h2>\n");
    let _ = writeln!(
        h,
        "<p class=\"muted\">Move the slider to any recorded tick{}. Routes are grey, closed road segments red, inspection stops black, \
         authored air paths dashed blue. Positions are the recorded vehicle positions.</p>",
        if step > 1 { format!(" (this run is long, so every {step}th tick is offered)") } else { String::new() }
    );
    h.push_str(
        "<div class=\"ctl\"><label for=\"scrub\">Tick</label><button type=\"button\" id=\"step-back\">&lt; step</button>\
         <input type=\"range\" id=\"scrub\" min=\"0\" max=\"0\" value=\"0\" style=\"flex:1;min-width:200px\">\
         <button type=\"button\" id=\"step-fwd\">step &gt;</button><strong id=\"tick-label\">tick 0</strong></div>\n<div class=\"panels\">\n",
    );
    for (ri, (run, label)) in input.runs.iter().zip(&labels).enumerate() {
        let _ = writeln!(
            h,
            "<div><h3>{} <span class=\"muted\">({})</span></h3>\n<svg viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"Plan view of {}\">",
            esc(label),
            esc(run.role),
            view.width,
            view.height,
            esc(label)
        );
        if !layer.route.is_empty() {
            let _ = writeln!(h, "<polyline class=\"route\" vector-effect=\"non-scaling-stroke\" points=\"{}\"/>", points(&layer.route));
        }
        for p in &layer.air {
            let _ = writeln!(h, "<polyline class=\"air\" vector-effect=\"non-scaling-stroke\" points=\"{}\"/>", points(p));
        }
        for (id, pts) in layer.closed.get(&ri).into_iter().flatten() {
            let _ = writeln!(
                h,
                "<polyline class=\"closed\" vector-effect=\"non-scaling-stroke\" points=\"{}\"><title>{} closed</title></polyline>",
                points(pts),
                esc(id)
            );
        }
        for (name, x, y) in &layer.stops {
            let _ = writeln!(
                h,
                "<circle class=\"stop\" cx=\"{x}\" cy=\"{y}\" r=\"{}\"><title>{}</title></circle>\n<text class=\"lbl\" x=\"{}\" y=\"{}\" font-size=\"{}\">{}</text>",
                marker_r / 2,
                esc(name),
                x + marker_r,
                y + marker_r * 2,
                marker_r * 5 / 3,
                esc(name)
            );
        }
        let first_state = &run.record.states[0];
        for (vi, v) in first_state.vehicles.iter().enumerate() {
            let (cx, cy) = (view.x(v.pos.x_mm), view.y(v.pos.y_mm));
            let _ = writeln!(
                h,
                "<circle id=\"mk-{ri}-{vi}\" class=\"v{}\" cx=\"{cx}\" cy=\"{cy}\" r=\"{marker_r}\"><title>{}</title></circle>\n\
                 <text id=\"tx-{ri}-{vi}\" class=\"lbl\" x=\"{}\" y=\"{}\" font-size=\"{}\">{}</text>",
                vi % 4,
                esc(&v.name),
                cx + marker_r,
                cy - marker_r,
                marker_r * 5 / 3,
                esc(v.id.as_str())
            );
        }
        h.push_str("</svg>\n");
        let _ = writeln!(h, "<p>Telemetry service: <strong id=\"svc-{ri}\">available</strong></p>");
        h.push_str("<table><thead><tr><th>Vehicle</th><th>Mode</th><th class=\"n\">Energy</th><th>Buffer</th><th>x, y (m)</th></tr></thead><tbody>\n");
        for (vi, v) in first_state.vehicles.iter().enumerate() {
            let _ = writeln!(
                h,
                "<tr id=\"rd-{ri}-{vi}\"><td>{}</td><td></td><td class=\"n\"></td><td></td><td></td></tr>",
                esc(v.id.as_str())
            );
        }
        h.push_str("</tbody></table></div>\n");
    }
    h.push_str("</div>\n");

    // ---- Observations --------------------------------------------------------------
    h.push_str("<h2 id=\"observations\">Observations</h2>\n<p class=\"muted\">Rows at the slider's tick (captured or delivered then) are highlighted. \"Disconnected\" means captured while the service was unavailable.</p>\n");
    h.push_str("<div class=\"scroll\"><table id=\"obs\"><thead><tr><th>Run</th><th>Observation</th><th>Vehicle</th><th class=\"n\">Capture tick</th><th class=\"n\">Delivery tick</th><th>Fate</th><th>Disconnected</th></tr></thead><tbody>\n");
    let mut omitted = 0usize;
    for r in &input.runs {
        let disconnected: BTreeSet<&str> = r
            .record
            .events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::ObservationQueued | EventKind::ObservationOverflow))
            .filter_map(|e| e.observation_id.as_ref().map(|o| o.as_str()))
            .collect();
        for (n, o) in r.record.observations.iter().enumerate() {
            if n >= MAX_ROWS {
                omitted += r.record.observations.len() - MAX_ROWS;
                break;
            }
            let (del, fate) = match o.fate {
                ObservationFate::Delivered { delivery_tick } if delivery_tick > o.capture_tick => {
                    (delivery_tick.to_string(), "delivered, delayed")
                }
                ObservationFate::Delivered { delivery_tick } => (delivery_tick.to_string(), "delivered immediately"),
                ObservationFate::Lost => (String::new(), "lost: buffer full"),
                ObservationFate::OnBoard => (String::new(), "undelivered: still on board"),
            };
            let _ = writeln!(
                h,
                "<tr data-cap=\"{}\" data-del=\"{}\"><td>{}</td><td class=\"mono\">{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td></tr>",
                o.capture_tick,
                del,
                esc(r.role),
                esc(o.id.as_str()),
                esc(o.vehicle.as_str()),
                o.capture_tick,
                if del.is_empty() { "-" } else { &del },
                fate,
                if disconnected.contains(o.id.as_str()) { "yes" } else { "no" }
            );
        }
    }
    h.push_str("</tbody></table></div>\n");
    if omitted > 0 {
        let _ = writeln!(h, "<p class=\"muted\">{omitted} further observations are in runs/*/observations.jsonl.</p>");
    }

    // ---- Events --------------------------------------------------------------------
    h.push_str("<h2 id=\"events\">Events</h2>\n<div class=\"ctl\"><label for=\"ev-filter\">Filter</label><input type=\"text\" id=\"ev-filter\" placeholder=\"vehicle, stop, segment, observation...\" style=\"flex:1;min-width:200px\"><span id=\"ev-count\" class=\"muted\"></span></div>\n<div class=\"ctl\" id=\"ev-kinds\">");
    let kinds: BTreeSet<&'static str> =
        input.runs.iter().flat_map(|r| r.record.events.iter().map(|e| e.kind.key())).collect();
    for k in &kinds {
        let _ = write!(h, "<label><input type=\"checkbox\" data-kind=\"{k}\" checked> {k}</label>");
    }
    h.push_str("</div>\n<div class=\"scroll\"><table id=\"ev\"><thead><tr><th>Run</th><th class=\"n\">Seq</th><th class=\"n\">Tick</th><th>Kind</th><th>Entity</th><th>Reason</th><th>Details</th></tr></thead><tbody>\n");
    let mut omitted_events = 0usize;
    for r in &input.runs {
        for (n, e) in r.record.events.iter().enumerate() {
            if n >= MAX_ROWS {
                omitted_events += r.record.events.len() - MAX_ROWS;
                break;
            }
            let _ = writeln!(
                h,
                "<tr data-kind=\"{}\" data-tick=\"{}\"><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"mono\">{}</td></tr>",
                e.kind.key(),
                e.tick,
                esc(r.role),
                e.seq,
                e.tick,
                e.kind.key(),
                esc(&e.entity),
                e.reason.key(),
                esc(&event_details(e))
            );
        }
    }
    h.push_str("</tbody></table></div>\n");
    if omitted_events > 0 {
        let _ = writeln!(h, "<p class=\"muted\">{omitted_events} further events are in runs/*/events.jsonl.</p>");
    }

    // ---- Integrity -------------------------------------------------------------------
    h.push_str("<h2 id=\"integrity\">Checksums and format</h2>\n");
    let _ = writeln!(
        h,
        "<div class=\"card\"><ul>\n<li>Bundle format version <strong>{}</strong>, kind <strong>{}</strong>.</li>\n\
         <li>Model <code>{}</code>; one tick = {} ms. Units: time in {}, distance in {} (micrometres), energy in {} (microjoules), lengths shown to the {}.</li>\n\
         <li>Built by <code>{}</code> ({}); the build ID is not part of any canonical digest.</li>\n\
         <li>Exercise <code>{}</code>, base hash <code>{}</code>.</li>\n\
         <li>{} exercise files are stored once each under <code>objects/</code> by SHA-256 ({} distinct objects), so the world can be rebuilt offline.</li>\n\
         <li>Every file is listed in <code>SHA256SUMS</code>; import checks all of them before showing anything. This page and <code>SHA256SUMS</code> are not in the table below.</li>\n</ul></div>",
        b.format_version,
        match b.bundle_kind {
            BundleKind::Run => "run",
            BundleKind::Comparison => "comparison",
        },
        esc(&b.model_version),
        b.tick_ms,
        esc(&b.units.time),
        esc(&b.units.distance),
        esc(&b.units.energy),
        esc(&b.units.length_precision),
        esc(&b.generated_by),
        esc(&b.engine_build_id),
        esc(&b.exercise.id),
        esc(&b.exercise.base_hash),
        b.assets.file_count,
        b.assets.object_count
    );
    h.push_str("<div class=\"scroll\"><table><thead><tr><th>File</th><th>SHA-256</th></tr></thead><tbody>\n");
    for (path, sha) in input.sums.iter().filter(|(p, _)| !p.starts_with("objects/")) {
        let _ = writeln!(h, "<tr><td class=\"mono\">{}</td><td class=\"mono\">{}</td></tr>", esc(path), esc(sha));
    }
    h.push_str("</tbody></table></div>\n");

    // ---- Embedded data and script ----------------------------------------------------------
    let runs_json: Vec<serde_json::Value> = input
        .runs
        .iter()
        .zip(&labels)
        .map(|(r, label)| {
            let vehicles: Vec<serde_json::Value> = r.record.manifest.vehicles.iter().map(|v| serde_json::json!({"id": v.vehicle_id.as_str()})).collect();
            let frames: Vec<serde_json::Value> = ticks
                .iter()
                .map(|&t| {
                    let s = &r.record.states[t];
                    serde_json::Value::Array(
                        s.vehicles
                            .iter()
                            .map(|v| {
                                serde_json::json!([
                                    view.x(v.pos.x_mm),
                                    view.y(v.pos.y_mm),
                                    mode_index(v.mode),
                                    v.energy_uj / 3_600_000,
                                    v.buffered,
                                    v.overflowed
                                ])
                            })
                            .collect(),
                    )
                })
                .collect();
            let service: Vec<serde_json::Value> =
                ticks.iter().map(|&t| serde_json::json!(u8::from(r.record.states[t].service_available))).collect();
            serde_json::json!({"role": r.role, "label": label, "vehicles": vehicles, "frames": frames, "service": service})
        })
        .collect();
    let data = serde_json::json!({
        "tick_ms": first.manifest.plan.tick_ms,
        "ticks": ticks,
        "minx": view.minx,
        "y0": view.y0,
        "lab": marker_r,
        "modes": MODES.iter().map(|m| m.label()).collect::<Vec<_>>(),
        "runs": runs_json,
    });
    let _ = writeln!(h, "<script type=\"application/json\" id=\"gor-data\">{}</script>", json_for_script(&data));
    let _ = writeln!(h, "<script>{SCRIPT}</script>\n</main>\n</body>\n</html>");
    h
}

fn event_details(e: &Event) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = &e.stop_id {
        parts.push(format!("stop={v}"));
    }
    if let Some(v) = &e.segment_id {
        parts.push(format!("segment={v}"));
    }
    if let Some(v) = &e.observation_id {
        parts.push(format!("observation={v}"));
    }
    if let Some(v) = e.capture_tick {
        parts.push(format!("capture_tick={v}"));
    }
    if let Some(v) = e.delivery_tick {
        parts.push(format!("delivery_tick={v}"));
    }
    if let Some(v) = &e.source_event_id {
        parts.push(format!("source={v}"));
    }
    if let Some(v) = e.progress_um {
        parts.push(format!("progress_um={v}"));
    }
    if let Some(v) = e.delay_ticks {
        parts.push(format!("delay_ticks={v}"));
    }
    parts.join(" ")
}

