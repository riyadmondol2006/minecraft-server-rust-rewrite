//! Per-world random sequences (vanilla `RandomSequences` saved data, `RandomSequence`,
//! `MinecraftServer.getRandomSequence`): loot tables with a `random_sequence` and no explicit seed
//! draw from these Xoroshiro streams (block drops, entity drops, ...). Saved in
//! `data/minecraft/random_sequences.dat` like vanilla (`{salt, include_world_seed,
//! include_sequence_id, sequences: {id: {source: [L; lo, hi]}}}`).
//!
//! OWNERSHIP: agent C.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mc_nbt::{Compound, Tag};
use mc_worldgen::random::{PositionalRandomFactory, RandomSource, Rng, Seed128, XoroshiroRandom, mix_stafford13};
use parking_lot::Mutex;

const GOLDEN_RATIO_64: i64 = -7046029254386353131;
const SILVER_RATIO_64: i64 = 7640891576956012809;

/// vanilla `XoroshiroRandomSource` with readable state (for persistence).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqRandom {
    lo: i64,
    hi: i64,
}

impl SeqRandom {
    pub fn from_parts(lo: i64, hi: i64) -> SeqRandom {
        if (lo | hi) == 0 { SeqRandom { lo: GOLDEN_RATIO_64, hi: SILVER_RATIO_64 } } else { SeqRandom { lo, hi } }
    }
    /// vanilla `RandomSequence.createSequence(seed, key)`
    pub fn for_sequence(seed: i64, key: Option<&str>) -> SeqRandom {
        // upgradeSeedTo128bitUnmixed, xor seedForKey, then mixed()
        let mut lo = seed ^ SILVER_RATIO_64;
        let mut hi = lo.wrapping_add(GOLDEN_RATIO_64);
        if let Some(k) = key {
            let h = Seed128::from_hash_of(k);
            lo ^= h.lo;
            hi ^= h.hi;
        }
        SeqRandom::from_parts(mix_stafford13(lo), mix_stafford13(hi))
    }
    pub fn state(&self) -> (i64, i64) {
        (self.lo, self.hi)
    }
    fn next_bits(&mut self, bits: u32) -> i64 {
        ((self.next_long() as u64) >> (64 - bits)) as i64
    }
}

impl Rng for SeqRandom {
    fn next_long(&mut self) -> i64 {
        let s0 = self.lo;
        let s1 = self.hi;
        let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
        let s2 = s1 ^ s0;
        self.lo = s0.rotate_left(49) ^ s2 ^ (s2 << 21);
        self.hi = s2.rotate_left(28);
        result
    }
    fn next_int(&mut self) -> i32 {
        self.next_long() as i32
    }
    fn next_int_bound(&mut self, bound: i32) -> i32 {
        if bound <= 0 {
            return 0;
        }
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
    fn next_bool(&mut self) -> bool {
        (self.next_long() & 1) != 0
    }
    fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * 5.9604645E-8f32
    }
    fn next_double(&mut self) -> f64 {
        self.next_bits(53) as f64 * 1.1102230246251565E-16
    }
    fn next_gaussian(&mut self) -> f64 {
        // vanilla MarsagliaPolarGaussian; the cached second value is not modelled here (no loot
        // code draws gaussians)
        loop {
            let x = 2.0 * self.next_double() - 1.0;
            let y = 2.0 * self.next_double() - 1.0;
            let r2 = x * x + y * y;
            if r2 < 1.0 && r2 != 0.0 {
                return x * (-2.0 * r2.ln() / r2).sqrt();
            }
        }
    }
    fn set_seed(&mut self, seed: i64) {
        let s = Seed128::upgrade(seed);
        *self = SeqRandom::from_parts(s.lo, s.hi);
    }
    fn fork(&mut self) -> RandomSource {
        let lo = self.next_long();
        let hi = self.next_long();
        RandomSource::Xoroshiro(XoroshiroRandom::from_parts(lo, hi))
    }
    fn fork_positional(&mut self) -> PositionalRandomFactory {
        let lo = self.next_long();
        let hi = self.next_long();
        PositionalRandomFactory::Xoroshiro { lo, hi }
    }
    fn consume_count(&mut self, rounds: i32) {
        for _ in 0..rounds {
            self.next_long();
        }
    }
}

/// vanilla `RandomSequences`
#[derive(Debug)]
pub struct RandomSequences {
    pub salt: i32,
    pub include_world_seed: bool,
    pub include_sequence_id: bool,
    pub sequences: HashMap<String, SeqRandom>,
    pub dirty: bool,
}

impl Default for RandomSequences {
    fn default() -> Self {
        RandomSequences { salt: 0, include_world_seed: true, include_sequence_id: true, sequences: HashMap::new(), dirty: false }
    }
}

