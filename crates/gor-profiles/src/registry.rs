//! In-memory, versioned profile registry.

use crate::profile::{FieldError, VehicleProfile};
use gor_core::ids::ProfileId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Which version of which profile, and its content hash.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VersionRef {
    pub profile_id: ProfileId,
    /// 1, 2, 3, ... in the order versions were added for this ID.
    pub version: u32,
    pub hash: String,
}

/// One stored version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileVersion {
    pub version: u32,
    pub hash: String,
    pub profile: VehicleProfile,
}

impl ProfileVersion {
    pub fn version_ref(&self) -> VersionRef {
        VersionRef { profile_id: self.profile.profile_id.clone(), version: self.version, hash: self.hash.clone() }
    }
}

/// Versions per profile ID, numbered in insertion order. Versions are never
/// replaced or removed, so an old run's profile hash always resolves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileRegistry {
    by_id: BTreeMap<ProfileId, Vec<ProfileVersion>>,
    /// hash -> (profile ID, index into its versions)
    by_hash: BTreeMap<String, (ProfileId, usize)>,
}

impl ProfileRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry holding the shipped profiles as version 1 each.
    pub fn with_builtins() -> Self {
        let mut r = Self::new();
        for p in crate::builtin_profiles() {
            r.add(p);
        }
        r
    }

    /// Store `profile` as the next version of its ID. Adding content that is
    /// already stored (same content hash) returns the existing version.
    ///
    /// The registry does not judge content; use [`try_add`](Self::try_add)
    /// to refuse invalid profiles. Run compilation re-validates every profile.
    pub fn add(&mut self, profile: VehicleProfile) -> VersionRef {
        let hash = profile.content_hash();
        if let Some(existing) = self.get_by_hash(&hash) {
            return existing.version_ref();
        }
        let id = profile.profile_id.clone();
        let versions = self.by_id.entry(id.clone()).or_default();
        let version = u32::try_from(versions.len() + 1).expect("fewer than 2^32 versions");
        versions.push(ProfileVersion { version, hash: hash.clone(), profile });
        self.by_hash.insert(hash.clone(), (id.clone(), versions.len() - 1));
        VersionRef { profile_id: id, version, hash }
    }

    /// Validate, then [`add`](Self::add).
    pub fn try_add(&mut self, profile: VehicleProfile) -> Result<VersionRef, Vec<FieldError>> {
        profile.validate()?;
        Ok(self.add(profile))
    }

    /// The most recently added version of `id`.
    pub fn latest(&self, id: &ProfileId) -> Option<&ProfileVersion> {
        self.by_id.get(id).and_then(|v| v.last())
    }

    /// The version with this content hash.
    pub fn get_by_hash(&self, hash: &str) -> Option<&ProfileVersion> {
        let (id, index) = self.by_hash.get(hash)?;
        self.by_id.get(id).map(|v| &v[*index])
    }

    /// Every version of `id`, oldest first (empty if unknown).
    pub fn versions(&self, id: &ProfileId) -> &[ProfileVersion] {
        self.by_id.get(id).map_or(&[], Vec::as_slice)
    }

    /// Profile IDs in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = &ProfileId> + '_ {
        self.by_id.keys()
    }

    /// Number of stored versions across all IDs.
    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OutageBehaviour, builtin_profiles};

    #[test]
    fn versions_are_numbered_per_id_and_identical_content_is_not_duplicated() {
        let mut r = ProfileRegistry::with_builtins();
        assert_eq!(r.len(), 2);
        let ids: Vec<&str> = r.ids().map(|i| i.as_str()).collect();
        assert_eq!(ids, ["ridge-camera-v1", "valley-rover-v1"]);

        let cam = builtin_profiles()[0].clone();
        let v1 = r.versions(&cam.profile_id)[0].version_ref();
        assert_eq!(v1.version, 1);
        // Same content again: same version back.
        assert_eq!(r.add(cam.clone()), v1);
        assert_eq!(r.len(), 2);

        // Edited content: version 2; version 1 is untouched.
        let mut edited = cam.clone();
        edited.on_service_outage = OutageBehaviour::PauseUntilRestored;
        let v2 = r.add(edited.clone());
        assert_eq!(v2.version, 2);
        assert_eq!(v2.hash, edited.content_hash());
        assert_eq!(r.latest(&cam.profile_id).unwrap().profile, edited);
        assert_eq!(r.get_by_hash(&v1.hash).unwrap().profile, cam);
        assert_eq!(r.versions(&cam.profile_id).len(), 2);

        // A duplicate under a new ID starts at version 1.
        let copy = cam.duplicate(ProfileId::new("ridge-camera-pause").unwrap(), "Ridge camera, pause on outage");
        let c1 = r.add(copy);
        assert_eq!((c1.profile_id.as_str(), c1.version), ("ridge-camera-pause", 1));
        assert!(r.versions(&ProfileId::new("nobody").unwrap()).is_empty());
        assert!(r.get_by_hash("0").is_none());
    }

    #[test]
    fn try_add_refuses_invalid_profiles() {
        let mut r = ProfileRegistry::new();
        let mut bad = builtin_profiles()[0].clone();
        bad.battery_mwh = 0;
        let errors = r.try_add(bad).unwrap_err();
        assert_eq!(errors[0].field, "battery_wh");
        assert!(r.is_empty());
    }
}
