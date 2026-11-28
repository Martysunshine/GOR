//! Driving a [`RunController`] the way a user's session would: random pauses,
//! resumes, single steps, whole frames of several sizes and the occasional
//! reset. The result must be the same run however it is driven (decision D-12:
//! pausing changes *when* ticks are computed, never *what* they contain).
//!
//! The generator is a fixed-seed SplitMix64 written here, so a failure is
//! reproducible from its seed alone and the test depends on no library whose
//! sequence could change.

use gor_sim::RunController;

/// SplitMix64 (Steele, Lea & Flood): a tiny, well-known 64-bit generator.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

/// How many of each action a drive used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriveStats {
    pub pauses: u32,
    pub resumes: u32,
    pub steps: u32,
    pub frames: u32,
    pub resets: u32,
    /// Distinct frame sizes used.
    pub frame_sizes: u32,
}

/// Ticks per frame a display could ask for (1x, 2x, 3x, 5x, ... 240x).
pub const FRAME_SIZES: [u32; 8] = [1, 2, 3, 5, 8, 13, 60, 240];

/// Drive `controller` to the end of its run with random actions from `rng`.
/// At most `max_resets` resets happen, each only after the run has started.
pub fn drive_with_pauses(
    controller: &mut RunController,
    rng: &mut SplitMix64,
    max_resets: u32,
) -> Result<DriveStats, String> {
    let mut stats = DriveStats::default();
    let mut sizes_used = 0u32;
    let mut guard = 0u64;
    while !controller.engine().is_finished() {
        guard += 1;
        if guard > 2_000_000 {
            return Err("the drive did not reach the end of the run".into());
        }
        match rng.below(12) {
            0 => {
                controller.pause();
                stats.pauses += 1;
            }
            1 | 2 => {
                controller.resume();
                stats.resumes += 1;
            }
            3 | 4 => {
                controller.step();
                stats.steps += 1;
            }
            5 if stats.resets < max_resets && controller.engine().tick() > 0 && rng.below(6) == 0 => {
                controller.reset().map_err(|e| e.to_string())?;
                stats.resets += 1;
            }
            _ => {
                let i = rng.below(FRAME_SIZES.len() as u64) as usize;
                sizes_used |= 1 << i;
                controller.frame(FRAME_SIZES[i]);
                stats.frames += 1;
            }
        }
    }
    stats.frame_sizes = sizes_used.count_ones();
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_matches_the_published_sequence() {
        // Reference values of SplitMix64 seeded with 1234567 (from the
        // algorithm's public description): first outputs.
        let mut rng = SplitMix64::new(1_234_567);
        let first: Vec<u64> = (0..3).map(|_| rng.next_u64()).collect();
        assert_eq!(first, [6_457_827_717_110_365_317, 3_203_168_211_198_807_973, 9_817_491_932_198_370_423]);
    }

    #[test]
    fn below_stays_in_range() {
        let mut rng = SplitMix64::new(7);
        assert!((0..1000).all(|_| rng.below(12) < 12));
    }
}
