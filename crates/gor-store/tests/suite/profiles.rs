//! Vehicle profile versions and drafts.

use crate::common::*;
use gor_profiles::{OutageBehaviour, ProfileDraft, ProfileRegistry, VehicleProfile};
use gor_store::{Store, StoreError};

fn profile_dir(store: &Store, id: &str) -> std::path::PathBuf {
    store.root().join("profiles").join(id)
}

fn variant(base: &VehicleProfile, behaviour: OutageBehaviour, period: u32) -> VehicleProfile {
    VehicleProfile {
        on_service_outage: behaviour,
        observation_period_ticks: period,
        ..base.clone()
    }
}

#[test]
fn identical_content_returns_the_same_version_and_new_content_counts_up() {
    let (_dir, store) = sandbox();
    let cam = camera();
    let v1 = store.save_profile_version(&cam).unwrap();
    assert_eq!(
        (v1.profile_id.as_str(), v1.version, v1.hash.as_str()),
        ("ridge-camera-v1", 1, cam.content_hash().as_str())
    );
    assert_eq!(
        store.save_profile_version(&cam).unwrap(),
        v1,
        "duplicate content is not stored twice"
    );

    let v2 = store
        .save_profile_version(&variant(&cam, OutageBehaviour::PauseUntilRestored, 5))
        .unwrap();
    let v3 = store
        .save_profile_version(&variant(&cam, OutageBehaviour::PauseUntilRestored, 6))
        .unwrap();
    assert_eq!((v2.version, v3.version), (2, 3));
    assert_eq!(
        store
            .save_profile_version(&variant(&cam, OutageBehaviour::PauseUntilRestored, 5))
            .unwrap(),
        v2
    );
    // Going back to the first content is still version 1, not a new number.
    assert_eq!(store.save_profile_version(&cam).unwrap(), v1);

    let names: Vec<String> = tree(&profile_dir(&store, "ridge-camera-v1"))
        .into_iter()
        .collect();
    assert_eq!(
        names,
        [
            format!("v001-{}.json", &v1.hash[..12]),
            format!("v002-{}.json", &v2.hash[..12]),
            format!("v003-{}.json", &v3.hash[..12]),
        ]
    );
    // The file is the brief-03 profile file.
    assert_eq!(
        read(&profile_dir(&store, "ridge-camera-v1").join(&names[0])),
        gor_profiles::BRIEF_SAMPLE_JSON.as_bytes()
    );

    // Versions of other profiles count separately.
    assert_eq!(store.save_profile_version(&rover()).unwrap().version, 1);
    assert_eq!(
        store.list_profile_versions("ridge-camera-v1").unwrap(),
        [v1.clone(), v2, v3.clone()]
    );
    assert_eq!(
        store
            .latest_profile("ridge-camera-v1")
            .unwrap()
            .unwrap()
            .version_ref,
        v3
    );
    assert_eq!(store.latest_profile("nobody").unwrap(), None);
    assert_eq!(
        store
            .list_profile_ids()
            .unwrap()
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>(),
        ["ridge-camera-v1", "valley-rover-v1"]
    );
    assert_eq!(
        store.load_profile("ridge-camera-v1", 1).unwrap().profile,
        cam
    );
    assert!(matches!(
        store.load_profile("ridge-camera-v1", 9),
        Err(StoreError::NotFound { .. })
    ));
}