impl RandomSequences {
    fn create(&self, key: &str, world_seed: i64) -> SeqRandom {
        let seed = (if self.include_world_seed { world_seed } else { 0 }) ^ self.salt as i64;
        SeqRandom::for_sequence(seed, self.include_sequence_id.then_some(key))
    }
    /// vanilla `get(key, worldSeed)` (marks the data dirty, like the DirtyMarkingRandomSource)
    pub fn get(&mut self, key: &str, world_seed: i64) -> &mut SeqRandom {
        if !self.sequences.contains_key(key) {
            let r = self.create(key, world_seed);
            self.sequences.insert(key.to_owned(), r);
        }
        self.dirty = true;
        self.sequences.get_mut(key).expect("inserted")
    }
    /// vanilla `reset(key)`: the sequence restarts from its default seed on next use
    pub fn remove(&mut self, key: &str) {
        self.sequences.remove(key);
        self.dirty = true;
    }
    /// vanilla `clear()`; returns how many sequences there were
    pub fn clear(&mut self) -> usize {
        let n = self.sequences.len();
        self.sequences.clear();
        self.dirty = true;
        n
    }
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("salt".into(), Tag::Int(self.salt));
        c.insert("include_world_seed".into(), Tag::Byte(self.include_world_seed as i8));
        c.insert("include_sequence_id".into(), Tag::Byte(self.include_sequence_id as i8));
        let mut seqs = Compound::new();
        let mut keys: Vec<&String> = self.sequences.keys().collect();
        keys.sort();
        for k in keys {
            let (lo, hi) = self.sequences[k].state();
            let mut s = Compound::new();
            s.insert("source".into(), Tag::LongArray(vec![lo, hi]));
            seqs.insert(k.clone(), Tag::Compound(s));
        }
        c.insert("sequences".into(), Tag::Compound(seqs));
        c
    }
    pub fn from_nbt(c: &Compound) -> RandomSequences {
        let mut r = RandomSequences {
            salt: c.get("salt").and_then(|v| v.as_i32()).unwrap_or(0),
            include_world_seed: c.get("include_world_seed").and_then(|v| v.as_bool()).unwrap_or(true),
            include_sequence_id: c.get("include_sequence_id").and_then(|v| v.as_bool()).unwrap_or(true),
            ..Default::default()
        };
        if let Some(Tag::Compound(s)) = c.get("sequences") {
            for (k, v) in s {
                let src = v.as_compound().and_then(|v| v.get("source"));
                let longs: Option<Vec<i64>> = match src {
                    Some(Tag::LongArray(a)) => Some(a.clone()),
                    Some(Tag::List(l)) => l.iter().map(|t| t.as_i64()).collect(),
                    _ => None,
                };
                if let Some(l) = longs
                    && l.len() == 2
                {
                    r.sequences.insert(mc_registry::qualified(k), SeqRandom::from_parts(l[0], l[1]));
                }
            }
        }
        r
    }
}

struct State {
    seqs: RandomSequences,
    world_seed: i64,
    file: Option<PathBuf>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn file_of(world: &Path) -> PathBuf {
    world.join("data").join("minecraft").join("random_sequences.dat")
}

/// Load the world's random sequences (call once at startup).
pub fn load(world: &Path, world_seed: i64) {
    let file = file_of(world);
    let seqs = if file.exists() {
        match mc_anvil::read_gzip_nbt(&file) {
            Ok(c) => match c.get("data").and_then(|d| d.as_compound()) {
                Some(d) => RandomSequences::from_nbt(d),
                None => RandomSequences::default(),
            },
            Err(e) => {
                tracing::error!("could not read {}: {e}; random sequences start fresh (file kept)", file.display());
                RandomSequences::default()
            }
        }
    } else {
        RandomSequences::default()
    };
    *STATE.lock() = Some(State { seqs, world_seed, file: Some(file) });
}

/// Save if dirty (autosave / stop).
pub fn save(sync: bool) {
    let mut g = STATE.lock();
    let Some(st) = g.as_mut() else { return };
    if !st.seqs.dirty {
        return;
    }
    let Some(f) = st.file.clone() else { return };
    let mut root = Compound::new();
    root.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
    root.insert("data".into(), Tag::Compound(st.seqs.to_nbt()));
    if let Some(parent) = f.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match mc_anvil::write_gzip_nbt(&f, &root, sync, true) {
        Ok(()) => st.seqs.dirty = false,
        Err(e) => tracing::error!("could not save {}: {e}", f.display()),
    }
}

/// Run `f` with the world's sequence `key` (vanilla `server.getRandomSequence(key)`); without a
/// loaded world (tests) a fresh in-memory store with seed 0 is used.
pub fn with_sequence<R>(key: &str, f: impl FnOnce(&mut SeqRandom) -> R) -> R {
    let mut g = STATE.lock();
    let st = g.get_or_insert_with(|| State { seqs: RandomSequences::default(), world_seed: 0, file: None });
    let seed = st.world_seed;
    f(st.seqs.get(key, seed))
}

/// `/random reset` support: replace the sequence state.
pub fn with_store<R>(f: impl FnOnce(&mut RandomSequences, i64) -> R) -> R {
    let mut g = STATE.lock();
    let st = g.get_or_insert_with(|| State { seqs: RandomSequences::default(), world_seed: 0, file: None });
    let seed = st.world_seed;
    st.seqs.dirty = true;
    f(&mut st.seqs, seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut r = RandomSequences::default();
        let a = r.get("minecraft:blocks/stone", 42).next_long();
        let saved = RandomSequences::from_nbt(&r.to_nbt());
        let mut fresh = RandomSequences::default();
        let b = fresh.get("minecraft:blocks/stone", 42).next_long();
        assert_eq!(a, b, "same seed + key → same first value");
        assert_eq!(saved.sequences["minecraft:blocks/stone"], r.sequences["minecraft:blocks/stone"]);
    }
}
