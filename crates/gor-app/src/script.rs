//! The self-test script: a small line-based language (documented in `SELFTEST.md`) and the
//! runner that drives the real app with it.
//!
//! The runner works **through the app's own paths**:
//!
//! * `click-label` finds the widget in egui's accessibility tree and injects a real pointer
//!   move, press and release at its centre, so the real screen emits the real [`UiAction`];
//! * `select` and `set-view` apply the same `UiAction` a click would;
//! * `capture` asks the window for a screenshot of what is on screen;
//! * `expect-*` read the app's state or the labels the screens drew.
//!
//! Nothing pokes internal state to make a check pass.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{ColorImage, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use gor_core::snapshot::Selection;
use gor_ui::{UiAction, View3dStatus, ViewMode};

use crate::app_core::AppCore;
use crate::dump;
use crate::perf::Measure;

/// One accessible widget of the last frame (a button, a label, a text field ...).
#[derive(Clone, Debug, PartialEq)]
pub struct NodeInfo {
    /// The widget's AccessKit node (what a `ScrollIntoView` request names).
    pub id: egui::accesskit::NodeId,
    pub role: egui::accesskit::Role,
    pub label: Option<String>,
    pub value: Option<String>,
    /// Points, as egui lays them out.
    pub bounds: Option<Rect>,
    pub disabled: bool,
    pub clickable: bool,
}

impl NodeInfo {
    /// Whether the node's name or text is exactly `text`.
    pub fn is_named(&self, text: &str) -> bool {
        self.label.as_deref() == Some(text) || self.value.as_deref() == Some(text)
    }

    /// Whether the node's name or text contains `text` (same as [`NodeInfo::contains`], named for
    /// the script command).
    pub fn has_text(&self, text: &str) -> bool {
        self.contains(text)
    }

    /// Whether the node's name or text contains `text`.
    pub fn contains(&self, text: &str) -> bool {
        self.label.as_deref().is_some_and(|l| l.contains(text)) || self.value.as_deref().is_some_and(|v| v.contains(text))
    }
}

/// Read the nodes out of an accessibility tree update.
pub fn nodes_from_update(update: &egui::accesskit::TreeUpdate) -> Vec<NodeInfo> {
    update
        .nodes
        .iter()
        .map(|(id, node)| NodeInfo {
            id: *id,
            role: node.role(),
            label: node.label().map(str::to_owned),
            value: node.value().map(str::to_owned),
            bounds: node.bounds().map(|b| {
                Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32))
            }),
            disabled: node.is_disabled(),
            clickable: node.supports_action(egui::accesskit::Action::Click),
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The language
// ---------------------------------------------------------------------------------------------

/// What `expect-3d` checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect3d {
    /// A picture is showing.
    Ready,
    /// The 3D view says it is unavailable.
    Unavailable,
    /// The latest picture is of the current snapshot, and every vehicle's MuJoCo read-back is
    /// within 1 mm of it.
    Match,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Wait(f64),
    ClickLabel(String),
    Select(Option<Selection>),
    SetView(ViewMode),
    Capture(String),
    ExpectTick(u64),
    ExpectText(String),
    ExpectNoText(String),
    WaitText(String, f64),
    WaitTick(u64, f64),
    Wait3d(f64),
    Expect3d(Expect3d),
    DumpState(String),
    JumpKm(String),
    /// Set the 2D zoom in metres per point (the camera centre and the follow toggle are kept).
    Zoom(f64),
    /// Set the 3D orbit camera's distance (metres), elevation and azimuth (degrees), keeping what
    /// it looks at (view state only, like dragging and scrolling the 3D view).
    Orbit { distance_m: f64, elevation_deg: f64, azimuth_deg: f64 },
    /// Click the first widget whose name or text contains the text (a list entry whose label is
    /// long, such as a saved run).
    ClickLabelContains(String),
    /// Click a text field by its name, select what it holds and type the text.
    TypeLabel(String, String),
    /// Centre the 2D map on a point and click it with the pointer.
    ClickMap(MapTarget),
    /// Move the replay cursor of the run on screen to a tick (the replay scrubber's action).
    SeekTick(u64),
    /// Drag from a map target by (dx, dy) metres with the primary button (the Move tool).
    DragMap(MapTarget, f64, f64),
    /// Read a value of the `dump-state` JSON (`edit.dirty`, `run.finished`, ...). Equal, or (with
    /// `contains`) containing, the text; polled for up to 3 s.
    ExpectJson { path: String, value: String, contains: bool },
    /// Wait for a `dump-state` value (default 30 s).
    WaitJson { path: String, value: String, secs: f64 },
    Exit,
}

/// A point of the map a script clicks on, in exercise metres.
#[derive(Clone, Debug, PartialEq)]
pub enum MapTarget {
    Xy { x_m: f64, y_m: f64 },
    /// An object of the displayed world (and an offset in metres).
    Entity { id: String, dx_m: f64, dy_m: f64 },
    Landmark { id: String, dx_m: f64, dy_m: f64 },
    /// A distance along the first route, in km (and an offset in metres).
    Km { km: String, dx_m: f64, dy_m: f64 },
}

/// A line that cannot be understood.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {message}")]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

/// Split a line into words; `"quoted text"` is one word, `\"` and `\\` are escapes inside it,
/// and `#` outside quotes starts a comment.
fn tokens(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '#' {
            break;
        } else if c == '"' {
            chars.next();
            let mut word = String::new();
            loop {
                match chars.next() {
                    None => return Err("a quoted text is not closed".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(e @ ('"' | '\\')) => word.push(e),
                        Some(other) => {
                            word.push('\\');
                            word.push(other);
                        }
                        None => return Err("a quoted text is not closed".into()),
                    },
                    Some(other) => word.push(other),
                }
            }
            out.push(word);
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                word.push(c);
                chars.next();
            }
            out.push(word);
        }
    }
    Ok(out)
}

fn seconds(word: &str) -> Result<f64, String> {
    word.parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0 && *s <= 3600.0)
        .ok_or_else(|| format!("'{word}' is not a number of seconds (0 to 3600)"))
}

