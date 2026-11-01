//! Component hashes for `HashedStack` matching (vanilla `HashOps.CRC32C_INSTANCE` applied to
//! the component's persistent codec, `ServerPlayer` container synchronizer).
//!
//! The hash is computed from our stored persistent NBT, which mirrors the codec's structure.
//! Only shapes where that mapping is unambiguous are hashed (NbtOps writes booleans as bytes
//! and collapses numeric lists into arrays, which HashOps does not); for others `None` is
//! returned and the caller treats the client's prediction as stale and resends the slot
//! (vanilla's behaviour on a mismatch), so a missing hash never corrupts state.
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot / commands / advancements).

use mc_nbt::{Compound, Tag};

use super::components::{Codec, codec_of};
use super::{ComponentValue, component_type_name};

/// CRC-32C (Castagnoli), as Guava `Hashing.crc32c()`.
pub fn crc32c(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0x82F6_3B78 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut crc = !0u32;
    for b in data {
        crc = t[((crc ^ *b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// A HashOps value: the 4 CRC bytes (Guava `HashCode.asBytes`, little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct H(u32);

impl H {
    fn bytes(self) -> [u8; 4] {
        self.0.to_le_bytes()
    }
}

fn h(data: &[u8]) -> H {
    H(crc32c(data))
}

fn h_int(v: i32) -> H {
    let mut b = vec![8u8];
    b.extend_from_slice(&v.to_le_bytes());
    h(&b)
}
fn h_float(v: f32) -> H {
    let mut b = vec![10u8];
    b.extend_from_slice(&v.to_bits().to_le_bytes());
    h(&b)
}
fn h_bool(v: bool) -> H {
    h(&[13, v as u8])
}
/// vanilla: createString — tag, UTF-16 length, then each char (Guava putUnencodedChars, LE)
fn h_string(s: &str) -> H {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut b = Vec::with_capacity(5 + units.len() * 2);
    b.push(12);
    b.extend_from_slice(&(units.len() as i32).to_le_bytes());
    for u in units {
        b.extend_from_slice(&u.to_le_bytes());
    }
    h(&b)
}
/// vanilla: hashMap — entries sorted by (key hash, value hash) as unsigned longs
fn h_map(mut entries: Vec<(H, H)>) -> H {
    entries.sort_by_key(|(k, v)| (k.0 as u64, v.0 as u64));
    let mut b = vec![2u8];
    for (k, v) in entries {
        b.extend_from_slice(&k.bytes());
        b.extend_from_slice(&v.bytes());
    }
    b.push(3);
    h(&b)
}
fn h_list(items: Vec<H>) -> H {
    let mut b = vec![4u8];
    for i in items {
        b.extend_from_slice(&i.bytes());
    }
    b.push(5);
    h(&b)
}

/// Text component style fields that `ComponentSerialization` encodes with `Codec.BOOL`.
const TEXT_BOOLS: &[&str] = &["bold", "italic", "underlined", "strikethrough", "obfuscated", "interpret"];

/// Hash of a text component in persistent form (string = plain literal, or a compound).
fn h_text(t: &Tag) -> Option<H> {
    match t {
        Tag::String(s) => Some(h_string(s)),
        Tag::Compound(c) => {
            let mut e = Vec::with_capacity(c.len());
            for (k, v) in c {
                let vh = if TEXT_BOOLS.contains(&k.as_str()) {
                    h_bool(v.as_bool()?)
                } else if k == "extra" || k == "with" {
                    let items = super::components_list(v)?;
                    h_list(items.iter().map(h_text).collect::<Option<Vec<_>>>()?)
                } else {
                    match v {
                        Tag::String(s) => h_string(s),
                        Tag::Int(i) => h_int(*i),
                        _ => return None, // events, nested objects: not hashed here
                    }
                };
                e.push((h_string(k), vh));
            }
            Some(h_map(e))
        }
        _ => None,
    }
}

fn h_compound_of(c: &Compound, f: impl Fn(&Tag) -> Option<H>) -> Option<H> {
    let mut e = Vec::with_capacity(c.len());
    for (k, v) in c {
        e.push((h_string(k), f(v)?));
    }
    Some(h_map(e))
}

/// `HashedPatchMap` hash of one component value, if computable.
pub fn component_hash(type_id: i32, value: &ComponentValue) -> Option<i32> {
    let ComponentValue::Nbt(t) = value else { return None };
    let name = component_type_name(type_id)?;
    let r = match codec_of(name)? {
        Codec::VarInt | Codec::Int => h_int(t.as_i32()?),
        Codec::Unit => h_map(Vec::new()),
        Codec::Bool => h_bool(t.as_bool()?),
        Codec::Float => h_float(t.as_f64()? as f32),
        Codec::Str | Codec::Enum(_) => h_string(t.as_str()?),
        Codec::Lore => h_list(super::components_list(t)?.iter().map(h_text).collect::<Option<Vec<_>>>()?),
        Codec::Enchantments => h_compound_of(t.as_compound()?, |v| v.as_i32().map(h_int))?,
        Codec::StringMap => h_compound_of(t.as_compound()?, |v| v.as_str().map(h_string))?,
        Codec::Nbt if matches!(name, "minecraft:custom_name" | "minecraft:item_name") => h_text(t)?,
        _ => return None,
    };
    Some(r.0 as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32c_known_vector() {
        // RFC 3720 test vector: CRC-32C("123456789") = 0xE3069283
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(crc32c(b""), 0);
    }

    #[test]
    fn hashes_are_stable_and_distinct() {
        let dmg = crate::item::component_type_id("minecraft:damage").unwrap();
        let a = component_hash(dmg, &ComponentValue::Nbt(Tag::Int(1))).unwrap();
        let b = component_hash(dmg, &ComponentValue::Nbt(Tag::Int(2))).unwrap();
        assert_ne!(a, b);
        assert_eq!(a, component_hash(dmg, &ComponentValue::Nbt(Tag::Int(1))).unwrap());
        // HashOps.createInt(1) = crc32c([8, 1, 0, 0, 0])
        assert_eq!(a as u32, crc32c(&[8, 1, 0, 0, 0]));
        let trim = crate::item::component_type_id("minecraft:trim").unwrap();
        assert_eq!(component_hash(trim, &ComponentValue::Nbt(Tag::Compound(Compound::new()))), None);
    }
}
