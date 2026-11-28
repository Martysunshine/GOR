//! The validated, integer fixed-point vehicle profile.

use crate::draft::ProfileDraft;
use gor_core::canon::digest_of;
use gor_core::ids::ProfileId;
use gor_core::snapshot::{MotionKind, VehicleMode};
use gor_core::units::{step_distance_um, step_energy_uj};
use serde::{Deserialize, Serialize};

/// Profile schema versions this build reads and writes.
pub const PROFILE_SCHEMA_VERSION: u32 = 1;
/// Fastest accepted cruise speed: 100 m/s.
pub const MAX_CRUISE_MM_PER_S: i64 = 100_000;
/// Largest accepted usable battery capacity: 100 kWh.
pub const MAX_BATTERY_MWH: i64 = 100_000_000;
/// Largest accepted draw: 100 kW.
pub const MAX_DRAW_MW: i64 = 100_000_000;
/// Longest accepted observation period.
pub const MAX_OBSERVATION_PERIOD_TICKS: u32 = 3_600;
/// Largest accepted on-board buffer.
pub const MAX_BUFFER_LIMIT: u32 = 10_000;
/// Longest accepted display name, in characters.
pub const MAX_DISPLAY_NAME_CHARS: usize = 80;
/// Microjoules per milliwatt-hour (3.6 J).
pub const UJ_PER_MWH: i64 = 3_600_000;

/// What a vehicle does while the telemetry service is unavailable.
/// Each is an explicit engine behaviour; a new one needs an engine change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutageBehaviour {
    /// Keep working; hold observations on board until the buffer is full.
    BufferObservations,
    /// Hold position (no motion, no dwell progress, no observations) until restored.
    PauseUntilRestored,
}

impl OutageBehaviour {
    pub const ALL: [OutageBehaviour; 2] = [OutageBehaviour::BufferObservations, OutageBehaviour::PauseUntilRestored];

    /// The serialised name.
    pub fn key(self) -> &'static str {
        match self {
            OutageBehaviour::BufferObservations => "buffer_observations",
            OutageBehaviour::PauseUntilRestored => "pause_until_restored",
        }
    }
    /// Human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            OutageBehaviour::BufferObservations => "Buffer observations",
            OutageBehaviour::PauseUntilRestored => "Pause until restored",
        }
    }
    /// Parse the serialised name.
    pub fn from_key(key: &str) -> Option<OutageBehaviour> {
        Self::ALL.into_iter().find(|b| b.key() == key)
    }
}

/// Parse a motion key such as `"aerial_waypoints"`.
pub fn motion_from_key(key: &str) -> Option<MotionKind> {
    MotionKind::ALL.into_iter().find(|m| m.key() == key)
}

/// One field-level validation problem. `field` is the profile file's field
/// name (e.g. `"battery_wh"`) or the name of an unsupported property.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, thiserror::Error)]
#[error("{field}: {message}")]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

impl FieldError {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

/// Why profile text could not become a profile.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    /// The text is not a JSON object.
    #[error("profile is not readable JSON: {0}")]
    Syntax(String),
    /// The JSON was read but fields are invalid; every problem is listed.
    #[error("profile is invalid: {}", join_errors(.0))]
    Invalid(Vec<FieldError>),
}

fn join_errors(errors: &[FieldError]) -> String {
    errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

/// A validated vehicle profile in integer fixed-point units.
///
/// The serde form (used inside run manifests and for the content hash) is
/// this integer form. The human-edited file form is
/// [`to_json_pretty`](Self::to_json_pretty) / [`from_json`](Self::from_json).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VehicleProfile {
    pub schema_version: u32,
    pub profile_id: ProfileId,
    pub display_name: String,
    pub motion: MotionKind,
    pub cruise_mm_per_s: i64,
    /// Usable battery capacity.
    pub battery_mwh: i64,
    /// Draw while moving or inspecting.
    pub active_draw_mw: i64,
    /// Draw while waiting, blocked, paused or finished.
    pub idle_draw_mw: i64,
    pub on_service_outage: OutageBehaviour,
    pub observation_period_ticks: u32,
    pub buffer_limit: u32,
    pub provenance: String,
}

impl VehicleProfile {
    /// Usable capacity in microjoules (1 mWh = 3.6 J).
    pub fn capacity_uj(&self) -> i64 {
        self.battery_mwh.checked_mul(UJ_PER_MWH).expect("battery capacity overflows i64 microjoules")
    }

