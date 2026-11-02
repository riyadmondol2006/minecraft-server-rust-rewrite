//! Paletted containers with vanilla-identical bit strategies and network encoding.
//!
//! `AXIS_BITS = 4` → 16³ block states, `AXIS_BITS = 2` → 4³ biomes.
//! Values are global ids (block state ids / biome registry ids).

/// Storage for one paletted container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Storage {
    Single(u16),
    /// Linear/hashmap palette. `bits` per entry, values do not span longs (vanilla SimpleBitStorage).
    Indirect {
        bits: u8,
        palette: Vec<u16>,
        data: Box<[u64]>,
    },
    /// Global palette: `bits` per entry storing global ids directly.
    Direct {
        bits: u8,
        data: Box<[u64]>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PalettedContainer<const AXIS_BITS: u32> {
    storage: Storage,
}

pub type BlockContainer = PalettedContainer<4>;
pub type BiomeContainer = PalettedContainer<2>;

#[inline]
fn ceil_log2(n: usize) -> u8 {
    if n <= 1 { 0 } else { (usize::BITS - (n - 1).leading_zeros()) as u8 }
}

#[inline]
fn longs_for(bits: u8, entries: usize) -> usize {
    if bits == 0 {
        return 0;
    }
    let per_long = 64 / bits as usize;
    entries.div_ceil(per_long)
}

/// `(64 / bits, ⌊2^32 / (64 / bits)⌋ + 1)` per bit width: word index by multiply-shift instead of
/// two integer divisions on every block read (vanilla `SimpleBitStorage` uses magic constants
/// too). Exact for indices < 2^16: the rounding error `i·e / 2^32 < 2^-16` stays below
/// `1 / per` (per ≤ 64), so the floor never crosses an integer.
const PACK: [(u32, u64); 65] = {
    let mut t = [(1u32, 0u64); 65];
    let mut b = 1;
    while b <= 64 {
        let per = 64 / b as u32;
        t[b] = (per, (1u64 << 32) / per as u64 + 1);
        b += 1;
    }
    t
};

#[inline(always)]
fn word_and_shift(bits: u8, i: usize) -> (usize, usize) {
    let (per, magic) = PACK[bits as usize];
    debug_assert!(i < 1 << 16);
    let q = ((i as u64 * magic) >> 32) as u32;
    let r = i as u32 - q * per;
    (q as usize, r as usize * bits as usize)
}

#[inline]
fn get_packed(data: &[u64], bits: u8, i: usize) -> u16 {
    let (w, shift) = word_and_shift(bits, i);
    let word = data[w];
    ((word >> shift) & ((1u64 << bits) - 1)) as u16
}

#[inline]
fn set_packed(data: &mut [u64], bits: u8, i: usize, v: u16) {
    let (wi, shift) = word_and_shift(bits, i);
    let mask = ((1u64 << bits) - 1) << shift;
    let w = &mut data[wi];
    *w = (*w & !mask) | ((v as u64) << shift);
}

impl<const AXIS_BITS: u32> PalettedContainer<AXIS_BITS> {
    pub const ENTRIES: usize = 1 << (AXIS_BITS * 3);
    const IS_BLOCKS: bool = AXIS_BITS == 4;

    /// Heap bytes held by this container (diagnostics).
    pub fn heap_bytes(&self) -> usize {
        match &self.storage {
            Storage::Single(_) => 0,
            Storage::Indirect { palette, data, .. } => palette.capacity() * 2 + data.len() * 8,
            Storage::Direct { data, .. } => data.len() * 8,
        }
    }

    pub const fn new(value: u16) -> Self {
        PalettedContainer { storage: Storage::Single(value) }
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    #[inline]
    pub const fn index(x: u32, y: u32, z: u32) -> usize {
        ((((y << AXIS_BITS) | z) << AXIS_BITS) | x) as usize
    }

    /// Global bits for the direct palette: ceil(log2(registry size)).
    pub fn global_bits(registry_size: usize) -> u8 {
        ceil_log2(registry_size)
    }

    /// Vanilla configuration: number of bits for a palette of `n` entries.
    fn bits_for_palette_len(n: usize) -> (u8, bool) {
        let b = ceil_log2(n);
        if Self::IS_BLOCKS {
            match b {
                0 => (0, false),
                1..=4 => (4, false),
                5..=8 => (b, false),
                _ => (b, true),
            }
        } else {
            match b {
                0..=3 => (b, false),
                _ => (b, true),
            }
        }
    }

    #[inline]
    pub fn get_index(&self, i: usize) -> u16 {
        match &self.storage {
            Storage::Single(v) => *v,
            Storage::Indirect { bits, palette, data } => palette[get_packed(data, *bits, i) as usize],
            Storage::Direct { bits, data } => get_packed(data, *bits, i),
        }
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32, z: u32) -> u16 {
        self.get_index(Self::index(x, y, z))
    }

    /// Set a value; `global_size` is the size of the global registry (for direct palettes).
    /// Returns the previous value.
    pub fn set_index(&mut self, i: usize, v: u16, global_size: usize) -> u16 {
        match &mut self.storage {
            Storage::Single(cur) => {
                let old = *cur;
                if old == v {
                    return old;
                }
                self.grow(&[old, v], global_size);
                self.set_index(i, v, global_size);
                old
            }
            Storage::Indirect { bits, palette, data } => {
                let old = palette[get_packed(data, *bits, i) as usize];
                if old == v {
                    return old;
                }
                let idx = match palette.iter().position(|&p| p == v) {
                    Some(p) => p,
                    None => {
                        if palette.len() < (1usize << *bits) {
                            palette.push(v);
                            palette.len() - 1
                        } else {
                            let mut pal = palette.clone();
                            pal.push(v);
                            self.grow(&pal, global_size);
                            self.set_index(i, v, global_size);
                            return old;
                        }
                    }
                };
                set_packed(data, *bits, i, idx as u16);
                old
            }
            Storage::Direct { bits, data } => {
                let old = get_packed(data, *bits, i);
                set_packed(data, *bits, i, v);
                old
            }
        }
    }

    #[inline]
    pub fn set(&mut self, x: u32, y: u32, z: u32, v: u16, global_size: usize) -> u16 {
        self.set_index(Self::index(x, y, z), v, global_size)
    }

    /// Re-encode into a larger configuration able to hold `palette` (existing values preserved).
    fn grow(&mut self, palette: &[u16], global_size: usize) {
        let values: Vec<u16> = (0..Self::ENTRIES).map(|i| self.get_index(i)).collect();
        let (bits, direct) = Self::bits_for_palette_len(palette.len());
        self.storage = if direct {
            let gb = Self::global_bits(global_size).max(bits);
            let mut data = vec![0u64; longs_for(gb, Self::ENTRIES)].into_boxed_slice();
            for (i, &v) in values.iter().enumerate() {
                set_packed(&mut data, gb, i, v);
            }
            Storage::Direct { bits: gb, data }
        } else {
            let mut data = vec![0u64; longs_for(bits, Self::ENTRIES)].into_boxed_slice();
            for (i, &v) in values.iter().enumerate() {
                let p = palette.iter().position(|&p| p == v).unwrap_or(0);
                set_packed(&mut data, bits, i, p as u16);
            }
            Storage::Indirect { bits, palette: palette.to_vec(), data }
        };
    }

    /// Build a container from a full array of values, choosing the smallest vanilla configuration.
    pub fn from_values(values: &[u16], global_size: usize) -> Self {
        assert_eq!(values.len(), Self::ENTRIES);
        let mut palette: Vec<u16> = Vec::new();
        for &v in values {
            if !palette.contains(&v) {
                palette.push(v);
                if palette.len() > 256 {
                    break;
                }
            }
        }
        if palette.len() == 1 {
            return Self::new(palette[0]);
        }
        let mut c = Self::new(values[0]);
        c.grow(&palette, global_size);
        if let Storage::Direct { bits, data } = &mut c.storage {
            for (i, &v) in values.iter().enumerate() {
                set_packed(data, *bits, i, v);
            }
        } else if let Storage::Indirect { bits, palette, data } = &mut c.storage {
            for (i, &v) in values.iter().enumerate() {
                let p = palette.iter().position(|&p| p == v).unwrap();
                set_packed(data, *bits, i, p as u16);
            }
        }
        c
    }

    /// Construct from raw parts (e.g. decoded from disk). `data` must hold `ENTRIES` values of `bits`.
    pub fn from_raw(storage: Storage) -> Self {
        PalettedContainer { storage }
    }

    pub fn to_values(&self) -> Vec<u16> {
        (0..Self::ENTRIES).map(|i| self.get_index(i)).collect()
    }

    /// Distinct values currently referenced (palette for indirect; computed for direct).
    pub fn distinct(&self) -> Vec<u16> {
        match &self.storage {
            Storage::Single(v) => vec![*v],
            Storage::Indirect { palette, .. } => palette.clone(),
            Storage::Direct { .. } => {
                let mut v = self.to_values();
                v.sort_unstable();
                v.dedup();
                v
            }
        }
    }

    pub fn fill(&mut self, v: u16) {
        self.storage = Storage::Single(v);
    }

    /// Shrink to the smallest configuration (removes unused palette entries).
    pub fn optimize(&mut self, global_size: usize) {
        let values = self.to_values();
        *self = Self::from_values(&values, global_size);
    }

    /// Count of entries for which `pred` holds.
    pub fn count(&self, mut pred: impl FnMut(u16) -> bool) -> usize {
        match &self.storage {
            Storage::Single(v) => {
                if pred(*v) {
                    Self::ENTRIES
                } else {
                    0
                }
            }
            Storage::Indirect { bits, palette, data } => {
                let hits: Vec<bool> = palette.iter().map(|&p| pred(p)).collect();
                (0..Self::ENTRIES).filter(|&i| hits[get_packed(data, *bits, i) as usize]).count()
            }
            Storage::Direct { bits, data } => (0..Self::ENTRIES).filter(|&i| pred(get_packed(data, *bits, i))).count(),
        }
    }

    /// Vanilla network encoding: bits byte, palette, fixed-size long array (no length prefix).
    pub fn write_network(&self, out: &mut Vec<u8>) {
        use crate::varint;
        match &self.storage {
            Storage::Single(v) => {
                out.push(0);
                varint::write(out, *v as i32);
            }
            Storage::Indirect { bits, palette, data } => {
                out.push(*bits);
                varint::write(out, palette.len() as i32);
                for &p in palette {
                    varint::write(out, p as i32);
                }
                for &l in data.iter() {
                    out.extend_from_slice(&l.to_be_bytes());
                }
            }
            Storage::Direct { bits, data } => {
                out.push(*bits);
                for &l in data.iter() {
                    out.extend_from_slice(&l.to_be_bytes());
                }
            }
        }
    }

    pub fn network_size(&self) -> usize {
        use crate::varint;
        match &self.storage {
            Storage::Single(v) => 1 + varint::len(*v as i32),
            Storage::Indirect { palette, data, .. } => {
                1 + varint::len(palette.len() as i32) + palette.iter().map(|&p| varint::len(p as i32)).sum::<usize>() + data.len() * 8
            }
            Storage::Direct { data, .. } => 1 + data.len() * 8,
        }
    }

    /// Disk (Anvil) representation: palette of global ids plus packed indices (`None` when the
    /// palette has a single entry). Disk bits: blocks use max(4, ceil_log2(len)), biomes
    /// ceil_log2(len) — vanilla always writes an indirect palette to disk.
    pub fn to_disk(&self) -> (Vec<u16>, Option<Vec<i64>>) {
        let palette = self.distinct();
        if palette.len() == 1 {
            return (palette, None);
        }
        let bits = if Self::IS_BLOCKS { ceil_log2(palette.len()).max(4) } else { ceil_log2(palette.len()) };
        let mut data = vec![0u64; longs_for(bits, Self::ENTRIES)];
        for i in 0..Self::ENTRIES {
            let v = self.get_index(i);
            let p = palette.iter().position(|&p| p == v).unwrap();
            set_packed(&mut data, bits, i, p as u16);
        }
        (palette, Some(data.into_iter().map(|l| l as i64).collect()))
    }

    /// Inverse of [`to_disk`]. Unknown/out-of-range indices map to `palette[0]`.
    pub fn from_disk(palette: &[u16], data: Option<&[i64]>, global_size: usize) -> Self {
        if palette.is_empty() {
            return Self::new(0);
        }
        let Some(data) = data.filter(|_| palette.len() > 1) else {
            return Self::new(palette[0]);
        };
        let bits = if Self::IS_BLOCKS { ceil_log2(palette.len()).max(4) } else { ceil_log2(palette.len()).max(1) };
        let data: Vec<u64> = data.iter().map(|&l| l as u64).collect();
        let mut values = Vec::with_capacity(Self::ENTRIES);
        for i in 0..Self::ENTRIES {
            let idx = if i / (64 / bits as usize) < data.len() { get_packed(&data, bits, i) as usize } else { 0 };
            values.push(*palette.get(idx).unwrap_or(&palette[0]));
        }
        Self::from_values(&values, global_size)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn magic_word_index_matches_division() {
        for bits in 1u8..=16 {
            let per = 64 / bits as usize;
            for i in 0..(1usize << 16) {
                assert_eq!(super::word_and_shift(bits, i), (i / per, (i % per) * bits as usize), "bits {bits} i {i}");
            }
        }
    }

    use super::*;
    const G: usize = 35723;

    #[test]
    fn grow_and_get() {
        let mut c = BlockContainer::new(0);
        for i in 0..4096usize {
            c.set_index(i, (i % 300) as u16, G);
        }
        for i in 0..4096usize {
            assert_eq!(c.get_index(i), (i % 300) as u16);
        }
        assert!(matches!(c.storage(), Storage::Direct { bits: 16, .. }));
        let (p, d) = c.to_disk();
        let back = BlockContainer::from_disk(&p, d.as_deref(), G);
        assert_eq!(back.to_values(), c.to_values());
    }

    #[test]
    fn small_palettes_use_vanilla_bits() {
        let mut c = BlockContainer::new(0);
        c.set(1, 2, 3, 5, G);
        assert!(matches!(c.storage(), Storage::Indirect { bits: 4, .. }));
        let mut b = BiomeContainer::new(0);
        b.set(0, 0, 0, 1, 64);
        assert!(matches!(b.storage(), Storage::Indirect { bits: 1, .. }));
        let mut net = Vec::new();
        b.write_network(&mut net);
        assert_eq!(net.len(), b.network_size());
        assert_eq!(&net[..4], &[1, 2, 0, 1]);
    }
}