fn metres(word: &str) -> Result<f64, String> {
    word.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("'{word}' is not a number of metres"))
}

fn file_name(word: &str, ext: &str) -> Result<String, String> {
    let ok = !word.is_empty()
        && !word.contains(['/', '\\', ':'])
        && !word.starts_with('.')
        && word.to_ascii_lowercase().ends_with(ext);
    if ok { Ok(word.to_owned()) } else { Err(format!("'{word}' must be a plain file name ending in {ext} (it is written to --capture-dir)")) }
}

fn parse_line(words: &[String]) -> Result<Command, String> {
    let (name, args) = words.split_first().ok_or("empty line")?;
    let argc = |n: usize| -> Result<(), String> {
        if args.len() == n { Ok(()) } else { Err(format!("'{name}' takes {n} argument{}, found {}", if n == 1 { "" } else { "s" }, args.len())) }
    };
    let optional_secs = |default: f64| -> Result<f64, String> {
        match args.len() {
            0 => Ok(default),
            1 => seconds(&args[0]),
            _ => Err(format!("'{name}' takes at most one argument")),
        }
    };
    Ok(match name.as_str() {
        "wait" => {
            argc(1)?;
            Command::Wait(seconds(&args[0])?)
        }
        "click-label" => {
            argc(1)?;
            Command::ClickLabel(args[0].clone())
        }
        "select" => {
            argc(1)?;
            if args[0] == "none" {
                Command::Select(None)
            } else {
                Command::Select(Some(Selection::parse(&args[0]).ok_or_else(|| {
                    format!("'{}' is not a selection (use vehicle:ID, landmark:ID, entity:ID, stop:ID, segment:ID or none)", args[0])
                })?))
            }
        }
        "set-view" => {
            argc(1)?;
            Command::SetView(match args[0].as_str() {
                "2d" => ViewMode::TwoD,
                "3d" => ViewMode::ThreeD,
                "split" => ViewMode::Split,
                other => return Err(format!("'{other}' is not a view (2d, 3d or split)")),
            })
        }
        "capture" => {
            argc(1)?;
            Command::Capture(file_name(&args[0], ".png")?)
        }
        "expect-tick" => {
            argc(1)?;
            Command::ExpectTick(args[0].parse().map_err(|_| format!("'{}' is not a tick number", args[0]))?)
        }
        "expect-text" => {
            argc(1)?;
            Command::ExpectText(args[0].clone())
        }
        "expect-no-text" => {
            argc(1)?;
            Command::ExpectNoText(args[0].clone())
        }
        "wait-text" => {
            if args.is_empty() || args.len() > 2 {
                return Err("'wait-text' takes a text and an optional number of seconds".into());
            }
            Command::WaitText(args[0].clone(), if args.len() == 2 { seconds(&args[1])? } else { 10.0 })
        }
        "wait-tick" => {
            if args.is_empty() || args.len() > 2 {
                return Err("'wait-tick' takes a tick number and an optional number of seconds".into());
            }
            let tick = args[0].parse().map_err(|_| format!("'{}' is not a tick number", args[0]))?;
            Command::WaitTick(tick, if args.len() == 2 { seconds(&args[1])? } else { 30.0 })
        }
        "wait-3d" => Command::Wait3d(optional_secs(30.0)?),
        "expect-3d" => {
            argc(1)?;
            Command::Expect3d(match args[0].as_str() {
                "ready" => Expect3d::Ready,
                "unavailable" => Expect3d::Unavailable,
                "match" => Expect3d::Match,
                other => return Err(format!("'{other}' is not a 3D expectation (ready, unavailable or match)")),
            })
        }
        "dump-state" => {
            argc(1)?;
            Command::DumpState(file_name(&args[0], ".json")?)
        }
        "zoom" => {
            argc(1)?;
            Command::Zoom(metres(&args[0]).map(|v| v.clamp(0.005, 1_000.0))?)
        }
        "orbit" => {
            argc(3)?;
            let number = |w: &String| w.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("'{w}' is not a number"));
            Command::Orbit {
                distance_m: number(&args[0])?.clamp(2.0, 200_000.0),
                elevation_deg: number(&args[1])?.clamp(-89.0, 89.0),
                azimuth_deg: number(&args[2])?,
            }
        }
        "jump-km" => {
            argc(1)?;
            gor_ui::exercise_screen::parse_jump_km(&args[0]).map_err(|e| format!("'{}': {e}", args[0]))?;
            Command::JumpKm(args[0].clone())
        }
        "click-label-contains" => {
            argc(1)?;
            Command::ClickLabelContains(args[0].clone())
        }
        "type-label" => {
            argc(2)?;
            Command::TypeLabel(args[0].clone(), args[1].clone())
        }
        "click-map" => {
            argc(2)?;
            Command::ClickMap(MapTarget::Xy { x_m: metres(&args[0])?, y_m: metres(&args[1])? })
        }
        "click-map-entity" | "click-map-landmark" | "click-map-km" => {
            if args.is_empty() || args.len() == 2 || args.len() > 3 {
                return Err(format!("'{name}' takes an id and optionally an offset dx dy in metres"));
            }
            let (dx_m, dy_m) = if args.len() == 3 { (metres(&args[1])?, metres(&args[2])?) } else { (0.0, 0.0) };
            let id = args[0].clone();
            Command::ClickMap(match name.as_str() {
                "click-map-entity" => MapTarget::Entity { id, dx_m, dy_m },
                "click-map-landmark" => MapTarget::Landmark { id, dx_m, dy_m },
                _ => {
                    gor_ui::exercise_screen::parse_jump_km(&id).map_err(|e| format!("'{id}': {e}"))?;
                    MapTarget::Km { km: id, dx_m, dy_m }
                }
            })
        }
        "seek-tick" => {
            argc(1)?;
            Command::SeekTick(args[0].parse::<u64>().map_err(|_| format!("'{}' is not a tick", args[0]))?)
        }
        "drag-map-entity" | "drag-map-xy" => {
            argc(3)?;
            let target = if name == "drag-map-entity" {
                MapTarget::Entity { id: args[0].clone(), dx_m: 0.0, dy_m: 0.0 }
            } else {
                return Err("'drag-map-xy' is not supported; use drag-map-entity <id> <dx> <dy>".into());
            };
            Command::DragMap(target, metres(&args[1])?, metres(&args[2])?)
        }
        "expect-json" | "expect-json-has" => {
            argc(2)?;
            Command::ExpectJson { path: args[0].clone(), value: args[1].clone(), contains: name == "expect-json-has" }
        }
        "wait-json" => {
            if args.len() < 2 || args.len() > 3 {
                return Err("'wait-json' takes a path, a value and an optional number of seconds".into());
            }
            Command::WaitJson { path: args[0].clone(), value: args[1].clone(), secs: if args.len() == 3 { seconds(&args[2])? } else { 30.0 } }
        }
        "exit" => {
            argc(0)?;
            Command::Exit
        }
        other => return Err(format!("unknown command '{other}'")),
    })
}

