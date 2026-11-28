//! Stable identifiers.
//!
//! Every ID is a validated lowercase string: it starts with `[a-z0-9]` and
//! continues with `[a-z0-9._-]`, at most 64 bytes. IDs are compared and
//! ordered bytewise, which is the tie-break order the engine uses.

use serde::{Deserialize, Serialize};

/// Why a string is not a valid identifier.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum IdError {
    #[error("{kind} must not be empty")]
    Empty { kind: &'static str },
    #[error("{kind} is longer than 64 characters")]
    TooLong { kind: &'static str },
    #[error("{kind} '{value}' may only contain a-z, 0-9, '.', '_' and '-', and must start with a letter or digit")]
    BadCharacter { kind: &'static str, value: String },
}

/// Maximum identifier length in bytes.
pub const MAX_ID_LEN: usize = 64;

fn validate(kind: &'static str, s: &str) -> Result<(), IdError> {
    if s.is_empty() {
        return Err(IdError::Empty { kind });
    }
    if s.len() > MAX_ID_LEN {
        return Err(IdError::TooLong { kind });
    }
    let bytes = s.as_bytes();
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let rest_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'));
    if first_ok && rest_ok {
        Ok(())
    } else {
        Err(IdError::BadCharacter { kind, value: s.to_string() })
    }
}

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident, $kind:literal) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap.
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                let value = value.into();
                validate($kind, &value)?;
                Ok(Self(value))
            }
            /// The identifier text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl std::str::FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::new(s)
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

define_id!(
    /// An exercise pack, e.g. `ridge-road`.
    ExerciseId, "exercise id");
define_id!(
    /// A placed object: building, tower, depot, barrier, debris.
    EntityId, "entity id");
define_id!(
    /// A ground route.
    RouteId, "route id");
define_id!(
    /// A stable section of a route; closures are saved against these.
    SegmentId, "segment id");
define_id!(
    /// A named inspection stop.
    StopId, "stop id");
define_id!(
    /// A named orientation landmark.
    LandmarkId, "landmark id");
define_id!(
    /// An authored aerial path.
    AirPathId, "air path id");
define_id!(
    /// A vehicle taking part in a run.
    VehicleId, "vehicle id");
define_id!(
    /// A vehicle profile (all versions share it).
    ProfileId, "profile id");
define_id!(
    /// A scenario revision.
    RevisionId, "revision id");
define_id!(
    /// One edit command; re-applying the same ID is a no-op.
    CommandId, "command id");
define_id!(
    /// A scheduled (timed) event inside a run.
    EventId, "event id");
define_id!(
    /// A run plan.
    PlanId, "plan id");
define_id!(
    /// One executed run.
    RunId, "run id");
define_id!(
    /// One captured observation.
    ObservationId, "observation id");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_typical_ids() {
        for ok in ["ridge-road", "seg-041", "ridge-camera-v1", "a", "0", "rev.2026_11-28"] {
            assert!(EntityId::new(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn rejects_bad_ids_with_a_reason() {
        assert_eq!(EntityId::new(""), Err(IdError::Empty { kind: "entity id" }));
        assert!(matches!(EntityId::new("Tower"), Err(IdError::BadCharacter { .. })));
        assert!(matches!(EntityId::new("-x"), Err(IdError::BadCharacter { .. })));
        assert!(matches!(EntityId::new("a b"), Err(IdError::BadCharacter { .. })));
        assert!(matches!(EntityId::new("../x"), Err(IdError::BadCharacter { .. })));
        assert_eq!(EntityId::new("a".repeat(65)), Err(IdError::TooLong { kind: "entity id" }));
    }

    #[test]
    fn serde_validates_on_the_way_in() {
        let id: SegmentId = serde_json::from_str("\"seg-041\"").unwrap();
        assert_eq!(id.as_str(), "seg-041");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"seg-041\"");
        assert!(serde_json::from_str::<SegmentId>("\"Seg 41\"").is_err());
    }

    #[test]
    fn ordering_is_bytewise() {
        let mut ids = [
            VehicleId::new("rover-1").unwrap(),
            VehicleId::new("drone-2").unwrap(),
            VehicleId::new("drone-10").unwrap(),
        ];
        ids.sort();
        let order: Vec<&str> = ids.iter().map(|i| i.as_str()).collect();
        assert_eq!(order, ["drone-10", "drone-2", "rover-1"]);
    }
}