#[test]
fn an_old_runs_profile_hash_still_resolves_after_newer_versions_exist() {
    let (_dir, store) = sandbox();
    // A run recorded against version 1 of the camera and the rover.
    let record = run_record();
    let camera_hash = camera().content_hash();
    assert!(record.manifest.profiles.contains_key(&camera_hash));
    store.install_builtin_profiles().unwrap();

    // Later the camera is edited twice.
    store
        .save_profile_version(&variant(&camera(), OutageBehaviour::PauseUntilRestored, 5))
        .unwrap();
    let v3 = store
        .save_profile_version(&variant(&camera(), OutageBehaviour::PauseUntilRestored, 9))
        .unwrap();
    assert_eq!(v3.version, 3);

    // Every profile hash the run's manifest names resolves, to the version the run used.
    for (hash, snapshot) in &record.manifest.profiles {
        let stored = store.load_profile_by_hash(hash).unwrap();
        assert_eq!(&stored.profile, snapshot);
        assert_eq!(&stored.version_ref.hash, hash);
    }
    assert_eq!(
        store
            .load_profile_by_hash(&camera_hash)
            .unwrap()
            .version_ref
            .version,
        1
    );

    // The rebuilt registry resolves them too, and the run still compiles against it.
    let registry = store.registry().unwrap();
    assert_eq!(registry.len(), 4);
    assert_eq!(registry.get_by_hash(&camera_hash).unwrap().version, 1);
    assert_eq!(registry.latest(&camera().profile_id).unwrap().version, 3);
    let world = sim_world(&[]);
    let mut scratch = ProfileRegistry::new();
    let plan = run_plan(&world, &mut scratch);
    gor_sim::RunManifest::compile(&world, &plan, &registry)
        .expect("the stored registry compiles the old plan");

    assert!(matches!(
        store.load_profile_by_hash(&"0".repeat(64)),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.load_profile_by_hash("../../etc"),
        Err(StoreError::InvalidId {
            field: "profile hash",
            ..
        })
    ));
}

#[test]
fn a_version_file_edited_on_disk_is_corrupt_everywhere_it_is_read() {
    let (_dir, store) = sandbox();
    let v1 = store.save_profile_version(&camera()).unwrap();
    let path = profile_dir(&store, "ridge-camera-v1").join(format!("v001-{}.json", &v1.hash[..12]));
    let edited = String::from_utf8(read(&path))
        .unwrap()
        .replace("\"battery_wh\": 120", "\"battery_wh\": 121");
    assert!(edited.contains("121"));
    std::fs::write(&path, &edited).unwrap();
    let before = sha(&path);

    let by_number = store.load_profile("ridge-camera-v1", 1).unwrap_err();
    assert!(
        matches!(&by_number, StoreError::Corrupt { path: p, detail } if p == &path && detail.contains("changed after it was saved")),
        "{by_number:?}"
    );
    assert!(matches!(
        store.load_profile_by_hash(&v1.hash),
        Err(StoreError::Corrupt { .. })
    ));
    assert!(matches!(
        store.list_profile_versions("ridge-camera-v1"),
        Err(StoreError::Corrupt { .. })
    ));
    assert!(matches!(store.registry(), Err(StoreError::Corrupt { .. })));
    // Saving the original content again must not paper over the damage.
    assert!(matches!(
        store.save_profile_version(&camera()),
        Err(StoreError::Corrupt { .. })
    ));
    assert_eq!(sha(&path), before, "the damaged file was not touched");
}