/// Parse a whole script. Every bad line is reported with its line number.
pub fn parse_script(text: &str) -> Result<Vec<(usize, Command)>, Vec<ParseError>> {
    let mut commands = Vec::new();
    let mut errors = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        match tokens(line) {
            Err(message) => errors.push(ParseError { line: line_no, message }),
            Ok(words) if words.is_empty() => {}
            Ok(words) => match parse_line(&words) {
                Ok(cmd) => commands.push((line_no, cmd)),
                Err(message) => errors.push(ParseError { line: line_no, message }),
            },
        }
    }
    if errors.is_empty() { Ok(commands) } else { Err(errors) }
}

// ---------------------------------------------------------------------------------------------
// The runner
// ---------------------------------------------------------------------------------------------

/// What the runner needs from the egui shell.
pub trait ScriptHost {
    fn now(&self) -> Instant;
    fn core(&mut self) -> &mut AppCore;
    /// The accessible widgets of the last frame.
    fn nodes(&self) -> Vec<NodeInfo>;
    /// Queue a pointer event for the start of the next frame.
    fn inject(&mut self, event: Event);
    fn request_screenshot(&mut self);
    fn take_screenshot(&mut self) -> Option<Arc<ColorImage>>;
    /// Ask egui (through AccessKit) to scroll the widget into view, as a screen reader would.
    fn scroll_into_view(&mut self, node: egui::accesskit::NodeId);
}

/// Frames to let the screens settle after each command.
const SETTLE_FRAMES: u32 = 3;
/// How long a `click-label` waits for its widget to appear.
const CLICK_WAIT: Duration = Duration::from_secs(5);
/// How long an `expect-*` waits for the app to catch up before it fails.
const EXPECT_WAIT: Duration = Duration::from_secs(3);
/// How long a screenshot may take.
const SHOT_WAIT: Duration = Duration::from_secs(10);

enum Active {
    Wait { until: Instant },
    /// `contains`: the label only has to be part of the widget's name. `then_type`: type this text
    /// into the field once it has the focus.
    Click { label: String, contains: bool, since: Instant, stage: ClickStage, then_type: Option<(String, u32)> },
    /// Typing into the focused field: frames to wait first, then select all and type.
    Typing { label: String, text: String, tries: u32, wait: u32 },
    /// Check that the field now holds the text; if not, click it and type again.
    VerifyType { label: String, text: String, tries: u32, wait: u32 },
    /// Centre the map on the target, then click it.
    MapClick { target: MapTarget, since: Instant, wait: u32, placed: bool },
    MapDrag { target: MapTarget, dx: f64, dy: f64, since: Instant, wait: u32, placed: bool },
    /// A drag in progress: hover, press, move in steps, release.
    Drag { from: Pos2, to: Pos2, step: u32 },
    Shot { name: String, since: Instant, asked: bool },
    Poll { since: Instant, limit: Duration, check: Check, fail_text: String },
}

enum ClickStage {
    Locate,
    /// A `ScrollIntoView` request was sent; wait this many frames, then locate again.
    Scrolled(egui::accesskit::NodeId, u32),
    /// Pointer moved; wait this many frames so egui has hit-tested the widget, then press.
    Hover(Pos2, u32),
    Press(Pos2),
    /// Pressed; wait this many frames, then release.
    Held(Pos2, u32),
}

enum Check {
    Text(String),
    NoText(String),
    Tick(u64),
    TickAtLeast(u64),
    Settled3d,
    Expect3d(Expect3d),
    Json { path: String, value: String, contains: bool },
}

/// Runs a parsed script one step per frame.
pub struct ScriptRunner {
    steps: Vec<(usize, Command)>,
    next: usize,
    active: Option<(usize, Active)>,
    settle: u32,
    capture_dir: PathBuf,
    /// One line per failure: `script:LINE: reason`.
    pub failures: Vec<String>,
    pub finished: bool,
    /// The script asked to close the window.
    pub exit_requested: bool,
}

impl ScriptRunner {
    pub fn new(steps: Vec<(usize, Command)>, capture_dir: PathBuf) -> Self {
        Self { steps, next: 0, active: None, settle: 0, capture_dir, failures: Vec::new(), finished: false, exit_requested: false }
    }

    fn fail(&mut self, line: usize, reason: impl Into<String>) {
        let message = format!("script:{line}: {}", reason.into());
        eprintln!("[script] FAIL {message}");
        self.failures.push(message);
    }

    /// Advance by one frame. Returns `true` while there is more to do.
    pub fn step(&mut self, host: &mut dyn ScriptHost) -> bool {
        if self.finished {
            return false;
        }
        if self.settle > 0 {
            self.settle -= 1;
            return true;
        }
        if self.active.is_none() {
            let Some((line, cmd)) = self.steps.get(self.next).cloned() else {
                self.finished = true;
                self.exit_requested = true;
                return false;
            };
            self.next += 1;
            eprintln!("[script] line {line}: {cmd:?}");
            if let Some(active) = self.begin(line, cmd, host) {
                self.active = Some((line, active));
            } else {
                self.settle = SETTLE_FRAMES;
                return true;
            }
        }
        if let Some((line, active)) = self.active.take() {
            match self.poll(active, host) {
                Poll::Pending(active) => self.active = Some((line, active)),
                Poll::Done => self.settle = SETTLE_FRAMES,
                Poll::Failed(reason) => {
                    self.fail(line, reason);
                    self.settle = SETTLE_FRAMES;
                }
            }
        }
        true
    }

