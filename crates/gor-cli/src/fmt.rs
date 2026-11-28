//! Small text helpers shared by the command printers.

use gor_core::event::Event;
use gor_core::units::um_as_km;

/// The first 12 characters of a hash.
pub fn short(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

/// `41.500 km`.
pub fn km(um: i64) -> String {
    format!("{} km", um_as_km(um))
}

/// One event as one line: `#seq t=tick kind entity reason key=value ...`.
/// Optional fields appear in a fixed order.
pub fn event_line(e: &Event) -> String {
    let mut line = format!("#{} t={} {} {} {}", e.seq, e.tick, e.kind.key(), e.entity, e.reason.key());
    let mut field = |name: &str, value: Option<String>| {
        if let Some(v) = value {
            line.push_str(&format!(" {name}={v}"));
        }
    };
    field("segment", e.segment_id.as_ref().map(ToString::to_string));
    field("stop", e.stop_id.as_ref().map(ToString::to_string));
    field("obs", e.observation_id.as_ref().map(ToString::to_string));
    field("captured", e.capture_tick.map(|v| v.to_string()));
    field("delivered", e.delivery_tick.map(|v| v.to_string()));
    field("source", e.source_event_id.as_ref().map(ToString::to_string));
    field("progress_um", e.progress_um.map(|v| v.to_string()));
    field("energy_uj", e.energy_uj.map(|v| v.to_string()));
    field("delay_ticks", e.delay_ticks.map(|v| v.to_string()));
    line
}
