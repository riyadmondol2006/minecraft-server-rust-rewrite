//! Vanilla random sources: `LegacyRandomSource` (java.util.Random LCG), `XoroshiroRandomSource`
//! (Xoroshiro128++), their positional factories, and `RandomSupport` seeding helpers.

use crate::hash::md5;
use crate::mth;

pub const GOLDEN_RATIO_64: i64 = -7046029254386353131;
pub const SILVER_RATIO_64: i64 = 7640891576956012809;

/// vanilla: `RandomSupport.mixStafford13`.
#[inline]
pub fn mix_stafford13(z: i64) -> i64 {
    let z = (z ^ ((z as u64) >> 30) as i64).wrapping_mul(-4658895280553007687);
    let z = (z ^ ((z as u64) >> 27) as i64).wrapping_mul(-7723592293110705685);
    z ^ ((z as u64) >> 31) as i64
}

/// vanilla: `RandomSupport.Seed128bit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seed128 {
    pub lo: i64,
    pub hi: i64,
}

impl Seed128 {
    /// vanilla: `RandomSupport.upgradeSeedTo128bit`.
    pub fn upgrade(legacy_seed: i64) -> Seed128 {
        let lo = legacy_seed ^ SILVER_RATIO_64;
        let hi = lo.wrapping_add(GOLDEN_RATIO_64);
        Seed128 { lo: mix_stafford13(lo), hi: mix_stafford13(hi) }
    }
    /// vanilla: `RandomSupport.seedFromHashOf` (MD5 of the UTF-8 string, big-endian longs).
    pub fn from_hash_of(input: &str) -> Seed128 {
        let h = md5(input.as_bytes());
        let lo = i64::from_be_bytes(h[0..8].try_into().unwrap());
        let hi = i64::from_be_bytes(h[8..16].try_into().unwrap());
        Seed128 { lo, hi }
    }
}

/// `java.util.Random`-compatible 48-bit LCG. vanilla: `LegacyRandomSource` /
/// `SingleThreadedRandomSource` / `WorldgenRandom` (which delegates identically).
#[derive(Clone, Debug)]
pub struct LegacyRandom {
    seed: i64,
    next_next_gaussian: Option<f64>,
}

const MULTIPLIER: i64 = 25214903917;
const INCREMENT: i64 = 11;
const MODULUS_MASK: i64 = (1 << 48) - 1;

impl LegacyRandom {
    pub fn new(seed: i64) -> Self {
        LegacyRandom { seed: (seed ^ MULTIPLIER) & MODULUS_MASK, next_next_gaussian: None }
    }
    pub fn set_seed(&mut self, seed: i64) {
        self.seed = (seed ^ MULTIPLIER) & MODULUS_MASK;
        self.next_next_gaussian = None;
    }
    #[inline]
    pub fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(INCREMENT) & MODULUS_MASK;
        (self.seed >> (48 - bits)) as i32
    }
    #[inline]
    pub fn next_int(&mut self) -> i32 {
        self.next(32)
    }
    /// vanilla: `BitRandomSource.nextInt(int)`.
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if bound & (bound - 1) == 0 {
            return ((bound as i64).wrapping_mul(self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let modulo = sample % bound;
            if sample.wrapping_sub(modulo).wrapping_add(bound - 1) >= 0 {
                return modulo;
            }
        }
    }
    pub fn next_long(&mut self) -> i64 {
        let upper = self.next(32) as i64;
        let lower = self.next(32) as i64;
        (upper << 32).wrapping_add(lower)
    }
    pub fn next_bool(&mut self) -> bool {
        self.next(1) != 0
    }
    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.9604645E-8f32
    }
    pub fn next_double(&mut self) -> f64 {
        let upper = self.next(26) as i64;
        let lower = self.next(27) as i64;
        ((upper << 27) + lower) as f64 * 1.1102230246251565E-16
    }
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(g) = self.next_next_gaussian.take() {
            return g;
        }
        loop {
            let x = 2.0 * self.next_double() - 1.0;
            let y = 2.0 * self.next_double() - 1.0;
            let r2 = x * x + y * y;
            if r2 < 1.0 && r2 != 0.0 {
                let m = (-2.0 * r2.ln() / r2).sqrt();
                self.next_next_gaussian = Some(y * m);
                return x * m;
            }
        }
    }
    /// vanilla: `RandomSource.consumeCount` (default: `nextInt()` per round).
    pub fn consume_count(&mut self, rounds: i32) {
        for _ in 0..rounds {
            self.next_int();
        }
    }
    pub fn fork_positional(&mut self) -> PositionalRandomFactory {
        PositionalRandomFactory::Legacy { seed: self.next_long() }
    }
}