    /// Start a command. `None` means it completed at once.
    fn begin(&mut self, line: usize, cmd: Command, host: &mut dyn ScriptHost) -> Option<Active> {
        let now = host.now();
        let poll = |check, limit, fail_text: String| Some(Active::Poll { since: now, limit, check, fail_text });
        match cmd {
            Command::Wait(s) => Some(Active::Wait { until: now + Duration::from_secs_f64(s) }),
            Command::ClickLabel(label) => Some(Active::Click { label, contains: false, since: now, stage: ClickStage::Locate, then_type: None }),
            Command::ClickLabelContains(label) => Some(Active::Click { label, contains: true, since: now, stage: ClickStage::Locate, then_type: None }),
            Command::TypeLabel(label, text) => {
                Some(Active::Click { label, contains: false, since: now, stage: ClickStage::Locate, then_type: Some((text, 3)) })
            }
            Command::ClickMap(target) => Some(Active::MapClick { target, since: now, wait: 0, placed: false }),
            Command::SeekTick(t) => {
                host.core().apply_run_action(gor_ui::run_ui::RunAction::SeekTick(t));
                None
            }
            Command::DragMap(target, dx, dy) => Some(Active::MapDrag { target, dx, dy, since: now, wait: 0, placed: false }),
            Command::ExpectJson { path, value, contains } => {
                let fail_text = format!("{path} is not {}\"{value}\"", if contains { "containing " } else { "" });
                poll(Check::Json { path, value, contains }, EXPECT_WAIT, fail_text)
            }
            Command::WaitJson { path, value, secs } => {
                let fail_text = format!("{path} did not become \"{value}\"");
                poll(Check::Json { path, value, contains: false }, Duration::from_secs_f64(secs), fail_text)
            }
            Command::Select(selection) => {
                host.core().apply(UiAction::Select(selection), now);
                None
            }
            Command::SetView(mode) => {
                host.core().apply(UiAction::SetView(mode), now);
                None
            }
            Command::Capture(name) => Some(Active::Shot { name, since: now, asked: false }),
            Command::ExpectTick(n) => poll(Check::Tick(n), EXPECT_WAIT, format!("expected tick {n}")),
            Command::ExpectText(t) => poll(Check::Text(t.clone()), EXPECT_WAIT, format!("no text \"{t}\" is on screen")),
            Command::ExpectNoText(t) => poll(Check::NoText(t.clone()), EXPECT_WAIT, format!("the text \"{t}\" is on screen")),
            Command::WaitText(t, s) => poll(Check::Text(t.clone()), Duration::from_secs_f64(s), format!("no text \"{t}\" appeared")),
            Command::WaitTick(n, s) => poll(Check::TickAtLeast(n), Duration::from_secs_f64(s), format!("the run did not reach tick {n}")),
            Command::Wait3d(s) => poll(Check::Settled3d, Duration::from_secs_f64(s), "the 3D view did not settle".into()),
            Command::Expect3d(e) => poll(Check::Expect3d(e), EXPECT_WAIT, format!("the 3D view is not {e:?}")),
            Command::DumpState(name) => {
                let nodes = host.nodes();
                let json = dump::dump_state(host.core(), &nodes);
                let path = self.capture_dir.join(&name);
                if let Err(e) = write_text(&path, &serde_json::to_string_pretty(&json).unwrap_or_default()) {
                    self.fail(line, format!("cannot write {}: {e}", path.display()));
                } else {
                    eprintln!("[script] wrote {}", path.display());
                }
                None
            }
            Command::Zoom(m_per_pt) => {
                let core = host.core();
                let Some(s) = &mut core.session else {
                    self.fail(line, "zoom needs an open exercise");
                    return None;
                };
                s.view.camera.m_per_pt = m_per_pt;
                s.view.fit_pending = false;
                s.view.fit_settle_frames = 0;
                None
            }
            Command::Orbit { distance_m, elevation_deg, azimuth_deg } => {
                let core = host.core();
                let Some(s) = &mut core.session else {
                    self.fail(line, "orbit needs an open exercise");
                    return None;
                };
                s.view.orbit.distance_m = distance_m;
                s.view.orbit.elevation_deg = elevation_deg;
                s.view.orbit.azimuth_deg = azimuth_deg;
                None
            }
            Command::JumpKm(km) => {
                let core = host.core();
                let Some(s) = &mut core.session else {
                    self.fail(line, "jump-km needs an open exercise");
                    return None;
                };
                let um = gor_ui::exercise_screen::parse_jump_km(&km).unwrap_or(0);
                if let Some(route) = s.world.routes.values().next() {
                    s.view.jump_to_chainage(route, um);
                }
                core.perf.begin(Measure::JumpKm(km), now);
                None
            }
            Command::Exit => {
                self.finished = true;
                self.exit_requested = true;
                None
            }
        }
    }

