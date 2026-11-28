//! Vehicle profile schema, validation, drafts and content-hash versioning.
//!
//! * [`VehicleProfile`] is the validated, integer fixed-point form the engine
//!   uses. Its [`content_hash`](VehicleProfile::content_hash) — the SHA-256 of
//!   its canonical JSON — **is** the version identity: a run manifest records
//!   the hash, never "the latest version".
//! * The **file format** is the JSON of brief 03 (`cruise_m_per_s`,
//!   `battery_wh`, `active_draw_w`, `idle_draw_w` as decimal numbers with at
//!   most three decimals). Numbers are converted **exactly** from their source
//!   text; nothing is ever rounded on the way in.
//! * [`ProfileDraft`] is what the editor holds: every field as typed, unknown
//!   properties kept and shown, and [`ProfileDraft::validate`] returning every
//!   field error at once.
//! * [`ProfileRegistry`] numbers versions per profile ID in insertion order.
//!
//! No I/O happens here: callers pass and receive strings.

#![forbid(unsafe_code)]

mod draft;
mod profile;
mod rawjson;
mod registry;

pub use draft::{DRAFT_LABEL, ProfileDraft, UNKNOWN_LABEL};
pub use profile::{
    FieldError, MAX_BATTERY_MWH, MAX_BUFFER_LIMIT, MAX_CRUISE_MM_PER_S, MAX_DISPLAY_NAME_CHARS, MAX_DRAW_MW,
    MAX_OBSERVATION_PERIOD_TICKS, OutageBehaviour, PROFILE_SCHEMA_VERSION, ProfileError, UJ_PER_MWH, VehicleProfile,
    motion_from_key,
};
pub use registry::{ProfileRegistry, ProfileVersion, VersionRef};

use gor_core::ids::ProfileId;
use gor_core::snapshot::MotionKind;

/// Provenance text of the shipped fixture profiles.
pub const FICTIONAL_PROVENANCE: &str = "fictional exercise values";

/// The sample profile JSON of brief 03, byte for byte (plus a final newline).
/// [`VehicleProfile::to_json_pretty`] of the built-in `ridge-camera-v1`
/// reproduces it exactly.
pub const BRIEF_SAMPLE_JSON: &str = r#"{
  "schema_version": 1,
  "profile_id": "ridge-camera-v1",
  "display_name": "Ridge camera inspector",
  "motion": "aerial_waypoints",
  "cruise_m_per_s": 8,
  "battery_wh": 120,
  "active_draw_w": 160,
  "idle_draw_w": 40,
  "on_service_outage": "buffer_observations",
  "observation_period_ticks": 5,
  "buffer_limit": 20,
  "provenance": "fictional exercise values"
}
"#;

/// The two shipped profiles: the aerial camera inspector of brief 03 (exact
/// fixture values) and the wheeled maintenance rover.
pub fn builtin_profiles() -> Vec<VehicleProfile> {
    vec![
        VehicleProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            profile_id: ProfileId::new("ridge-camera-v1").expect("valid id"),
            display_name: "Ridge camera inspector".into(),
            motion: MotionKind::AerialWaypoints,
            cruise_mm_per_s: 8_000,
            battery_mwh: 120_000,
            active_draw_mw: 160_000,
            idle_draw_mw: 40_000,
            on_service_outage: OutageBehaviour::BufferObservations,
            observation_period_ticks: 5,
            buffer_limit: 20,
            provenance: FICTIONAL_PROVENANCE.into(),
        },
        VehicleProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            profile_id: ProfileId::new("valley-rover-v1").expect("valid id"),
            display_name: "Valley maintenance rover".into(),
            motion: MotionKind::GroundRoad,
            cruise_mm_per_s: 6_000,
            battery_mwh: 900_000,
            active_draw_mw: 350_000,
            idle_draw_mw: 60_000,
            on_service_outage: OutageBehaviour::BufferObservations,
            observation_period_ticks: 10,
            buffer_limit: 50,
            provenance: FICTIONAL_PROVENANCE.into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::snapshot::VehicleMode;

    #[test]
    fn brief_sample_parses_to_exactly_the_fixture_integers() {
        let p = VehicleProfile::from_json(BRIEF_SAMPLE_JSON).unwrap();
        assert_eq!(p.schema_version, 1);
        assert_eq!(p.profile_id.as_str(), "ridge-camera-v1");
        assert_eq!(p.display_name, "Ridge camera inspector");
        assert_eq!(p.motion, MotionKind::AerialWaypoints);
        assert_eq!(p.cruise_mm_per_s, 8_000);
        assert_eq!(p.battery_mwh, 120_000);
        assert_eq!(p.active_draw_mw, 160_000);
        assert_eq!(p.idle_draw_mw, 40_000);
        assert_eq!(p.on_service_outage, OutageBehaviour::BufferObservations);
        assert_eq!(p.observation_period_ticks, 5);
        assert_eq!(p.buffer_limit, 20);
        assert_eq!(p.provenance, "fictional exercise values");
        assert_eq!(p, builtin_profiles()[0]);
    }

    #[test]
    fn builtin_camera_writes_the_brief_json_byte_for_byte() {
        assert_eq!(builtin_profiles()[0].to_json_pretty(), BRIEF_SAMPLE_JSON);
    }

    #[test]
    fn builtins_are_valid_and_round_trip() {
        for p in builtin_profiles() {
            p.validate().unwrap();
            let back = VehicleProfile::from_json(&p.to_json_pretty()).unwrap();
            assert_eq!(back, p);
            assert_eq!(back.content_hash(), p.content_hash());
        }
        let rover = &builtin_profiles()[1];
        assert_eq!(rover.profile_id.as_str(), "valley-rover-v1");
        assert_eq!(rover.display_name, "Valley maintenance rover");
        assert_eq!(rover.motion, MotionKind::GroundRoad);
        assert_eq!(
            (rover.cruise_mm_per_s, rover.battery_mwh, rover.active_draw_mw, rover.idle_draw_mw),
            (6_000, 900_000, 350_000, 60_000)
        );
        assert_eq!((rover.observation_period_ticks, rover.buffer_limit), (10, 50));
    }

    #[test]
    fn helpers_are_exact() {
        let cam = &builtin_profiles()[0];
        // 120 Wh = 432 000 J.
        assert_eq!(cam.capacity_uj(), 432_000_000_000);
        assert_eq!(cam.capacity_uj(), 120 * gor_core::units::UJ_PER_WH);
        // 8 m/s for 1 s = 8 m; for 250 ms = 2 m.
        assert_eq!(cam.step_um(1_000), 8_000_000);
        assert_eq!(cam.step_um(250), 2_000_000);
        // 160 W for 1 s = 160 J; 40 W idle; exhausted draws nothing.
        assert_eq!(cam.draw_uj(VehicleMode::Moving, 1_000), 160_000_000);
        assert_eq!(cam.draw_uj(VehicleMode::Inspecting, 1_000), 160_000_000);
        for idle in [VehicleMode::Waiting, VehicleMode::Blocked, VehicleMode::PausedOutage, VehicleMode::Finished] {
            assert_eq!(cam.draw_uj(idle, 1_000), 40_000_000);
        }
        assert_eq!(cam.draw_uj(VehicleMode::Exhausted, 1_000), 0);
    }
}
