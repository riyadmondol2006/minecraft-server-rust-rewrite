//! Fast deterministic hasher for chunk-position keys. `Level::get_block` (every block read of
//! the game logic) and the per-tick pipeline scans look chunks up 10^5..10^6 times per tick;
//! SipHash cost ≈ 19 ns per lookup (gameplay-B measurement: ~50 % of a 10k-component redstone
//! tick), this one ≈ 3 ns. Keys are server-chosen (player view squares, world-border bounded),
//! so no randomization is needed; maps with client-chosen keys keep a randomized hasher.

use std::hash::{BuildHasherDefault, Hasher};

const K: u64 = 0x9E37_79B9_7F4A_7C15;

/// Multiplicative hasher: each integer write is folded in with a multiply, `finish` mixes the
/// high bits down (hashbrown takes the bucket from the low bits and the tag from the top 7).
#[derive(Default, Clone, Copy)]
pub struct PosHasher(u64);

impl PosHasher {
    #[inline]
    fn add(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(29) ^ v).wrapping_mul(K);
    }
}

impl Hasher for PosHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let h = self.0 ^ (self.0 >> 31);
        let h = h.wrapping_mul(K);
        h ^ (h >> 32)
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(u64::from(b));
        }
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.add(u64::from(v));
    }
    #[inline]
    fn write_i32(&mut self, v: i32) {
        self.add(u64::from(v as u32));
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }
    #[inline]
    fn write_i64(&mut self, v: i64) {
        self.add(v as u64);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }
}

pub type BuildPosHasher = BuildHasherDefault<PosHasher>;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::hash::{BuildHasher, Hash};

    use mc_world::ChunkPos;

    use super::*;

    fn hash<T: Hash>(v: &T) -> u64 {
        BuildPosHasher::default().hash_one(v)
    }

    #[test]
    fn grid_keys_spread_over_buckets_and_tags() {
        // a view-distance-64 square around a far-away origin
        let keys: Vec<ChunkPos> = (-64..=64).flat_map(|z| (-64..=64).map(move |x| ChunkPos::new(1_000_000 + x, -20 + z))).collect();
        let hashes: HashSet<u64> = keys.iter().map(hash).collect();
        assert_eq!(hashes.len(), keys.len(), "no full collisions");
        // low 14 bits (bucket index of a 16k table): no bucket overfull
        let mut buckets = vec![0u32; 1 << 14];
        let mut tags = [0u32; 128];
        for k in &keys {
            let h = hash(k);
            buckets[(h & ((1 << 14) - 1)) as usize] += 1;
            tags[(h >> 57) as usize] += 1;
        }
        let worst = *buckets.iter().max().unwrap();
        assert!(worst <= 8, "worst bucket holds {worst} of {} keys", keys.len());
        let (lo, hi) = (*tags.iter().min().unwrap(), *tags.iter().max().unwrap());
        let mean = keys.len() as u32 / 128;
        assert!(lo > mean / 2 && hi < mean * 2, "tag spread {lo}..{hi} around {mean}");
    }

    #[test]
    fn field_order_matters() {
        assert_ne!(hash(&ChunkPos::new(1, 2)), hash(&ChunkPos::new(2, 1)));
        assert_ne!(hash(&ChunkPos::new(0, -1)), hash(&ChunkPos::new(-1, 0)));
    }
}
