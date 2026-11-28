//! The event log: every domain event with tick, kind, entity, reason, sequence number and details.
//!
//! The list can be narrowed by free text, by kind checkboxes and by entity, and by an
//! [`gor_analysis::EventFilter`] pushed from the metrics panel (a clicked metric shows exactly the
//! events it is made of). Clicking a row moves the replay cursor to the event's tick; rows at the
//! cursor are highlighted.

use super::RunAction;
use super::palette;
use super::run_view::RunView;
use super::table::{Column, RowStyle, table};
use crate::theme;
use egui::{Button, ComboBox, RichText, TextEdit, Ui};
use gor_analysis::EventFilter;
use gor_core::event::{Event, EventKind};
use std::collections::BTreeSet;

/// What narrows the log. View state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventLogState {
    /// Free text, matched case-insensitively against every column.
    pub text: String,
    /// Only these kinds (empty: every kind).
    pub kinds: BTreeSet<EventKind>,
    /// Only this entity.
    pub entity: Option<String>,
    /// The filter a clicked metric pushed, if any.
    pub pushed: Option<EventFilter>,
    /// What the pushed filter is evidence for.
    pub pushed_label: Option<String>,
}

impl EventLogState {
    /// Apply the filter part of an action (the screens already did; hosts may call it too).
    pub fn apply(&mut self, action: &RunAction) -> bool {
        match action {
            RunAction::Filter(f) => {
                self.pushed = Some(f.clone());
                true
            }
            RunAction::ClearFilter => {
                self.pushed = None;
                self.pushed_label = None;
                true
            }
            _ => false,
        }
    }
}

/// The details column: segment, stop, observation with its capture and delivery ticks, the
/// scheduled event that caused it, the delay an assumption added.
pub fn event_details(e: &Event) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = &e.segment_id {
        parts.push(format!("segment {s}"));
    }
    if let Some(s) = &e.stop_id {
        parts.push(format!("stop {s}"));
    }
    if let Some(o) = &e.observation_id {
        let mut text = format!("observation {o}");
        if let Some(c) = e.capture_tick {
            text += &format!(", captured {c}");
        }
        if let Some(d) = e.delivery_tick {
            text += &format!(", delivered {d}");
        }
        parts.push(text);
    }
    if let Some(s) = &e.source_event_id {
        parts.push(format!("from {s}"));
    }
    if let Some(d) = e.delay_ticks {
        parts.push(format!("+{d} ticks"));
    }
    parts.join("; ")
}

fn matches_text(e: &Event, needle: &str) -> bool {
    let hay = format!("{} {} {} {} {} {}", e.seq, e.tick, e.kind.key(), e.entity, e.reason.key(), event_details(e)).to_lowercase();
    needle.split_whitespace().all(|w| hay.contains(w))
}

/// The events that pass every filter, in log order.
pub fn filter_events<'a>(events: &'a [Event], state: &EventLogState) -> Vec<&'a Event> {
    let needle = state.text.trim().to_lowercase();
    events
        .iter()
        .filter(|e| state.pushed.as_ref().is_none_or(|f| f.matches(e)))
        .filter(|e| state.kinds.is_empty() || state.kinds.contains(&e.kind))
        .filter(|e| state.entity.as_ref().is_none_or(|x| *x == e.entity))
        .filter(|e| needle.is_empty() || matches_text(e, &needle))
        .collect()
}

/// Accessible name of the text filter.
pub const FILTER_TEXT_LABEL: &str = "Event filter text";

const COLUMNS: [Column; 6] = [
    Column { title: "Seq", width: 56.0 },
    Column { title: "Tick", width: 56.0 },
    Column { title: "Kind", width: 150.0 },
    Column { title: "Entity", width: 120.0 },
    Column { title: "Reason", width: 120.0 },
    Column { title: "Details", width: 420.0 },
];

/// The event log panel.
pub fn event_log_panel(ui: &mut Ui, run: &RunView<'_>, state: &mut EventLogState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    ui.heading("Event log");
    if state.pushed.is_some() {
        ui.horizontal(|ui| {
            let what = state.pushed_label.as_deref().unwrap_or("a clicked metric");
            ui.label(RichText::new(format!("Showing only the events behind {what}.")).color(theme::ACCENT));
            if ui.button("Show all events").clicked() {
                state.pushed = None;
                state.pushed_label = None;
                actions.push(RunAction::ClearFilter);
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Filter");
        ui.add(TextEdit::singleline(&mut state.text).hint_text("text in any column").desired_width(180.0))
            .accessible_name(FILTER_TEXT_LABEL);
        let mut entities: Vec<String> = run.events.iter().map(|e| e.entity.clone()).collect();
        entities.sort();
        entities.dedup();
        let shown = state.entity.clone().unwrap_or_else(|| "All entities".to_string());
        ComboBox::from_id_salt("gor.events.entity")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                if ui.selectable_label(state.entity.is_none(), "All entities").clicked() {
                    state.entity = None;
                }
                for e in &entities {
                    if ui.selectable_label(state.entity.as_ref() == Some(e), e.as_str()).clicked() {
                        state.entity = Some(e.clone());
                    }
                }
            })
            .response
            .accessible_name("Entity");
    });
    let kinds: BTreeSet<EventKind> = run.events.iter().map(|e| e.kind).collect();
    ui.horizontal_wrapped(|ui| {
        for k in kinds {
            let mut on = state.kinds.contains(&k);
            if ui.checkbox(&mut on, k.key()).accessible_name(format!("Kind {}", k.key())).changed() {
                if on {
                    state.kinds.insert(k);
                } else {
                    state.kinds.remove(&k);
                }
            }
        }
        if !state.kinds.is_empty() && ui.add(Button::new("All kinds").small()).clicked() {
            state.kinds.clear();
        }
    });
    let shown = filter_events(run.events, state);
    ui.label(RichText::new(format!("{} of {} events", shown.len(), run.events.len())).small().color(theme::TEXT_WEAK));
    let cursor = run.cursor();
    let out = table(
        ui,
        "gor.events.table",
        &COLUMNS,
        shown.len(),
        false,
        &|c| COLUMNS[c].title.to_string(),
        &|r| {
            if shown[r].tick == cursor { RowStyle { fill: Some(palette::ROW_AT_CURSOR), weak: false } } else { RowStyle::default() }
        },
        &|r, c| {
            let e = shown[r];
            match c {
                0 => format!("#{}", e.seq),
                1 => e.tick.to_string(),
                2 => e.kind.key().to_string(),
                3 => e.entity.clone(),
                4 => e.reason.key().to_string(),
                _ => event_details(e),
            }
        },
        &|r| format!("Event #{} at tick {}", shown[r].seq, shown[r].tick),
    );
    if let Some(r) = out.clicked_row {
        actions.push(RunAction::SeekTick(shown[r].tick));
    }
    actions
}