    fn poll(&mut self, active: Active, host: &mut dyn ScriptHost) -> Poll {
        let now = host.now();
        match active {
            Active::Wait { until } => {
                if now >= until { Poll::Done } else { Poll::Pending(Active::Wait { until }) }
            }
            Active::Click { label, contains, since, stage, then_type } => match stage {
                ClickStage::Locate => {
                    let nodes = host.nodes();
                    let found = nodes
                        .iter()
                        .filter(|n| (if contains { n.contains(&label) } else { n.is_named(&label) }) && n.bounds.is_some())
                        // Typing wants the text field, not the label that carries the same name.
                        .filter(|n| then_type.is_none() || matches!(n.role, egui::accesskit::Role::TextInput | egui::accesskit::Role::MultilineTextInput))
                        .max_by_key(|n| (!matches!(n.role, egui::accesskit::Role::Label | egui::accesskit::Role::GenericContainer | egui::accesskit::Role::Unknown), n.clickable, !n.disabled));
                    match found {
                        Some(n) if n.disabled => Poll::Failed(format!("the widget \"{label}\" is disabled")),
                        Some(n) => {
                            eprintln!("[script] clicking {:?} role {:?} clickable {} at {:?} (of {} matches)", n.label.as_deref().or(n.value.as_deref()), n.role, n.clickable, n.bounds, nodes.iter().filter(|m| m.is_named(&label) || (contains && m.contains(&label))).count());
                            // Bring it into view first: it may be inside a scroll area, out of sight.
                            host.scroll_into_view(n.id);
                            Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Scrolled(n.id, 14), then_type })
                        }
                        None if now.saturating_duration_since(since) > CLICK_WAIT => {
                            Poll::Failed(format!("no widget labelled \"{label}\" appeared within {} s", CLICK_WAIT.as_secs()))
                        }
                        None => Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Locate, then_type }),
                    }
                }
                ClickStage::Scrolled(id, 0) => {
                    let nodes = host.nodes();
                    match nodes.iter().find(|n| n.id == id && n.bounds.is_some()) {
                        Some(n) if n.disabled => Poll::Failed(format!("the widget \"{label}\" is disabled")),
                        Some(n) => {
                            let centre = n.bounds.map_or(Pos2::ZERO, |b| b.center());
                            host.inject(Event::PointerMoved(centre));
                            Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Hover(centre, 2), then_type })
                        }
                        None => Poll::Failed(format!("the widget \"{label}\" disappeared while it was brought into view")),
                    }
                }
                ClickStage::Scrolled(id, n) => {
                    Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Scrolled(id, n - 1), then_type })
                }
                ClickStage::Hover(pos, 0) => Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Press(pos), then_type }),
                ClickStage::Hover(pos, n) => {
                    Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Hover(pos, n - 1), then_type })
                }
                ClickStage::Press(pos) => {
                    host.inject(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
                    Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Held(pos, 2), then_type })
                }
                ClickStage::Held(pos, 0) => {
                    host.inject(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
                    match then_type {
                        Some((text, tries)) => Poll::Pending(Active::Typing { label, text, tries, wait: 3 }),
                        None => Poll::Done,
                    }
                }
                ClickStage::Held(pos, n) => {
                    Poll::Pending(Active::Click { label, contains, since, stage: ClickStage::Held(pos, n - 1), then_type })
                }
            },
            Active::VerifyType { label, text, tries, wait } => {
                if wait > 0 {
                    return Poll::Pending(Active::VerifyType { label, text, tries, wait: wait - 1 });
                }
                let nodes = host.nodes();
                let held = nodes.iter().find(|n| n.label.as_deref() == Some(label.as_str()) && matches!(n.role, egui::accesskit::Role::TextInput | egui::accesskit::Role::MultilineTextInput)).and_then(|n| n.value.clone());
                if held.as_deref() == Some(text.as_str()) {
                    Poll::Done
                } else if tries > 1 {
                    eprintln!("[script] typing into {label:?} left {held:?}; trying again ({tries} left)");
                    Poll::Pending(Active::Click {
                        label,
                        contains: false,
                        since: now,
                        stage: ClickStage::Locate,
                        then_type: Some((text, tries - 1)),
                    })
                } else {
                    Poll::Failed(format!("typing \"{text}\" into \"{label}\" left {held:?}"))
                }
            }
            Active::Typing { label, text, tries, wait } => {
                if wait > 0 {
                    return Poll::Pending(Active::Typing { label, text, tries, wait: wait - 1 });
                }
                // Select everything in the focused field, then replace it.
                let key = |k: Key, pressed: bool, modifiers: Modifiers| Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
                host.inject(key(Key::A, true, Modifiers::COMMAND));
                host.inject(key(Key::A, false, Modifiers::COMMAND));
                if text.is_empty() {
                    host.inject(key(Key::Backspace, true, Modifiers::NONE));
                    host.inject(key(Key::Backspace, false, Modifiers::NONE));
                } else {
                    host.inject(Event::Text(text.clone()));
                }
                Poll::Pending(Active::VerifyType { label, text, tries, wait: 4 })
            }
            Active::MapClick { target, since, wait, placed } => {
                let core = host.core();
                let Some(s) = &mut core.session else { return Poll::Failed("click-map needs an open exercise".into()) };
                if !placed {
                    let Some((x_m, y_m)) = map_point(s.displayed_world(), &target) else {
                        return Poll::Failed(format!("{target:?} is not in the displayed world"));
                    };
                    s.view.fit_pending = false;
                    s.view.camera.centre_on(x_m, y_m);
                    if s.view.camera.m_per_pt > 1.0 {
                        s.view.camera.m_per_pt = 1.0;
                    }
                    return Poll::Pending(Active::MapClick { target, since, wait: 4, placed: true });
                }
                if wait > 0 {
                    return Poll::Pending(Active::MapClick { target, since, wait: wait - 1, placed });
                }
                let Some(rect) = s.view.canvas_rect else {
                    return if now.saturating_duration_since(since) > CLICK_WAIT {
                        Poll::Failed("the 2D map is not on screen".into())
                    } else {
                        Poll::Pending(Active::MapClick { target, since, wait: 0, placed })
                    };
                };
                let Some((x_m, y_m)) = map_point(s.displayed_world(), &target) else { return Poll::Failed("the target vanished".into()) };
                let pos = s.view.camera.to_screen(rect, x_m, y_m);
                if !rect.contains(pos) {
                    return Poll::Failed(format!("{target:?} is at {pos:?}, outside the map {rect:?}"));
                }
                host.inject(Event::PointerMoved(pos));
                Poll::Pending(Active::Click {
                    label: "(map)".into(),
                    contains: false,
                    since,
                    stage: ClickStage::Hover(pos, 2),
                    then_type: None,
                })
            }
            Active::MapDrag { target, dx, dy, since, wait, placed } => {
                let core = host.core();
                let Some(s) = &mut core.session else { return Poll::Failed("drag-map needs an open exercise".into()) };
                if !placed {
                    let Some((x_m, y_m)) = map_point(s.displayed_world(), &target) else {
                        return Poll::Failed(format!("{target:?} is not in the displayed world"));
                    };
                    s.view.fit_pending = false;
                    s.view.camera.centre_on(x_m, y_m);
                    if s.view.camera.m_per_pt > 1.0 {
                        s.view.camera.m_per_pt = 1.0;
                    }
                    return Poll::Pending(Active::MapDrag { target, dx, dy, since, wait: 4, placed: true });
                }
                if wait > 0 {
                    return Poll::Pending(Active::MapDrag { target, dx, dy, since, wait: wait - 1, placed });
                }
                let Some(rect) = s.view.canvas_rect else {
                    return if now.saturating_duration_since(since) > CLICK_WAIT {
                        Poll::Failed("the 2D map is not on screen".into())
                    } else {
                        Poll::Pending(Active::MapDrag { target, dx, dy, since, wait: 0, placed })
                    };
                };
                let Some((x_m, y_m)) = map_point(s.displayed_world(), &target) else { return Poll::Failed("the target vanished".into()) };
                let from = s.view.camera.to_screen(rect, x_m, y_m);
                let to = s.view.camera.to_screen(rect, x_m + dx, y_m + dy);
                if !rect.contains(from) || !rect.contains(to) {
                    return Poll::Failed(format!("drag {from:?} -> {to:?} leaves the map {rect:?}"));
                }
                host.inject(Event::PointerMoved(from));
                Poll::Pending(Active::Drag { from, to, step: 0 })
            }
            Active::Drag { from, to, step } => {
                const MOVES: u32 = 8;
                match step {
                    0..=2 => {}
                    3 => host.inject(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }),
                    4..=11 => {
                        let t = (step - 3) as f32 / MOVES as f32;
                        host.inject(Event::PointerMoved(from + (to - from) * t));
                    }
                    12 => {}
                    _ => {
                        host.inject(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
                        return Poll::Done;
                    }
                }
                Poll::Pending(Active::Drag { from, to, step: step + 1 })
            }
            Active::Shot { name, since, asked } => {
                if !asked {
                    host.request_screenshot();
                    return Poll::Pending(Active::Shot { name, since, asked: true });
                }
                match host.take_screenshot() {
                    Some(image) => {
                        let path = self.capture_dir.join(&name);
                        match save_png(&path, &image) {
                            Ok(()) => {
                                eprintln!("[script] saved {} ({}x{})", path.display(), image.size[0], image.size[1]);
                                Poll::Done
                            }
                            Err(e) => Poll::Failed(format!("cannot write {}: {e}", path.display())),
                        }
                    }
                    None if now.saturating_duration_since(since) > SHOT_WAIT => {
                        Poll::Failed("no screenshot arrived within 10 s (is the window visible?)".into())
                    }
                    None => Poll::Pending(Active::Shot { name, since, asked }),
                }
            }
            Active::Poll { since, limit, check, fail_text } => {
                let nodes = if matches!(check, Check::Text(_) | Check::NoText(_) | Check::Json { .. }) { host.nodes() } else { Vec::new() };
                let (ok, detail) = evaluate(&check, host.core(), &nodes);
                if ok {
                    Poll::Done
                } else if now.saturating_duration_since(since) > limit {
                    Poll::Failed(if detail.is_empty() { fail_text } else { format!("{fail_text} ({detail})") })
                } else {
                    Poll::Pending(Active::Poll { since, limit, check, fail_text })
                }
            }
        }
    }
}