#[test]
fn damaged_profile_files_are_named_not_repaired() {
    let (_dir, store) = sandbox();
    let v1 = store.save_profile_version(&camera()).unwrap();
    let dir = profile_dir(&store, "ridge-camera-v1");
    let path = dir.join(format!("v001-{}.json", &v1.hash[..12]));

    std::fs::write(&path, b"{ not json").unwrap();
    assert!(matches!(
        store.load_profile("ridge-camera-v1", 1),
        Err(StoreError::Corrupt { .. })
    ));

    let future =
        gor_profiles::BRIEF_SAMPLE_JSON.replace("\"schema_version\": 1", "\"schema_version\": 3");
    std::fs::write(&path, &future).unwrap();
    let err = store.load_profile("ridge-camera-v1", 1).unwrap_err();
    assert!(
        matches!(
            &err,
            StoreError::UnsupportedSchema {
                found: 3,
                supported: 1,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(read(&path), future.as_bytes());

    // A profile that lives under the wrong ID is refused.
    std::fs::write(
        &path,
        gor_profiles::BRIEF_SAMPLE_JSON.replace("ridge-camera-v1", "someone-else"),
    )
    .unwrap();
    assert!(matches!(
        store.load_profile("ridge-camera-v1", 1),
        Err(StoreError::Corrupt { .. })
    ));
}

#[test]
fn a_gap_in_the_numbering_is_reported_by_the_registry() {
    let (_dir, store) = sandbox();
    let cam = camera();
    store.save_profile_version(&cam).unwrap();
    store
        .save_profile_version(&variant(&cam, OutageBehaviour::PauseUntilRestored, 5))
        .unwrap();
    let dir = profile_dir(&store, "ridge-camera-v1");
    let v1_name = tree(&dir)
        .into_iter()
        .find(|n| n.starts_with("v001-"))
        .unwrap();
    std::fs::remove_file(dir.join(v1_name)).unwrap();
    let err = store.registry().unwrap_err();
    assert!(
        matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("version 2")),
        "{err:?}"
    );
}

#[test]
fn invalid_profiles_are_not_stored() {
    let (_dir, store) = sandbox();
    let mut bad = camera();
    bad.battery_mwh = 0;
    let err = store.save_profile_version(&bad).unwrap_err();
    assert!(
        matches!(&err, StoreError::Invalid { detail, .. } if detail.contains("battery_wh")),
        "{err:?}"
    );
    assert!(
        !store.root().join("profiles").exists() || store.list_profile_ids().unwrap().is_empty()
    );
}

#[test]
fn builtin_profiles_install_once() {
    let (_dir, store) = sandbox();
    let first = store.install_builtin_profiles().unwrap();
    let second = store.install_builtin_profiles().unwrap();
    assert_eq!(first, second);
    assert_eq!(first.iter().map(|v| v.version).collect::<Vec<_>>(), [1, 1]);
    assert_eq!(store.registry().unwrap(), ProfileRegistry::with_builtins());
}

#[test]
fn unknown_and_invalid_drafts_round_trip_as_typed() {
    let (_dir, store) = sandbox();
    let unknown = ProfileDraft::new_unknown("mystery-drone", "Mystery drone");
    assert_eq!(unknown.label(), gor_profiles::UNKNOWN_LABEL);
    let path = store
        .save_profile_draft("mystery-drone", "first-guess", &unknown)
        .unwrap();
    assert!(
        path.ends_with("profiles/mystery-drone/drafts/first-guess.json")
            || path.ends_with("profiles\\mystery-drone\\drafts\\first-guess.json")
    );
    let back = store
        .load_profile_draft("mystery-drone", "first-guess")
        .unwrap();
    assert_eq!(back, unknown);
    assert!(back.is_unknown());
    assert!(
        back.validate().is_err(),
        "an unknown draft stays unknown; saving did not guess values"
    );

    // Half-typed text, a bad number and a property this schema does not know are all kept.
    let mut messy = ProfileDraft::from_profile(&camera());
    messy.display_name = "  Ridge camera, copy".into();
    messy.cruise_m_per_s = "fast".into();
    messy.battery_wh = String::new();
    messy.extra.insert(
        "operator_note".into(),
        serde_json::json!({"seen": [1, 2], "ok": true}),
    );
    store
        .save_profile_draft("mystery-drone", "messy", &messy)
        .unwrap();
    assert_eq!(
        store.load_profile_draft("mystery-drone", "messy").unwrap(),
        messy
    );

    // A valid draft turns into the profile it was made from.
    let clean = ProfileDraft::from_profile(&camera());
    store
        .save_profile_draft("ridge-camera-v1", "clean", &clean)
        .unwrap();
    assert_eq!(
        store
            .load_profile_draft("ridge-camera-v1", "clean")
            .unwrap()
            .validate()
            .unwrap(),
        camera()
    );

    assert_eq!(
        store.list_profile_drafts("mystery-drone").unwrap(),
        ["first-guess", "messy"]
    );
    // Drafts are not versions.
    assert!(
        store
            .list_profile_versions("mystery-drone")
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.registry().unwrap().len(), 0);
    // Saving again replaces; deleting is explicit.
    store
        .save_profile_draft("mystery-drone", "messy", &unknown)
        .unwrap();
    assert_eq!(
        store.load_profile_draft("mystery-drone", "messy").unwrap(),
        unknown
    );
    store
        .delete_profile_draft("mystery-drone", "messy")
        .unwrap();
    assert!(matches!(
        store.load_profile_draft("mystery-drone", "messy"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        store.delete_profile_draft("mystery-drone", "messy"),
        Err(StoreError::NotFound { .. })
    ));
}

#[test]
fn a_draft_that_is_not_json_is_corrupt() {
    let (_dir, store) = sandbox();
    store
        .save_profile_draft("p", "d", &ProfileDraft::new_unknown("p", "P"))
        .unwrap();
    let path = profile_dir(&store, "p").join("drafts").join("d.json");
    std::fs::write(&path, b"[1,").unwrap();
    assert!(matches!(
        store.load_profile_draft("p", "d"),
        Err(StoreError::Corrupt { .. })
    ));
    assert_eq!(read(&path), b"[1,");
}