/// vanilla: `Xoroshiro128PlusPlus` + `XoroshiroRandomSource`.
#[derive(Clone, Debug)]
pub struct XoroshiroRandom {
    lo: i64,
    hi: i64,
    next_next_gaussian: Option<f64>,
}

impl XoroshiroRandom {
    pub fn new(seed: i64) -> Self {
        let s = Seed128::upgrade(seed);
        Self::from_parts(s.lo, s.hi)
    }
    pub fn from_seed128(s: Seed128) -> Self {
        Self::from_parts(s.lo, s.hi)
    }
    pub fn from_parts(lo: i64, hi: i64) -> Self {
        let (lo, hi) = if (lo | hi) == 0 { (GOLDEN_RATIO_64, SILVER_RATIO_64) } else { (lo, hi) };
        XoroshiroRandom { lo, hi, next_next_gaussian: None }
    }
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        let s0 = self.lo;
        let s1 = self.hi;
        let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
        let s2 = s1 ^ s0;
        self.lo = s0.rotate_left(49) ^ s2 ^ (s2 << 21);
        self.hi = s2.rotate_left(28);
        result
    }
    #[inline]
    pub fn next_int(&mut self) -> i32 {
        self.next_long() as i32
    }
    /// vanilla: `XoroshiroRandomSource.nextInt(int)` (Lemire's unbiased multiply-shift).
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        let mut mult = (self.next_int() as u32 as i64).wrapping_mul(bound as i64);
        let mut frac = mult & 0xFFFF_FFFF;
        if frac < bound as i64 {
            let threshold = ((!bound).wrapping_add(1) as u32 % bound as u32) as i64;
            while frac < threshold {
                mult = (self.next_int() as u32 as i64).wrapping_mul(bound as i64);
                frac = mult & 0xFFFF_FFFF;
            }
        }
        (mult >> 32) as i32
    }
    pub fn next_bool(&mut self) -> bool {
        (self.next_long() & 1) != 0
    }
    #[inline]
    fn next_bits(&mut self, bits: u32) -> i64 {
        ((self.next_long() as u64) >> (64 - bits)) as i64
    }
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * 5.9604645E-8f32
    }
    pub fn next_double(&mut self) -> f64 {
        self.next_bits(53) as f64 * 1.1102230246251565E-16
    }
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(g) = self.next_next_gaussian.take() {
            return g;
        }
        loop {
            let x = 2.0 * self.next_double() - 1.0;
            let y = 2.0 * self.next_double() - 1.0;
            let r2 = x * x + y * y;
            if r2 < 1.0 && r2 != 0.0 {
                let m = (-2.0 * r2.ln() / r2).sqrt();
                self.next_next_gaussian = Some(y * m);
                return x * m;
            }
        }
    }
    pub fn consume_count(&mut self, rounds: i32) {
        for _ in 0..rounds {
            self.next_long();
        }
    }
    pub fn fork_positional(&mut self) -> PositionalRandomFactory {
        let lo = self.next_long();
        let hi = self.next_long();
        PositionalRandomFactory::Xoroshiro { lo, hi }
    }
}

/// A vanilla `RandomSource` of either algorithm.
#[derive(Clone, Debug)]
pub enum RandomSource {
    Legacy(LegacyRandom),
    Xoroshiro(XoroshiroRandom),
}

macro_rules! dispatch {
    ($self:ident, $r:ident => $e:expr) => {
        match $self {
            RandomSource::Legacy($r) => $e,
            RandomSource::Xoroshiro($r) => $e,
        }
    };
}

