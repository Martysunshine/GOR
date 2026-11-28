//! What the profile editor holds: every field as typed.

use crate::profile::{
    FieldError, OutageBehaviour, PROFILE_SCHEMA_VERSION, ProfileError, VehicleProfile, check_battery, check_buffer,
    check_cruise, check_display_name, check_draw, check_period, check_provenance, check_schema_version,
    motion_from_key,
};
use crate::rawjson::top_level_values;
use gor_core::ids::ProfileId;
use gor_core::snapshot::MotionKind;
use gor_core::units::{format_decimal, parse_decimal};
use serde_json::Value;
use std::collections::BTreeMap;

/// Label of a draft with at least one numeric characteristic left blank.
pub const UNKNOWN_LABEL: &str = "unknown";
/// Label of any other draft.
pub const DRAFT_LABEL: &str = "draft";

/// Every profile file field, in the brief's order.
const FIELDS: [&str; 12] = [
    "schema_version",
    "profile_id",
    "display_name",
    "motion",
    "cruise_m_per_s",
    "battery_wh",
    "active_draw_w",
    "idle_draw_w",
    "on_service_outage",
    "observation_period_ticks",
    "buffer_limit",
    "provenance",
];

/// How a field is written to and read from the profile file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Text,
    Integer,
    /// A decimal with up to three places (m/s, Wh, W).
    Milli,
}

fn kind_of(field: &str) -> FieldKind {
    match field {
        "schema_version" | "observation_period_ticks" | "buffer_limit" => FieldKind::Integer,
        "cruise_m_per_s" | "battery_wh" | "active_draw_w" | "idle_draw_w" => FieldKind::Milli,
        _ => FieldKind::Text,
    }
}

/// An editable profile. Every characteristic is the raw text the author typed
/// (numbers as typed, blank = unknown). Reading a draft never fails on field
/// content — only on JSON syntax — and unknown properties are kept in
/// [`extra`](Self::extra) so the editor can show them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub schema_version: String,
    pub profile_id: String,
    pub display_name: String,
    pub motion: String,
    pub cruise_m_per_s: String,
    pub battery_wh: String,
    pub active_draw_w: String,
    pub idle_draw_w: String,
    pub on_service_outage: String,
    pub observation_period_ticks: String,
    pub buffer_limit: String,
    pub provenance: String,
    /// Properties this schema does not know. Shown, never dropped; a draft
    /// with any of them does not validate.
    pub extra: BTreeMap<String, Value>,
}

impl ProfileDraft {
    /// A draft for a source whose characteristics are not known yet: every
    /// number blank, so it is labelled [`UNKNOWN_LABEL`].
    pub fn new_unknown(profile_id: impl Into<String>, display_name: impl Into<String>) -> Self {
        ProfileDraft {
            schema_version: PROFILE_SCHEMA_VERSION.to_string(),
            profile_id: profile_id.into(),
            display_name: display_name.into(),
            ..ProfileDraft::default()
        }
    }

    /// The draft of an existing profile, numbers written exactly.
    pub fn from_profile(p: &VehicleProfile) -> Self {
        ProfileDraft {
            schema_version: p.schema_version.to_string(),
            profile_id: p.profile_id.to_string(),
            display_name: p.display_name.clone(),
            motion: p.motion.key().to_string(),
            cruise_m_per_s: format_decimal(p.cruise_mm_per_s, 3, 0),
            battery_wh: format_decimal(p.battery_mwh, 3, 0),
            active_draw_w: format_decimal(p.active_draw_mw, 3, 0),
            idle_draw_w: format_decimal(p.idle_draw_mw, 3, 0),
            on_service_outage: p.on_service_outage.key().to_string(),
            observation_period_ticks: p.observation_period_ticks.to_string(),
            buffer_limit: p.buffer_limit.to_string(),
            provenance: p.provenance.clone(),
            extra: BTreeMap::new(),
        }
    }