enum Poll {
    Pending(Active),
    Done,
    Failed(String),
}

/// Whether a check holds right now, and a short note on what the app shows instead.
fn evaluate(check: &Check, core: &mut AppCore, nodes: &[NodeInfo]) -> (bool, String) {
    match check {
        Check::Text(t) => (nodes.iter().any(|n| n.contains(t)), String::new()),
        Check::NoText(t) => (!nodes.iter().any(|n| n.contains(t)), String::new()),
        Check::Tick(n) => {
            let tick = core.tick();
            (tick == Some(*n), format!("the run is at {}", tick.map_or("no run".to_owned(), |t| format!("tick {t}"))))
        }
        Check::TickAtLeast(n) => (core.tick().is_some_and(|t| t >= *n), format!("the run is at {:?}", core.tick())),
        Check::Json { path, value, contains } => {
            let json = dump::dump_state(core, nodes);
            match dump::json_text(&json, path) {
                Some(found) => ((if *contains { found.contains(value.as_str()) } else { found == *value }), format!("it is {}", clip(&found))),
                None => (false, format!("{path} is not in the state dump")),
            }
        }
        Check::Settled3d => {
            let Some(s) = &core.session else { return (false, "no exercise is open".into()) };
            if !s.view.mode.shows_3d() {
                return (false, "no 3D view is showing".into());
            }
            let p = &core.three_d.panel;
            match &p.status {
                View3dStatus::Unavailable { .. } => (true, String::new()),
                View3dStatus::Ready => {
                    let current = p.frame.as_ref().is_some_and(|f| Some(f.tick) == s.active_tick() && f.snapshot_digest == s.displayed_snapshot().digest());
                    (current && p.image.is_some(), "waiting for a picture of the current tick".into())
                }
                View3dStatus::Starting => (false, "the 3D worker is starting".into()),
            }
        }
        Check::Expect3d(e) => {
            let Some(s) = &core.session else { return (false, "no exercise is open".into()) };
            let p = &core.three_d.panel;
            match e {
                Expect3d::Unavailable => (matches!(p.status, View3dStatus::Unavailable { .. }), format!("status is {}", dump::status_name(&p.status))),
                Expect3d::Ready => (matches!(p.status, View3dStatus::Ready) && p.frame.is_some(), format!("status is {}", dump::status_name(&p.status))),
                Expect3d::Match => {
                    let m = dump::three_d_matches(s.displayed_snapshot(), p.frame.as_ref());
                    (m.matches, m.note)
                }
            }
        }
    }
}

