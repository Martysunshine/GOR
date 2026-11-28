//! Fixed-seed pseudo-randomness for the generator.
//!
//! [`SplitMix64`] is the only source of "random" numbers anywhere in the pack
//! generator, and value noise is built on a stateless hash of its lattice
//! coordinates, so a terrain height is a pure function of its position. All
//! trigonometry and exponentials come from `libm` (pure Rust), never from the
//! platform's C library, so the output bytes are identical on every host.

const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
const TWO_POW_53: f64 = 9_007_199_254_740_992.0;

/// The SplitMix64 output function (a stateless 64-bit mixer).
pub(crate) fn mix(z: u64) -> u64 {
    let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Steele, Lea and Flood's SplitMix64 generator.
#[derive(Clone, Debug)]
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GAMMA);
        mix(self.state)
    }

    /// Uniform in `[0, 1)` with 53 bits of resolution.
    pub(crate) fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / TWO_POW_53
    }

    /// Uniform in `[lo, hi)`.
    pub(crate) fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
}

/// Lattice value in `[-1, 1]`, a pure function of `(seed, a, b)`.
fn lattice(seed: u64, a: i64, b: i64) -> f64 {
    let h = mix(seed ^ mix(a as u64).wrapping_add(mix((b as u64) ^ 0xD1B5_4A32_D192_ED03)));
    (h >> 11) as f64 * (2.0 / TWO_POW_53) - 1.0
}

/// Quintic fade, `6t^5 - 15t^4 + 10t^3`.
fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Smooth 2D value noise in `[-1, 1]`; lattice spacing is 1.0 in `(x, y)`.
pub(crate) fn value_noise(seed: u64, x: f64, y: f64) -> f64 {
    let (xf, yf) = (libm::floor(x), libm::floor(y));
    let (ix, iy) = (xf as i64, yf as i64);
    let (u, v) = (fade(x - xf), fade(y - yf));
    let a = lattice(seed, ix, iy);
    let b = lattice(seed, ix + 1, iy);
    let c = lattice(seed, ix, iy + 1);
    let d = lattice(seed, ix + 1, iy + 1);
    lerp(lerp(a, b, u), lerp(c, d, u), v)
}

/// `0` at `t <= 0`, `1` at `t >= 1`, a smooth cubic in between.
pub(crate) fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `1` up to `near`, `0` beyond `far`, smooth in between.
pub(crate) fn fall_off(d: f64, near: f64, far: f64) -> f64 {
    1.0 - smoothstep((d - near) / (far - near))
}

/// `0` below `lo`, `1` above `hi`, smooth in between.
pub(crate) fn ramp(v: f64, lo: f64, hi: f64) -> f64 {
    smoothstep((v - lo) / (hi - lo))
}

/// Compactly supported bump: `(1 - rho^2)^2` for `rho < 1`, else `0`.
pub(crate) fn bump(rho2: f64) -> f64 {
    if rho2 >= 1.0 {
        0.0
    } else {
        let a = 1.0 - rho2;
        a * a
    }
}

/// Euclidean length of `(dx, dy)` using the pure-Rust square root.
pub(crate) fn hypot(dx: f64, dy: f64) -> f64 {
    libm::sqrt(dx * dx + dy * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_matches_the_published_sequence_for_seed_zero() {
        let mut g = SplitMix64::new(0);
        assert_eq!(g.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(g.next_u64(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(g.next_u64(), 0x06C4_5D18_8009_454F);
    }

    #[test]
    fn unit_interval_samples_stay_in_range() {
        let mut g = SplitMix64::new(42);
        for _ in 0..10_000 {
            let v = g.next_f64();
            assert!((0.0..1.0).contains(&v));
        }
    }

    #[test]
    fn value_noise_is_pure_bounded_and_continuous() {
        let a = value_noise(7, 3.25, -4.5);
        assert_eq!(a, value_noise(7, 3.25, -4.5));
        assert_ne!(a, value_noise(8, 3.25, -4.5));
        let mut max = 0.0f64;
        for k in 0..2_000 {
            let x = k as f64 * 0.013 - 7.0;
            let v = value_noise(11, x, 1.7 * x);
            assert!((-1.0..=1.0).contains(&v));
            max = max.max((v - value_noise(11, x + 1e-6, 1.7 * x)).abs());
        }
        assert!(max < 1e-4, "noise jumps by {max}");
    }

    #[test]
    fn shaping_functions_hit_their_end_points() {
        assert_eq!(smoothstep(-1.0), 0.0);
        assert_eq!(smoothstep(2.0), 1.0);
        assert_eq!(fall_off(5.0, 10.0, 20.0), 1.0);
        assert_eq!(fall_off(25.0, 10.0, 20.0), 0.0);
        assert!((fall_off(15.0, 10.0, 20.0) - 0.5).abs() < 1e-12);
        assert_eq!(bump(1.0), 0.0);
        assert_eq!(bump(0.0), 1.0);
    }
}