    fn field(&self, name: &str) -> &str {
        match name {
            "schema_version" => &self.schema_version,
            "profile_id" => &self.profile_id,
            "display_name" => &self.display_name,
            "motion" => &self.motion,
            "cruise_m_per_s" => &self.cruise_m_per_s,
            "battery_wh" => &self.battery_wh,
            "active_draw_w" => &self.active_draw_w,
            "idle_draw_w" => &self.idle_draw_w,
            "on_service_outage" => &self.on_service_outage,
            "observation_period_ticks" => &self.observation_period_ticks,
            "buffer_limit" => &self.buffer_limit,
            "provenance" => &self.provenance,
            _ => unreachable!("not a profile field: {name}"),
        }
    }

    fn field_mut(&mut self, name: &str) -> &mut String {
        match name {
            "schema_version" => &mut self.schema_version,
            "profile_id" => &mut self.profile_id,
            "display_name" => &mut self.display_name,
            "motion" => &mut self.motion,
            "cruise_m_per_s" => &mut self.cruise_m_per_s,
            "battery_wh" => &mut self.battery_wh,
            "active_draw_w" => &mut self.active_draw_w,
            "idle_draw_w" => &mut self.idle_draw_w,
            "on_service_outage" => &mut self.on_service_outage,
            "observation_period_ticks" => &mut self.observation_period_ticks,
            "buffer_limit" => &mut self.buffer_limit,
            "provenance" => &mut self.provenance,
            _ => unreachable!("not a profile field: {name}"),
        }
    }

    /// True when any numeric characteristic is blank: a source with unknown
    /// characteristics. Such a draft is stored, labelled "unknown", and cannot run.
    pub fn is_unknown(&self) -> bool {
        [
            &self.cruise_m_per_s,
            &self.battery_wh,
            &self.active_draw_w,
            &self.idle_draw_w,
            &self.observation_period_ticks,
            &self.buffer_limit,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
    }

    /// [`UNKNOWN_LABEL`] or [`DRAFT_LABEL`].
    pub fn label(&self) -> &'static str {
        if self.is_unknown() { UNKNOWN_LABEL } else { DRAFT_LABEL }
    }

    /// Validate every field and return the profile, or **all** field errors
    /// (in file field order, then unsupported properties by name).
    pub fn validate(&self) -> Result<VehicleProfile, Vec<FieldError>> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: String| errors.push(FieldError::new(field, message));

        let schema_version = parse_int(&self.schema_version)
            .and_then(|v| check_schema_version(v).map(|()| v as u32))
            .map_err(|m| fail("schema_version", m))
            .ok();
        let profile_id = if self.profile_id.trim().is_empty() {
            fail("profile_id", "must not be empty".into());
            None
        } else {
            ProfileId::new(self.profile_id.trim()).map_err(|e| fail("profile_id", e.to_string())).ok()
        };
        let display_name = check_display_name(&self.display_name)
            .map(|()| self.display_name.clone())
            .map_err(|m| fail("display_name", m))
            .ok();
        let motion = parse_motion(&self.motion).map_err(|m| fail("motion", m)).ok();
        let cruise = parse_milli(&self.cruise_m_per_s).and_then(|v| check_cruise(v).map(|()| v));
        let cruise = cruise.map_err(|m| fail("cruise_m_per_s", m)).ok();
        let battery = parse_milli(&self.battery_wh).and_then(|v| check_battery(v).map(|()| v));
        let battery = battery.map_err(|m| fail("battery_wh", m)).ok();
        let active = parse_milli(&self.active_draw_w).and_then(|v| check_draw(v).map(|()| v));
        let active = active.map_err(|m| fail("active_draw_w", m)).ok();
        let idle = parse_milli(&self.idle_draw_w).and_then(|v| check_draw(v).map(|()| v));
        let idle = idle.map_err(|m| fail("idle_draw_w", m)).ok();
        let behaviour = parse_behaviour(&self.on_service_outage).map_err(|m| fail("on_service_outage", m)).ok();
        let period = parse_int(&self.observation_period_ticks).and_then(|v| check_period(v).map(|()| v as u32));
        let period = period.map_err(|m| fail("observation_period_ticks", m)).ok();
        let buffer = parse_int(&self.buffer_limit).and_then(|v| check_buffer(v).map(|()| v as u32));
        let buffer = buffer.map_err(|m| fail("buffer_limit", m)).ok();
        let provenance = check_provenance(&self.provenance)
            .map(|()| self.provenance.clone())
            .map_err(|m| fail("provenance", m))
            .ok();
        for key in self.extra.keys() {
            fail(
                key,
                format!(
                    "'{key}' is not a supported profile property: the simulation cannot evaluate it. \
                     A new behaviour needs an engine change (and a schema change), not just a profile."
                ),
            );
        }

