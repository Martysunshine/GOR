//! Observations: what a vehicle captured, and what became of it.

use gor_core::geom::PosMm;
use gor_core::ids::{ObservationId, StopId, VehicleId};
use serde::{Deserialize, Serialize};

/// What became of an observation. `OnBoard` is provisional until the run ends:
/// at the end of a run it means *undelivered*.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ObservationFate {
    /// Reached the dashboard at `delivery_tick` (the capture tick if the
    /// service was available, the restoration tick if it was flushed).
    Delivered { delivery_tick: u64 },
    /// Held on board, waiting for the service.
    OnBoard,
    /// Lost: the on-board buffer was full when it was captured.
    Lost,
}

/// One captured observation. Capture time and delivery time are separate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    /// `<vehicle>.obs-<nnnn>`, numbered per vehicle from 0.
    pub id: ObservationId,
    pub vehicle: VehicleId,
    pub capture_tick: u64,
    /// Where the vehicle was at capture.
    pub pos: PosMm,
    /// The stop being inspected at capture, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_id: Option<StopId>,
    /// Remaining energy at capture.
    pub energy_uj: i64,
    pub fate: ObservationFate,
}

impl Observation {
    /// Delivered later than captured.
    pub fn is_delayed(&self) -> bool {
        matches!(self.fate, ObservationFate::Delivered { delivery_tick } if delivery_tick > self.capture_tick)
    }

    /// The delivery tick, if delivered.
    pub fn delivery_tick(&self) -> Option<u64> {
        match self.fate {
            ObservationFate::Delivered { delivery_tick } => Some(delivery_tick),
            ObservationFate::OnBoard | ObservationFate::Lost => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::canon::to_canonical_string;

    fn obs(fate: ObservationFate) -> Observation {
        Observation {
            id: ObservationId::new("eq-1.obs-0002").unwrap(),
            vehicle: VehicleId::new("eq-1").unwrap(),
            capture_tick: 10,
            pos: PosMm::from_m(1, 2, 3),
            stop_id: None,
            energy_uj: 5,
            fate,
        }
    }

    #[test]
    fn fate_serialises_as_a_tagged_object() {
        let delivered = obs(ObservationFate::Delivered { delivery_tick: 25 });
        assert_eq!(
            to_canonical_string(&delivered).unwrap(),
            r#"{"capture_tick":10,"energy_uj":5,"fate":{"delivery_tick":25,"state":"delivered"},"id":"eq-1.obs-0002","pos":{"x_mm":1000,"y_mm":2000,"z_mm":3000},"vehicle":"eq-1"}"#
        );
        assert_eq!(to_canonical_string(&ObservationFate::OnBoard).unwrap(), r#"{"state":"on_board"}"#);
        assert_eq!(to_canonical_string(&ObservationFate::Lost).unwrap(), r#"{"state":"lost"}"#);
        let back: Observation = serde_json::from_str(&to_canonical_string(&delivered).unwrap()).unwrap();
        assert_eq!(back, delivered);
    }

    #[test]
    fn delayed_means_delivered_after_capture() {
        assert!(obs(ObservationFate::Delivered { delivery_tick: 25 }).is_delayed());
        assert!(!obs(ObservationFate::Delivered { delivery_tick: 10 }).is_delayed());
        assert!(!obs(ObservationFate::OnBoard).is_delayed());
        assert!(!obs(ObservationFate::Lost).is_delayed());
        assert_eq!(obs(ObservationFate::Delivered { delivery_tick: 25 }).delivery_tick(), Some(25));
        assert_eq!(obs(ObservationFate::Lost).delivery_tick(), None);
    }
}
