//! Small fast hasher for packed `i64` positions (fastutil `HashCommon.mix` finalizer).

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct MixHasher(u64);

impl Hasher for MixHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let h = self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let h = h ^ (h >> 32);
        h ^ (h >> 16)
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8)) ^ u64::from(b);
        }
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
    #[inline]
    fn write_i64(&mut self, v: i64) {
        self.0 = v as u64;
    }
}

pub type Build = BuildHasherDefault<MixHasher>;
pub type Map<K, V> = HashMap<K, V, Build>;
pub type Set<K> = HashSet<K, Build>;