        match (
            schema_version,
            profile_id,
            display_name,
            motion,
            cruise,
            battery,
            active,
            idle,
            behaviour,
            period,
            buffer,
            provenance,
        ) {
            (
                Some(schema_version),
                Some(profile_id),
                Some(display_name),
                Some(motion),
                Some(cruise_mm_per_s),
                Some(battery_mwh),
                Some(active_draw_mw),
                Some(idle_draw_mw),
                Some(on_service_outage),
                Some(observation_period_ticks),
                Some(buffer_limit),
                Some(provenance),
            ) if errors.is_empty() => Ok(VehicleProfile {
                schema_version,
                profile_id,
                display_name,
                motion,
                cruise_mm_per_s,
                battery_mwh,
                active_draw_mw,
                idle_draw_mw,
                on_service_outage,
                observation_period_ticks,
                buffer_limit,
                provenance,
            }),
            _ => Err(errors),
        }
    }

    /// The draft as a profile file: the brief's field order, two-space
    /// indentation, numbers that parse written as exact JSON numbers, blank
    /// numbers as `null`, anything else kept as the typed string, then the
    /// unknown properties by name. Ends with a newline.
    pub fn to_json_pretty(&self) -> String {
        let mut lines = Vec::with_capacity(FIELDS.len() + self.extra.len());
        for name in FIELDS {
            let raw = self.field(name);
            let value = match kind_of(name) {
                FieldKind::Text => json_string(raw),
                FieldKind::Integer => number_or_text(raw, 0),
                FieldKind::Milli => number_or_text(raw, 3),
            };
            lines.push(format!("  {}: {value}", json_string(name)));
        }
        for (key, value) in &self.extra {
            let pretty = serde_json::to_string_pretty(value).expect("a JSON value always serialises");
            lines.push(format!("  {}: {}", json_string(key), pretty.replace('\n', "\n  ")));
        }
        format!("{{\n{}\n}}\n", lines.join(",\n"))
    }

    /// Read a profile file into a draft. Fails only if the text is not a JSON
    /// object; field content is kept as typed (numbers by their source text).
    pub fn from_json(text: &str) -> Result<ProfileDraft, ProfileError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let value: Value = serde_json::from_str(text).map_err(|e| ProfileError::Syntax(e.to_string()))?;
        let Value::Object(mut map) = value else {
            return Err(ProfileError::Syntax("a profile must be a JSON object".into()));
        };
        let raw = top_level_values(text)
            .ok_or_else(|| ProfileError::Syntax("a profile must be a JSON object".into()))?;
        let mut draft = ProfileDraft::default();
        for name in FIELDS {
            let text = match map.remove(name) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s,
                // Numbers keep the exact spelling the author wrote.
                Some(Value::Number(n)) => raw.get(name).cloned().unwrap_or_else(|| n.to_string()),
                Some(other) => other.to_string(),
            };
            *draft.field_mut(name) = text;
        }
        draft.extra = map.into_iter().collect();
        Ok(draft)
    }
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).expect("a str always serialises")
}

fn number_or_text(raw: &str, decimals: u32) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "null".into();
    }
    match parse_decimal(t, decimals) {
        Ok(v) => format_decimal(v, decimals, 0),
        Err(_) => json_string(raw),
    }
}

fn blank_message() -> String {
    "is unknown (blank); enter a value before running".into()
}

/// Exact decimal with up to three places, scaled by 1000.
fn parse_milli(raw: &str) -> Result<i64, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(blank_message());
    }
    parse_decimal(t, 3).map_err(|e| format!("'{t}' is not accepted: {e}"))
}

/// Exact whole number.
fn parse_int(raw: &str) -> Result<i64, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(blank_message());
    }
    parse_decimal(t, 0).map_err(|e| format!("'{t}' is not a whole number: {e}"))
}