/// The first 120 characters of a value, for a failure message.
fn clip(text: &str) -> String {
    let mut out: String = text.chars().take(120).collect();
    if text.chars().count() > 120 {
        out.push_str("...");
    }
    format!("\"{out}\"")
}

/// The map point (exercise metres) a script target names, in the displayed world.
fn map_point(world: &gor_core::world::World, target: &MapTarget) -> Option<(f64, f64)> {
    use gor_core::ids::{EntityId, LandmarkId};
    let mm = |x: i64, y: i64, dx: f64, dy: f64| (x as f64 / 1000.0 + dx, y as f64 / 1000.0 + dy);
    match target {
        MapTarget::Xy { x_m, y_m } => Some((*x_m, *y_m)),
        MapTarget::Entity { id, dx_m, dy_m } => {
            let p = world.entity_pos(&EntityId::new(id).ok()?)?;
            Some(mm(p.x_mm, p.y_mm, *dx_m, *dy_m))
        }
        MapTarget::Landmark { id, dx_m, dy_m } => {
            let p = world.landmark_pos(&LandmarkId::new(id).ok()?)?;
            Some(mm(p.x_mm, p.y_mm, *dx_m, *dy_m))
        }
        MapTarget::Km { km, dx_m, dy_m } => {
            let um = gor_ui::exercise_screen::parse_jump_km(km).ok()?;
            let p = world.routes.values().next()?.point_at(um);
            Some(mm(p.x_mm, p.y_mm, *dx_m, *dy_m))
        }
    }
}

/// Write `text` to `path`, creating the folder.
pub fn write_text(path: &Path, text: &str) -> std::io::Result<()> {
    crate::app_core::ensure_parent(path)?;
    std::fs::write(path, text)
}

