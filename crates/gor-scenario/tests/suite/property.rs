//! Property tests over random command sequences, with a fixed-seed SplitMix64
//! so every run (and every machine) sees the same sequences.

use crate::common::*;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::terrain::ChunkIx;
use gor_core::world::World;
use gor_scenario::{Applied, Draft, EditCommand, Falloff, Revision, plan_brush};
use std::collections::BTreeSet;
use std::sync::Arc;

/// SplitMix64 (Vigna): a tiny, well-mixed, platform-independent generator.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform-ish in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
    /// In `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

#[test]
fn splitmix64_matches_its_published_reference_values() {
    // Reference outputs for seed 1234567 (from the SplitMix64 paper's reference code).
    let mut g = SplitMix64(1_234_567);
    assert_eq!(g.next_u64(), 6_457_827_717_110_365_317);
    assert_eq!(g.next_u64(), 3_203_168_211_198_807_973);
    assert_eq!(g.next_u64(), 9_817_491_932_198_370_423);
}

const STATUSES: [EntityStatus; 6] = [
    EntityStatus::Intact,
    EntityStatus::Damaged,
    EntityStatus::Standing,
    EntityStatus::Fallen,
    EntityStatus::Open,
    EntityStatus::Present,
];

struct Gen {
    rng: SplitMix64,
    counter: u32,
}

impl Gen {
    fn command_id(&mut self) -> String {
        self.counter += 1;
        format!("cmd-{:05}", self.counter)
    }

    /// A position that is usually, but not always, on the 256 m x 128 m terrain.
    fn point(&mut self) -> PointMm {
        let off_map = self.rng.below(10) == 0;
        let (max_x, max_y) = if off_map {
            (300_000, 160_000)
        } else {
            (256_000, 128_000)
        };
        PointMm::new(self.rng.range(0, max_x), self.rng.range(0, max_y))
    }

    fn random_entity(&mut self, draft: &Draft) -> Entity {
        let kind = *self.rng.pick(&EntityKind::ALL);
        let status = if self.rng.below(8) == 0 {
            *self.rng.pick(&STATUSES)
        } else {
            kind.default_status()
        };
        let shape = match kind {
            EntityKind::UtilityTower => Shape::Mast {
                height_mm: self.rng.range(5_000, 40_000),
                radius_mm: self.rng.range(200, 800),
            },
            EntityKind::Debris => Shape::Pile {
                radius_mm: self.rng.range(500, 4_000),
                height_mm: self.rng.range(300, 2_500),
            },
            _ => Shape::Box {
                length_mm: self.rng.range(2_000, 20_000),
                width_mm: self.rng.range(2_000, 20_000),
                height_mm: self.rng.range(1_000, 12_000),
            },
        };
        Entity {
            id: draft.new_entity_id(kind),
            kind,
            name: String::new(),
            pos: self.point(),
            yaw_mdeg: self.rng.range(0, 359_999) as i32,
            shape,
            status,
        }
    }

    /// One random command, valid or not.
    fn command(&mut self, draft: &Draft, history: &[EditCommand]) -> EditCommand {
        let id = self.command_id();
        let ids: Vec<String> = draft
            .current()
            .entities
            .keys()
            .map(|k| k.to_string())
            .collect();
        let existing = |g: &mut Gen| {
            if ids.is_empty() || g.rng.below(12) == 0 {
                "ghost".to_string()
            } else {
                g.rng.pick(&ids).clone()
            }
        };
        let segment = |g: &mut Gen| format!("seg-{:03}", g.rng.range(38, 44)); // 43 and 44 do not exist
        match self.rng.below(8) {
            0 => EditCommand::AddEntity {
                command_id: cid(&id),
                entity: self.random_entity(draft),
            },
            1 => {
                let entity = existing(self);
                let pos = self.point();
                let yaw = if self.rng.below(2) == 0 {
                    None
                } else {
                    Some(self.rng.range(0, 359_999) as i32)
                };
                move_to(&id, &entity, pos, yaw)
            }
            2 => remove(&id, &existing(self)),
            3 => {
                let entity = existing(self);
                let status = *self.rng.pick(&STATUSES);
                set_status(&id, &entity, status)
            }
            4 => close(&id, &segment(self)),
            5 => reopen(&id, &segment(self)),
            6 => {
                let center = self.point();
                let radius = self.rng.range(14, 70) * 1_000;
                let magnitude = self.rng.range(1, 400) * 50;
                let delta = if self.rng.below(2) == 0 {
                    magnitude
                } else {
                    -magnitude
                };
                let falloff = *self
                    .rng
                    .pick(&[Falloff::Flat, Falloff::Linear, Falloff::Smooth]);
                match plan_brush(draft.current(), &brush(&id, center, radius, delta, falloff)) {
                    Ok(cmd) => cmd,
                    Err(_) => close(&id, "seg-041"), // the brush was refused; try something else
                }
            }
            _ => {
                // Re-send something already applied (same ID), or a stale old patch.
                if history.is_empty() {
                    close(&id, "seg-041")
                } else {
                    self.rng.pick(history).clone()
                }
            }
        }
    }
}