    /// Distance covered in one tick of `tick_ms` while moving. Exact.
    pub fn step_um(&self, tick_ms: u32) -> i64 {
        step_distance_um(self.cruise_mm_per_s, tick_ms)
    }

    /// Power drawn in `mode`: active while moving or inspecting, idle while
    /// waiting, blocked, paused or finished, nothing when exhausted.
    pub fn draw_mw(&self, mode: VehicleMode) -> i64 {
        match mode {
            VehicleMode::Moving | VehicleMode::Inspecting => self.active_draw_mw,
            VehicleMode::Waiting | VehicleMode::Blocked | VehicleMode::PausedOutage | VehicleMode::Finished => {
                self.idle_draw_mw
            }
            VehicleMode::Exhausted => 0,
        }
    }

    /// Energy drawn in one tick of `tick_ms` in `mode`. Exact.
    pub fn draw_uj(&self, mode: VehicleMode, tick_ms: u32) -> i64 {
        step_energy_uj(self.draw_mw(mode), tick_ms)
    }

    /// SHA-256 of the canonical integer form. This is the version identity.
    pub fn content_hash(&self) -> String {
        digest_of(self).expect("a profile is integer-only")
    }

    /// Check every field; returns all problems, in file field order.
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();
        let mut push = |field: &str, r: Result<(), String>| {
            if let Err(message) = r {
                errors.push(FieldError::new(field, message));
            }
        };
        push("schema_version", check_schema_version(i64::from(self.schema_version)));
        push("display_name", check_display_name(&self.display_name));
        push("cruise_m_per_s", check_cruise(self.cruise_mm_per_s));
        push("battery_wh", check_battery(self.battery_mwh));
        push("active_draw_w", check_draw(self.active_draw_mw));
        push("idle_draw_w", check_draw(self.idle_draw_mw));
        push("observation_period_ticks", check_period(i64::from(self.observation_period_ticks)));
        push("buffer_limit", check_buffer(i64::from(self.buffer_limit)));
        push("provenance", check_provenance(&self.provenance));
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    /// A copy under a new ID and name: the start of an author-created variant.
    /// It has a different content hash, so it is a different version.
    pub fn duplicate(&self, new_id: ProfileId, new_name: impl Into<String>) -> VehicleProfile {
        VehicleProfile { profile_id: new_id, display_name: new_name.into(), ..self.clone() }
    }

    /// The profile file (brief 03 JSON), pretty-printed in the brief's field
    /// order, numbers written exactly. Ends with a newline.
    pub fn to_json_pretty(&self) -> String {
        ProfileDraft::from_profile(self).to_json_pretty()
    }

    /// Read a profile file strictly: every field present and valid, no
    /// unknown properties, numbers converted exactly from their text.
    pub fn from_json(text: &str) -> Result<VehicleProfile, ProfileError> {
        ProfileDraft::from_json(text)?.validate().map_err(ProfileError::Invalid)
    }
}

// ---------------------------------------------------------------------------
// Range checks shared by the integer form and the draft.
// ---------------------------------------------------------------------------

pub(crate) fn check_schema_version(v: i64) -> Result<(), String> {
    if v == i64::from(PROFILE_SCHEMA_VERSION) {
        Ok(())
    } else {
        Err(format!(
            "schema version {v} is not supported by this build (it reads version {PROFILE_SCHEMA_VERSION})"
        ))
    }
}

pub(crate) fn check_display_name(s: &str) -> Result<(), String> {
    let chars = s.chars().count();
    if s.trim().is_empty() {
        Err("must not be empty".into())
    } else if chars > MAX_DISPLAY_NAME_CHARS {
        Err(format!("is {chars} characters long; at most {MAX_DISPLAY_NAME_CHARS} are allowed"))
    } else {
        Ok(())
    }
}

pub(crate) fn check_cruise(mm_per_s: i64) -> Result<(), String> {
    if mm_per_s <= 0 {
        Err("cruise speed must be greater than 0 m/s".into())
    } else if mm_per_s > MAX_CRUISE_MM_PER_S {
        Err("cruise speed must be at most 100 m/s".into())
    } else {
        Ok(())
    }
}

pub(crate) fn check_battery(mwh: i64) -> Result<(), String> {
    if mwh <= 0 {
        Err("usable battery capacity must be greater than 0 Wh".into())
    } else if mwh > MAX_BATTERY_MWH {
        Err("usable battery capacity must be at most 100000 Wh (100 kWh)".into())
    } else {
        Ok(())
    }
}