/// Save a screenshot as an RGBA PNG.
pub fn save_png(path: &Path, image: &ColorImage) -> Result<(), String> {
    crate::app_core::ensure_parent(path).map_err(|e| e.to_string())?;
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.size[0] as u32, image.size[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(image.as_raw()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::{AppConfig, Screen};
    use crate::view3d::testing::{FakeClient, FakeLog};
    use crate::view3d::View3dClient;
    use std::sync::Mutex;

    #[test]
    fn the_first_milestone_script_parses() {
        let text = include_str!("../scripts/first_milestone.script");
        let steps = parse_script(text).expect("the shipped script is valid");
        assert!(steps.iter().any(|(_, c)| matches!(c, Command::ClickLabel(l) if l == "Open Ridge Road")));
        assert!(steps.iter().any(|(_, c)| matches!(c, Command::ExpectTick(1))));
        assert!(matches!(steps.last(), Some((_, Command::Exit))));
    }

    #[test]
    fn the_full_story_script_parses() {
        let steps = parse_script(include_str!("../scripts/full_story.script")).expect("the shipped script is valid");
        assert!(steps.iter().any(|(_, c)| matches!(c, Command::TypeLabel(l, t) if l == "Revision label" && t == "After storm")));
        assert!(steps.iter().any(|(_, c)| matches!(c, Command::ClickMap(MapTarget::Km { km, .. }) if km == "41.5")));
        assert!(steps.iter().any(|(_, c)| matches!(c, Command::ExpectJson { value, .. } if value == "Reproduced")));
        assert!(matches!(steps.last(), Some((_, Command::Exit))));
    }

    #[test]
    fn every_command_parses() {
        let text = r#"
# a comment
wait 1.5
click-label "Open the regional atlas"   # trailing comment
select vehicle:drone-1
select none
set-view split
capture atlas.png
expect-tick 1
expect-text "x 29647.192 m"
expect-no-text "Paused"
wait-text "Tick 1 / 900"
wait-text "Tick 1 / 900" 5
wait-tick 10 20
wait-3d
wait-3d 12
expect-3d match
dump-state state.json
jump-km 41.5
orbit 900 -40 90
exit
"#;
        let steps = parse_script(text).unwrap();
        assert_eq!(steps.len(), 19);
        assert_eq!(steps[17].1, Command::Orbit { distance_m: 900.0, elevation_deg: -40.0, azimuth_deg: 90.0 });
        assert_eq!(steps[0], (3, Command::Wait(1.5)));
        assert_eq!(steps[1], (4, Command::ClickLabel("Open the regional atlas".into())));
        assert_eq!(steps[2].1, Command::Select(Selection::parse("vehicle:drone-1")));
        assert_eq!(steps[3].1, Command::Select(None));
        assert_eq!(steps[4].1, Command::SetView(ViewMode::Split));
        assert_eq!(steps[9].1, Command::WaitText("Tick 1 / 900".into(), 10.0));
        assert_eq!(steps[12].1, Command::Wait3d(30.0));
        assert_eq!(steps[14].1, Command::Expect3d(Expect3d::Match));
        assert_eq!(steps[16].1, Command::JumpKm("41.5".into()));
    }

    #[test]
    fn bad_lines_are_reported_with_their_line_numbers() {
        let text = "wait 1\nclick-label\nfrobnicate now\nselect nonsense\nset-view sideways\ncapture ../evil.png\nexpect-tick one\nclick-label \"open\nwait -3\njump-km 1.2345\n";
        let errors = parse_script(text).unwrap_err();
        let lines: Vec<usize> = errors.iter().map(|e| e.line).collect();
        assert_eq!(lines, vec![2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert!(errors[0].message.contains("takes 1 argument"), "{errors:?}");
        assert!(errors[1].message.contains("unknown command 'frobnicate'"));
        assert!(errors[3].message.contains("not a view"));
        assert!(errors[4].message.contains("plain file name"));
        assert!(errors[6].message.contains("not closed"));
        assert_eq!(errors[0].to_string(), format!("line 2: {}", errors[0].message));
    }

    struct FakeHost {
        core: AppCore,
        nodes: Vec<NodeInfo>,
        injected: Vec<Event>,
        shot: Option<Arc<ColorImage>>,
        asked_shot: bool,
        clock: Instant,
    }

    impl FakeHost {
        fn new() -> Self {
            let log = Arc::new(Mutex::new(FakeLog::default()));
            let factory: crate::view3d::ClientFactory = Box::new(move || Box::new(FakeClient::new(log.clone())) as Box<dyn View3dClient>);
            Self { core: AppCore::new(AppConfig::default(), factory), nodes: Vec::new(), injected: Vec::new(), shot: None, asked_shot: false, clock: Instant::now() }
        }
        fn node(label: &str, x: f32) -> NodeInfo {
            NodeInfo {
                id: egui::accesskit::NodeId(x as u64),
                role: egui::accesskit::Role::Button,
                label: Some(label.to_owned()),
                value: None,
                bounds: Some(Rect::from_min_max(Pos2::new(x, 10.0), Pos2::new(x + 100.0, 30.0))),
                disabled: false,
                clickable: true,
            }
        }
    }

    impl ScriptHost for FakeHost {
        fn now(&self) -> Instant {
            self.clock
        }
        fn core(&mut self) -> &mut AppCore {
            &mut self.core
        }
        fn nodes(&self) -> Vec<NodeInfo> {
            self.nodes.clone()
        }
        fn inject(&mut self, event: Event) {
            self.injected.push(event);
        }
        fn request_screenshot(&mut self) {
            self.asked_shot = true;
            self.shot = Some(Arc::new(ColorImage::filled([4, 3], egui::Color32::RED)));
        }
        fn take_screenshot(&mut self) -> Option<Arc<ColorImage>> {
            self.shot.take()
        }
        fn scroll_into_view(&mut self, _node: egui::accesskit::NodeId) {}
    }

    fn run(text: &str, host: &mut FakeHost, dir: &Path) -> ScriptRunner {
        let mut runner = ScriptRunner::new(parse_script(text).unwrap(), dir.to_path_buf());
        for _ in 0..500 {
            host.clock += Duration::from_millis(20);
            if !runner.step(host) {
                break;
            }
        }
        runner
    }

    #[test]
    fn click_label_injects_a_real_pointer_click_at_the_widget_centre() {
        let tmp = tempfile::tempdir().unwrap();
        let mut host = FakeHost::new();
        host.nodes = vec![FakeHost::node("Other", 0.0), FakeHost::node("Open the regional atlas", 200.0)];
        let runner = run("click-label \"Open the regional atlas\"\nexit\n", &mut host, tmp.path());
        assert!(runner.failures.is_empty(), "{:?}", runner.failures);
        assert!(runner.exit_requested);
        let centre = Pos2::new(250.0, 20.0);
        assert!(matches!(host.injected.as_slice(), [
            Event::PointerMoved(a),
            Event::PointerButton { pos: b, pressed: true, .. },
            Event::PointerButton { pos: c, pressed: false, .. },
        ] if *a == centre && *b == centre && *c == centre), "{:?}", host.injected);
    }

    #[test]
    fn a_missing_or_disabled_widget_fails_with_the_line_number() {
        let tmp = tempfile::tempdir().unwrap();
        let mut host = FakeHost::new();
        let mut disabled = FakeHost::node("Step +1 tick", 0.0);
        disabled.disabled = true;
        host.nodes = vec![disabled];
        let runner = run("# one\nclick-label \"Step +1 tick\"\nclick-label \"Nope\"\nexit\n", &mut host, tmp.path());
        assert_eq!(runner.failures.len(), 2, "{:?}", runner.failures);
        assert!(runner.failures[0].starts_with("script:2:") && runner.failures[0].contains("disabled"), "{:?}", runner.failures);
        assert!(runner.failures[1].starts_with("script:3:") && runner.failures[1].contains("no widget labelled \"Nope\""));
        assert!(host.injected.is_empty(), "nothing was clicked");
    }

    #[test]
    fn select_step_expect_and_dump_go_through_the_app() {
        let tmp = tempfile::tempdir().unwrap();
        let mut host = FakeHost::new();
        host.core.apply(UiAction::OpenExercise(gor_core::ids::ExerciseId::new("ridge-road").unwrap()), host.clock);
        assert_eq!(host.core.screen, Screen::Exercise);
        let script = "select vehicle:drone-1\nexpect-tick 0\nexpect-tick 1\ndump-state s.json\ncapture a.png\nexit\n";
        let runner = run(script, &mut host, tmp.path());
        assert_eq!(runner.failures.len(), 1, "{:?}", runner.failures);
        assert!(runner.failures[0].starts_with("script:3: expected tick 1"), "{:?}", runner.failures);
        assert!(runner.failures[0].contains("the run is at tick 0"));
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(tmp.path().join("s.json")).unwrap()).unwrap();
        assert_eq!(json["tick"], 0);
        assert!(tmp.path().join("a.png").is_file());
        assert_eq!(
            host.core.session.as_ref().unwrap().view.selection.as_ref().map(Selection::key).as_deref(),
            Some("vehicle:drone-1")
        );
    }

    #[test]
    fn expect_text_waits_for_the_screen_then_fails_if_it_never_shows() {
        let tmp = tempfile::tempdir().unwrap();
        let mut host = FakeHost::new();
        host.nodes = vec![NodeInfo { id: egui::accesskit::NodeId(0), role: egui::accesskit::Role::Label, label: None, value: Some("x 29647.192 m".into()), bounds: None, disabled: false, clickable: false }];
        let runner = run("expect-text \"x 29647.192 m\"\nexpect-text \"x 1.000 m\"\nexpect-no-text \"x 1.000 m\"\nexit\n", &mut host, tmp.path());
        assert_eq!(runner.failures.len(), 1, "{:?}", runner.failures);
        assert!(runner.failures[0].starts_with("script:2:") && runner.failures[0].contains("x 1.000 m"));
    }
}