fn fingerprint(w: &World) -> (String, String) {
    (w.state_hash(), w.terrain.terrain_hash())
}

/// Chunks that store a changed sample, worked out from the world's lattice alone.
fn chunks_by_hand(before: &World, after: &World) -> Vec<ChunkIx> {
    let spec = *after.terrain.spec();
    let mut out = BTreeSet::new();
    for i in 0..=16 {
        for j in 0..=8 {
            let ix = gor_core::terrain::SampleIx::new(i, j);
            if before.terrain.height_q(ix) != after.terrain.height_q(ix) {
                out.extend(
                    spec.owners(ix)
                        .into_iter()
                        .filter(|c| after.terrain.has_chunk(*c)),
                );
            }
        }
    }
    out.into_iter().collect()
}

#[test]
fn two_hundred_random_sequences_undo_to_the_base_and_redo_to_the_edit() {
    let mut rejected = 0usize;
    let mut accepted = 0usize;
    let mut patches = 0usize;
    for seed in 0..200u64 {
        let base = Arc::new(reference_world());
        let base_fp = fingerprint(&base);
        let mut draft = Draft::new(base.clone(), None);
        let mut rngs = Gen {
            rng: SplitMix64(0xC0FF_EE00 + seed),
            counter: 0,
        };
        let mut applied_commands: Vec<EditCommand> = Vec::new();
        // Fingerprint after each undo step (one per apply or group).
        let mut steps = vec![base_fp.clone()];

        let target = rngs.rng.range(1, 24) as usize;
        for _attempt in 0..400 {
            if steps.len() > target {
                break;
            }
            let grouped = rngs.rng.below(4) == 0;
            if grouped {
                draft.begin().unwrap();
            }
            let n = if grouped { rngs.rng.range(1, 3) } else { 1 };
            let mut did_something = false;
            for _ in 0..n {
                let cmd = rngs.command(&draft, &applied_commands);
                let before = draft.current().clone();
                match draft.apply(cmd.clone()) {
                    Ok(Applied::Done(fx)) => {
                        accepted += 1;
                        did_something = true;
                        applied_commands.push(cmd.clone());
                        if matches!(cmd, EditCommand::TerrainPatch { .. }) {
                            patches += 1;
                            assert_eq!(
                                fx.affected_chunks,
                                chunks_by_hand(&before, draft.current()),
                                "affected chunks of {cmd:?}"
                            );
                            draft.current().terrain.verify_seams().unwrap();
                        }
                    }
                    Ok(Applied::AlreadyApplied) => {
                        // The same command again: nothing at all may change.
                        assert_eq!(draft.current(), &before);
                    }
                    Err(errs) => {
                        rejected += 1;
                        assert!(
                            !errs.is_empty()
                                && errs
                                    .iter()
                                    .all(|e| !e.field.is_empty() && !e.message.is_empty())
                        );
                        assert_eq!(
                            draft.current(),
                            &before,
                            "a rejected command changes nothing"
                        );
                    }
                }
            }
            if grouped {
                if rngs.rng.below(5) == 0 {
                    draft.rollback().unwrap();
                    assert_eq!(
                        fingerprint(draft.current()),
                        *steps.last().unwrap(),
                        "rollback restores the step before"
                    );
                } else {
                    draft.commit().unwrap();
                    if did_something {
                        steps.push(fingerprint(draft.current()));
                    }
                }
            } else if did_something {
                steps.push(fingerprint(draft.current()));
            }
            draft.current().validate().unwrap();
        }

        let edited = fingerprint(draft.current());
        let edited_world = draft.current().clone();

        // Save, reopen, replay on a fresh base: same canonical state.
        let revision = Revision::from_draft(&draft, rid("random"), "Random");
        let reopened = Revision::from_json(&revision.to_json_pretty()).unwrap();
        let replayed = reopened.replay(&reference_world()).unwrap();
        assert_eq!(
            replayed.state_hash(),
            edited.0,
            "seed {seed}: replay differs"
        );
        assert_eq!(
            replayed.terrain.terrain_hash(),
            edited.1,
            "seed {seed}: replayed terrain differs"
        );

        // Undo everything: every step lands on the recorded fingerprint, down to the base.
        for k in (0..steps.len() - 1).rev() {
            draft
                .undo()
                .unwrap_or_else(|| panic!("seed {seed}: nothing to undo at step {k}"));
            assert_eq!(
                fingerprint(draft.current()),
                steps[k],
                "seed {seed}: undo to step {k}"
            );
        }
        assert!(!draft.can_undo(), "seed {seed}");
        assert_eq!(
            fingerprint(draft.current()),
            base_fp,
            "seed {seed}: undo-all == base"
        );
        assert_eq!(
            draft.current(),
            &*base,
            "seed {seed}: undo-all restores the entire world"
        );
        assert_eq!(base.state_hash(), base_fp.0, "the base is never touched");

        // Redo everything: each intermediate state comes back, ending at the edit.
        for (k, expected) in steps.iter().enumerate().skip(1) {
            draft
                .redo()
                .unwrap_or_else(|| panic!("seed {seed}: nothing to redo at step {k}"));
            assert_eq!(
                &fingerprint(draft.current()),
                expected,
                "seed {seed}: redo to step {k}"
            );
        }
        assert!(!draft.can_redo(), "seed {seed}");
        assert_eq!(
            fingerprint(draft.current()),
            edited,
            "seed {seed}: redo-all == edited"
        );
        assert_eq!(
            draft.current(),
            &edited_world,
            "seed {seed}: redo-all restores the entire world"
        );
    }
    // The generator really exercised both paths.
    assert!(accepted > 600, "accepted {accepted}");
    assert!(rejected > 100, "rejected {rejected}");
    assert!(patches > 50, "terrain patches {patches}");
}