fn engine_change_note() -> &'static str {
    "The simulation cannot evaluate it: a new behaviour needs an engine change, not just a profile."
}

fn parse_motion(raw: &str) -> Result<MotionKind, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("must name a supported motion (aerial_waypoints or ground_road)".into());
    }
    motion_from_key(t).ok_or_else(|| {
        let supported: Vec<&str> = MotionKind::ALL.iter().map(|m| m.key()).collect();
        format!("'{t}' is not a supported motion (supported: {}). {}", supported.join(", "), engine_change_note())
    })
}

fn parse_behaviour(raw: &str) -> Result<OutageBehaviour, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("must name a supported outage behaviour (buffer_observations or pause_until_restored)".into());
    }
    OutageBehaviour::from_key(t).ok_or_else(|| {
        let supported: Vec<&str> = OutageBehaviour::ALL.iter().map(|b| b.key()).collect();
        format!(
            "'{t}' is not a supported outage behaviour (supported: {}). {}",
            supported.join(", "),
            engine_change_note()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BRIEF_SAMPLE_JSON, builtin_profiles};

    fn fields_of(errors: &[FieldError]) -> Vec<&str> {
        errors.iter().map(|e| e.field.as_str()).collect()
    }

    #[test]
    fn numbers_are_parsed_exactly_from_their_text() {
        let text = BRIEF_SAMPLE_JSON
            .replace("\"cruise_m_per_s\": 8", "\"cruise_m_per_s\": 7.333")
            .replace("\"battery_wh\": 120", "\"battery_wh\": 120.0005")
            .replace("\"active_draw_w\": 160", "\"active_draw_w\": 1.6e2")
            .replace("\"idle_draw_w\": 40", "\"idle_draw_w\": 40.10000");
        let draft = ProfileDraft::from_json(&text).unwrap();
        assert_eq!(draft.cruise_m_per_s, "7.333");
        assert_eq!(draft.battery_wh, "120.0005");
        assert_eq!(draft.active_draw_w, "1.6e2");
        assert_eq!(draft.idle_draw_w, "40.10000");
        let errors = draft.validate().unwrap_err();
        assert_eq!(fields_of(&errors), ["battery_wh", "active_draw_w"]);
        assert!(errors[0].message.contains("at most 3 decimal places"), "{}", errors[0].message);
        assert!(errors[1].message.contains("exponent"), "{}", errors[1].message);

        let mut ok = draft.clone();
        ok.battery_wh = "120.5".into();
        ok.active_draw_w = "160".into();
        let p = ok.validate().unwrap();
        assert_eq!(p.cruise_mm_per_s, 7_333);
        assert_eq!(p.battery_mwh, 120_500);
        assert_eq!(p.idle_draw_mw, 40_100);
    }

    #[test]
    fn negatives_zero_and_out_of_range_name_their_field() {
        let mut d = ProfileDraft::from_profile(&builtin_profiles()[0]);
        d.cruise_m_per_s = "-8".into();
        d.battery_wh = "0".into();
        d.active_draw_w = "100000.001".into();
        d.idle_draw_w = "abc".into();
        d.observation_period_ticks = "2.5".into();
        d.buffer_limit = "-1".into();
        let errors = d.validate().unwrap_err();
        assert_eq!(
            fields_of(&errors),
            ["cruise_m_per_s", "battery_wh", "active_draw_w", "idle_draw_w", "observation_period_ticks", "buffer_limit"]
        );
        d.cruise_m_per_s = "100.001".into();
        assert!(d.validate().unwrap_err()[0].message.contains("at most 100 m/s"));
    }

    #[test]
    fn unknown_draft_is_labelled_and_reports_every_blank_field() {
        let d = ProfileDraft::new_unknown("mystery-drone", "Mystery drone");
        assert!(d.is_unknown());
        assert_eq!(d.label(), UNKNOWN_LABEL);
        let errors = d.validate().unwrap_err();
        assert_eq!(
            fields_of(&errors),
            [
                "motion",
                "cruise_m_per_s",
                "battery_wh",
                "active_draw_w",
                "idle_draw_w",
                "on_service_outage",
                "observation_period_ticks",
                "buffer_limit",
                "provenance"
            ]
        );
        assert!(errors[1].message.contains("unknown"));
        // Blank numbers persist as null and come back blank.
        let back = ProfileDraft::from_json(&d.to_json_pretty()).unwrap();
        assert_eq!(back, d);
        assert!(d.to_json_pretty().contains("\"battery_wh\": null"));
        let known = ProfileDraft::from_profile(&builtin_profiles()[0]);
        assert!(!known.is_unknown());
        assert_eq!(known.label(), DRAFT_LABEL);
    }

    #[test]
    fn unsupported_behaviour_motion_and_extra_properties_are_shown_and_rejected() {
        let mut text = BRIEF_SAMPLE_JSON
            .replace("\"aerial_waypoints\"", "\"hover_drone\"")
            .replace("\"buffer_observations\"", "\"return_to_base\"");
        text = text.replace(
            "\"provenance\": \"fictional exercise values\"",
            "\"provenance\": \"fictional exercise values\",\n  \"max_altitude_m\": 120.5,\n  \"sensors\": {\"rgb\": true}",
        );
        let draft = ProfileDraft::from_json(&text).unwrap();
        assert_eq!(draft.motion, "hover_drone");
        assert_eq!(draft.extra.len(), 2);
        assert!(draft.extra.contains_key("max_altitude_m"));
        let errors = draft.validate().unwrap_err();
        assert_eq!(fields_of(&errors), ["motion", "on_service_outage", "max_altitude_m", "sensors"]);
        for e in &errors {
            assert!(e.message.contains("cannot evaluate"), "{e}");
            assert!(e.message.contains("engine change"), "{e}");
        }
        // Extras survive a save/load cycle so the editor keeps showing them.
        let again = ProfileDraft::from_json(&draft.to_json_pretty()).unwrap();
        assert_eq!(again.extra, draft.extra);
        assert_eq!(again.motion, "hover_drone");
    }

    #[test]
    fn typed_text_survives_a_round_trip() {
        let mut d = ProfileDraft::from_profile(&builtin_profiles()[1]);
        d.cruise_m_per_s = "6.0005".into(); // too precise: kept as typed
        d.battery_wh = "1e3".into(); // exponent: kept as typed
        d.idle_draw_w = "60.50".into(); // valid: normalised to 60.5
        let back = ProfileDraft::from_json(&d.to_json_pretty()).unwrap();
        assert_eq!(back.cruise_m_per_s, "6.0005");
        assert_eq!(back.battery_wh, "1e3");
        assert_eq!(back.idle_draw_w, "60.5");
    }

    #[test]
    fn syntax_errors_are_the_only_read_failures() {
        assert!(matches!(ProfileDraft::from_json("{"), Err(ProfileError::Syntax(_))));
        assert!(matches!(ProfileDraft::from_json("[1, 2]"), Err(ProfileError::Syntax(_))));
        let d = ProfileDraft::from_json("{\"display_name\": 5, \"battery_wh\": \"12\"}").unwrap();
        assert_eq!(d.display_name, "5");
        assert_eq!(d.battery_wh, "12");
        assert_eq!(d.schema_version, "");
        assert!(matches!(VehicleProfile::from_json("{}"), Err(ProfileError::Invalid(e)) if e.len() == 12));
        // A byte-order mark is tolerated.
        let bom = format!("\u{feff}{BRIEF_SAMPLE_JSON}");
        assert_eq!(VehicleProfile::from_json(&bom).unwrap(), builtin_profiles()[0]);
    }

    #[test]
    fn future_schema_and_bad_ids_are_field_errors() {
        let text = BRIEF_SAMPLE_JSON
            .replace("\"schema_version\": 1", "\"schema_version\": 2")
            .replace("ridge-camera-v1", "Ridge Camera");
        let errors = ProfileDraft::from_json(&text).unwrap().validate().unwrap_err();
        assert_eq!(fields_of(&errors), ["schema_version", "profile_id"]);
        assert!(errors[0].message.contains("not supported"));
    }
}