impl RandomSource {
    /// vanilla: `WorldgenRandom.Algorithm.newInstance`.
    pub fn new(legacy: bool, seed: i64) -> Self {
        if legacy {
            RandomSource::Legacy(LegacyRandom::new(seed))
        } else {
            RandomSource::Xoroshiro(XoroshiroRandom::new(seed))
        }
    }
    #[inline]
    pub fn next_int(&mut self) -> i32 {
        dispatch!(self, r => r.next_int())
    }
    #[inline]
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        dispatch!(self, r => r.next_int_bound(bound))
    }
    /// vanilla: `RandomSource.nextIntBetweenInclusive`.
    pub fn next_int_between_inclusive(&mut self, min: i32, max_inclusive: i32) -> i32 {
        self.next_int_bound(max_inclusive - min + 1) + min
    }
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        dispatch!(self, r => r.next_long())
    }
    #[inline]
    pub fn next_bool(&mut self) -> bool {
        dispatch!(self, r => r.next_bool())
    }
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        dispatch!(self, r => r.next_float())
    }
    #[inline]
    pub fn next_double(&mut self) -> f64 {
        dispatch!(self, r => r.next_double())
    }
    pub fn next_gaussian(&mut self) -> f64 {
        dispatch!(self, r => r.next_gaussian())
    }
    pub fn consume_count(&mut self, rounds: i32) {
        dispatch!(self, r => r.consume_count(rounds))
    }
    pub fn fork_positional(&mut self) -> PositionalRandomFactory {
        dispatch!(self, r => r.fork_positional())
    }
    /// vanilla: `RandomSource.fork`.
    pub fn fork(&mut self) -> RandomSource {
        match self {
            RandomSource::Legacy(r) => RandomSource::Legacy(LegacyRandom::new(r.next_long())),
            RandomSource::Xoroshiro(r) => {
                let lo = r.next_long();
                let hi = r.next_long();
                RandomSource::Xoroshiro(XoroshiroRandom::from_parts(lo, hi))
            }
        }
    }
}

/// vanilla: `PositionalRandomFactory` (legacy and xoroshiro variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionalRandomFactory {
    Legacy { seed: i64 },
    Xoroshiro { lo: i64, hi: i64 },
}

impl PositionalRandomFactory {
    #[inline]
    pub fn at(&self, x: i32, y: i32, z: i32) -> RandomSource {
        let pos = mth::get_seed(x, y, z);
        match *self {
            PositionalRandomFactory::Legacy { seed } => RandomSource::Legacy(LegacyRandom::new(pos ^ seed)),
            PositionalRandomFactory::Xoroshiro { lo, hi } => {
                RandomSource::Xoroshiro(XoroshiroRandom::from_parts(pos ^ lo, hi))
            }
        }
    }
    pub fn from_hash_of(&self, name: &str) -> RandomSource {
        match *self {
            PositionalRandomFactory::Legacy { seed } => {
                RandomSource::Legacy(LegacyRandom::new(mth::java_string_hash(name) as i64 ^ seed))
            }
            PositionalRandomFactory::Xoroshiro { lo, hi } => {
                let s = Seed128::from_hash_of(name);
                RandomSource::Xoroshiro(XoroshiroRandom::from_parts(s.lo ^ lo, s.hi ^ hi))
            }
        }
    }
    pub fn from_seed(&self, seed: i64) -> RandomSource {
        match *self {
            PositionalRandomFactory::Legacy { .. } => RandomSource::Legacy(LegacyRandom::new(seed)),
            PositionalRandomFactory::Xoroshiro { lo, hi } => {
                RandomSource::Xoroshiro(XoroshiroRandom::from_parts(seed ^ lo, seed ^ hi))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_util_random_compat() {
        // new java.util.Random(42): nextInt() = -1170105035, nextInt(10) = 3 (for a fresh instance).
        let mut r = LegacyRandom::new(42);
        assert_eq!(r.next_int(), -1170105035);
        let mut r = LegacyRandom::new(42);
        assert_eq!(r.next_int_bound(10), 0);
        let mut r = LegacyRandom::new(0);
        assert_eq!(r.next_long(), -4962768465676381896);
        let mut r = LegacyRandom::new(0);
        assert_eq!(r.next_double(), 0.730967787376657);
    }
}