pub(crate) fn check_draw(mw: i64) -> Result<(), String> {
    if mw <= 0 {
        Err("draw must be greater than 0 W".into())
    } else if mw > MAX_DRAW_MW {
        Err("draw must be at most 100000 W (100 kW)".into())
    } else {
        Ok(())
    }
}

pub(crate) fn check_period(ticks: i64) -> Result<(), String> {
    if (1..=i64::from(MAX_OBSERVATION_PERIOD_TICKS)).contains(&ticks) {
        Ok(())
    } else {
        Err(format!("must be a whole number of ticks from 1 to {MAX_OBSERVATION_PERIOD_TICKS}"))
    }
}

pub(crate) fn check_buffer(n: i64) -> Result<(), String> {
    if (0..=i64::from(MAX_BUFFER_LIMIT)).contains(&n) {
        Ok(())
    } else {
        Err(format!("must be a whole number from 0 to {MAX_BUFFER_LIMIT}"))
    }
}

pub(crate) fn check_provenance(s: &str) -> Result<(), String> {
    if s.trim().is_empty() {
        Err("must say where the values come from (for example \"fictional exercise values\")".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_profiles;

    #[test]
    fn content_hash_is_the_version_identity() {
        let cam = builtin_profiles()[0].clone();
        let same = cam.clone();
        assert_eq!(cam.content_hash(), same.content_hash());
        assert_eq!(cam.content_hash().len(), 64);
        let mut faster = cam.clone();
        faster.cruise_mm_per_s += 1;
        assert_ne!(cam.content_hash(), faster.content_hash());
        let copy = cam.duplicate(ProfileId::new("ridge-camera-pause").unwrap(), "Ridge camera (pause)");
        assert_ne!(copy.content_hash(), cam.content_hash());
        assert_eq!(copy.cruise_mm_per_s, cam.cruise_mm_per_s);
        assert_eq!(copy.display_name, "Ridge camera (pause)");
    }

    #[test]
    fn integer_validation_names_each_field() {
        let mut p = builtin_profiles()[0].clone();
        p.schema_version = 2;
        p.display_name = " ".into();
        p.cruise_mm_per_s = 0;
        p.battery_mwh = MAX_BATTERY_MWH + 1;
        p.active_draw_mw = -1;
        p.idle_draw_mw = MAX_DRAW_MW + 1;
        p.observation_period_ticks = 0;
        p.buffer_limit = MAX_BUFFER_LIMIT + 1;
        p.provenance = String::new();
        let fields: Vec<String> = p.validate().unwrap_err().into_iter().map(|e| e.field).collect();
        assert_eq!(
            fields,
            [
                "schema_version",
                "display_name",
                "cruise_m_per_s",
                "battery_wh",
                "active_draw_w",
                "idle_draw_w",
                "observation_period_ticks",
                "buffer_limit",
                "provenance"
            ]
        );
    }

    #[test]
    fn bounds_are_inclusive() {
        let mut p = builtin_profiles()[0].clone();
        p.cruise_mm_per_s = MAX_CRUISE_MM_PER_S;
        p.battery_mwh = MAX_BATTERY_MWH;
        p.active_draw_mw = MAX_DRAW_MW;
        p.idle_draw_mw = 1;
        p.observation_period_ticks = MAX_OBSERVATION_PERIOD_TICKS;
        p.buffer_limit = 0;
        p.display_name = "x".repeat(MAX_DISPLAY_NAME_CHARS);
        p.validate().unwrap();
        p.display_name = "\u{e9}".repeat(MAX_DISPLAY_NAME_CHARS + 1);
        assert_eq!(p.validate().unwrap_err()[0].field, "display_name");
    }

    #[test]
    fn behaviour_and_motion_keys() {
        for b in OutageBehaviour::ALL {
            assert_eq!(OutageBehaviour::from_key(b.key()), Some(b));
            assert_eq!(serde_json::to_string(&b).unwrap(), format!("\"{}\"", b.key()));
        }
        for m in MotionKind::ALL {
            assert_eq!(motion_from_key(m.key()), Some(m));
        }
        assert_eq!(OutageBehaviour::from_key("hover"), None);
        assert_eq!(motion_from_key("hover"), None);
    }

    #[test]
    fn integer_form_rejects_unknown_fields() {
        let mut v = serde_json::to_value(&builtin_profiles()[0]).unwrap();
        v["max_altitude_m"] = 120.into();
        assert!(serde_json::from_value::<VehicleProfile>(v).is_err());
    }
}
