//! Random helpers used by structures. The random sources themselves are the shared
//! `crate::random::{Rng, WorldgenRandom}` (vanilla `RandomSource` / `WorldgenRandom`).

use crate::random::{LegacyRandom, RandomSource};
pub use crate::random::{Rng, WorldgenRandom};

/// `RandomSource.create(seed)` (a `LegacyRandomSource`).
pub fn legacy(seed: i64) -> RandomSource {
    RandomSource::Legacy(LegacyRandom::new(seed))
}

/// vanilla: `Util.shuffle` (Fisher-Yates from the end with `nextInt(i)`).
pub fn shuffle<T>(v: &mut [T], r: &mut dyn Rng) {
    let mut i = v.len();
    while i > 1 {
        let to = r.next_int_bound(i as i32) as usize;
        v.swap(i - 1, to);
        i -= 1;
    }
}

/// vanilla: `RandomSource.nextInt(origin, bound)`.
pub fn next_int_range(r: &mut dyn Rng, origin: i32, bound: i32) -> i32 {
    origin + r.next_int_bound(bound - origin)
}

/// vanilla: `Mth.nextInt(random, min, max)` (`min >= max ? min : nextInt(max - min + 1) + min`).
pub fn mth_next_int(r: &mut dyn Rng, min: i32, max: i32) -> i32 {
    if min >= max { min } else { r.next_int_bound(max - min + 1) + min }
}

/// vanilla: `Mth.randomBetweenInclusive`.
pub fn random_between_inclusive(r: &mut dyn Rng, min: i32, max_inclusive: i32) -> i32 {
    r.next_int_bound(max_inclusive - min + 1) + min
}

/// vanilla: `Mth.nextFloat(random, min, max)`.
pub fn mth_next_float(r: &mut dyn Rng, min: f32, max: f32) -> f32 {
    if min >= max { min } else { r.next_float() * (max - min) + min }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worldgen_random_legacy_matches_plain_legacy() {
        let mut a = WorldgenRandom::legacy(1234);
        let mut b = LegacyRandom::new(1234);
        for bound in [1, 2, 7, 16, 100, 1 << 20] {
            assert_eq!(a.next_int_bound(bound), b.next_int_bound(bound));
        }
        assert_eq!(Rng::next_long(&mut a), b.next_long());
        assert_eq!(Rng::next_double(&mut a).to_bits(), b.next_double().to_bits());
    }

    #[test]
    fn shuffle_matches_java_util_order() {
        // Util.shuffle over [0..5) with a fresh LegacyRandomSource(42): swap indices come from
        // nextInt(5), nextInt(4), nextInt(3), nextInt(2).
        let mut v = [0, 1, 2, 3, 4];
        let mut r = legacy(42);
        let mut probe = LegacyRandom::new(42);
        let picks: Vec<i32> = (2..=5).rev().map(|i| probe.next_int_bound(i)).collect();
        let mut expect = [0, 1, 2, 3, 4];
        for (k, i) in (2..=5).rev().enumerate() {
            expect.swap(i - 1, picks[k] as usize);
        }
        shuffle(&mut v, &mut r);
        assert_eq!(v, expect);
    }
}