#[test]
fn interleaved_undo_and_redo_always_match_a_model_of_the_history() {
    // Model: the world after each undo step, and a cursor. Undo/redo move the
    // cursor; a new edit truncates everything after it.
    for seed in 0..100u64 {
        let base = Arc::new(reference_world());
        let mut draft = Draft::new(base.clone(), None);
        let mut rngs = Gen {
            rng: SplitMix64(0xFEED_0000 + seed),
            counter: 0,
        };
        let mut states: Vec<World> = vec![(*base).clone()];
        let mut cursor = 0usize;
        let mut applied: Vec<EditCommand> = Vec::new();
        for _ in 0..40 {
            match rngs.rng.below(10) {
                0..=5 => {
                    let cmd = rngs.command(&draft, &applied);
                    if let Ok(Applied::Done(_)) = draft.apply(cmd.clone()) {
                        states.truncate(cursor + 1);
                        states.push(draft.current().clone());
                        cursor += 1;
                        applied.push(cmd);
                    }
                }
                6..=7 => {
                    let did = draft.undo().is_some();
                    assert_eq!(did, cursor > 0, "seed {seed}");
                    cursor = cursor.saturating_sub(1);
                }
                _ => {
                    let did = draft.redo().is_some();
                    assert_eq!(did, cursor + 1 < states.len(), "seed {seed}");
                    if did {
                        cursor += 1;
                    }
                }
            }
            assert_eq!(draft.current(), &states[cursor], "seed {seed}");
            assert_eq!(draft.can_undo(), cursor > 0);
            assert_eq!(draft.can_redo(), cursor + 1 < states.len());
            assert_eq!(draft.history().len(), draft.commands().len());
        }
    }
}
