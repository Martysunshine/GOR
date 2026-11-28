//! Two handles on one directory.

use crate::common::*;
use gor_store::{FaultInjector, Store};

#[test]
fn two_handles_saving_different_revisions_in_threads_both_commit_with_a_valid_head() {
    let (_dir, first) = sandbox();
    let second = Store::open_with(first.root(), FaultInjector::none()).unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));

    let spawn = |store: Store, name: &'static str, seg: &'static str| {
        let barrier = std::sync::Arc::clone(&barrier);
        std::thread::spawn(move || {
            barrier.wait();
            let mut results = Vec::new();
            for n in 0..5 {
                let rev = revision(&format!("{name}-{n}"), None, name, vec![close("c-1", seg)]);
                results.push(store.save_revision(EXERCISE, &rev).unwrap());
            }
            results
        })
    };
    let a = spawn(first.clone(), "alpha", "seg-001");
    let b = spawn(second.clone(), "beta", "seg-002");
    let mut results = a.join().unwrap();
    results.extend(b.join().unwrap());

    // Every revision is committed and opens.
    let list = first.list_revisions(EXERCISE).unwrap();
    assert!(list.unreadable.is_empty());
    assert_eq!(list.revisions.len(), 10);
    for r in &list.revisions {
        assert!(
            first
                .open_revision(EXERCISE, r.revision_id.as_str())
                .is_ok()
        );
    }
    // HEAD is a whole, valid ID of a stored revision, seen the same from both handles.
    let head = first.head(EXERCISE).unwrap().expect("a head exists");
    assert_eq!(second.head(EXERCISE).unwrap(), Some(head.clone()));
    assert!(
        list.revisions
            .iter()
            .any(|r| r.revision_id == head && r.is_head)
    );
    assert_eq!(list.revisions.iter().filter(|r| r.is_head).count(), 1);
    // All ten were parentless: exactly one of them became head, the other nine report a conflict.
    assert_eq!(results.iter().filter(|r| r.head_moved).count(), 1);
    assert_eq!(results.iter().filter(|r| r.conflict.is_some()).count(), 9);
    assert!(temps_in(first.root()).is_empty());
}

#[test]
fn concurrent_profile_saves_never_duplicate_or_skip_a_version() {
    let (_dir, first) = sandbox();
    let second = Store::open_with(first.root(), FaultInjector::none()).unwrap();
    let work = |store: Store, offset: u32| {
        std::thread::spawn(move || {
            (0..4)
                .map(|n| {
                    let mut p = camera();
                    p.observation_period_ticks = 10 + offset + n;
                    store.save_profile_version(&p).unwrap().version
                })
                .collect::<Vec<_>>()
        })
    };
    let a = work(first.clone(), 0);
    let b = work(second.clone(), 100);
    let mut versions = a.join().unwrap();
    versions.extend(b.join().unwrap());
    versions.sort_unstable();
    assert_eq!(versions, (1..=8).collect::<Vec<_>>());
    assert_eq!(first.registry().unwrap().len(), 8);
}
