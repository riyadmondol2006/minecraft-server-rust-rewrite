//! Data-pack JSON → persistent NBT for component values (what vanilla gets by decoding the JSON
//! with the component's `Codec` and re-encoding it with `NbtOps`).
//!
//! Numbers need the codec's type: JSON has one number type, NBT has six. Fields whose codec is
//! `Codec.FLOAT`/`DOUBLE`/`LONG`/`BOOL` are listed per component in [`numeric_kind`]; everything
//! else uses `Int` for integral values and `Float` for fractional ones. Vanilla readers accept
//! any numeric tag for numeric fields (`NbtOps.getNumberValue`), so a wrongly-typed number would
//! still load in vanilla; predicates compare numbers by value ([`nbt_eq`]).
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Num {
    Int,
    Float,
    Double,
    Long,
    Byte,
    Bool,
}

/// Number type of field `path` (dot-separated, list levels omitted) inside component `name`.
fn numeric_kind(name: &str, path: &str) -> Option<Num> {
    use Num::*;
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    Some(match (n, path) {
        ("food", "saturation") => Float,
        ("food", "can_always_eat") => Bool,
        ("consumable", "consume_seconds") | ("consumable", "on_consume_effects.probability") => Float,
        ("consumable", "has_consume_particles") => Bool,
        ("use_cooldown", "seconds") => Float,
        ("use_remainder", _) => return None,
        ("tool", "default_mining_speed") | ("tool", "rules.speed") => Float,
        ("tool", "rules.correct_for_drops") | ("tool", "can_destroy_blocks_in_creative") => Bool,
        ("attribute_modifiers", "amount") | ("attribute_modifiers", "modifiers.amount") => Double,
        ("weapon", "disable_blocking_for_seconds") => Float,
        ("blocks_attacks", "block_delay_seconds") | ("blocks_attacks", "disable_cooldown_scale") => Float,
        ("blocks_attacks", "damage_reductions.base") | ("blocks_attacks", "damage_reductions.factor") => Float,
        ("blocks_attacks", "damage_reductions.horizontal_blocking_angle") => Float,
        ("blocks_attacks", "item_damage.threshold") | ("blocks_attacks", "item_damage.base") | ("blocks_attacks", "item_damage.factor") => {
            Float
        }
        ("potion_duration_scale", "") | ("minimum_attack_charge", "") => Float,
        ("enchantment_glint_override", "") => Bool,
        ("potion_contents", "custom_effects.ambient")
        | ("potion_contents", "custom_effects.show_particles")
        | ("potion_contents", "custom_effects.show_icon") => Bool,
        ("potion_contents", "custom_effects.amplifier") => Byte,
        ("map_decorations", "x") | ("map_decorations", "z") => Double,
        ("map_decorations", "rotation") => Float,
        ("lodestone_tracker", "tracked") => Bool,
        ("fireworks", "flight_duration") => Byte,
        ("firework_explosion", "has_trail") | ("firework_explosion", "has_twinkle") => Bool,
        ("fireworks", "explosions.has_trail") | ("fireworks", "explosions.has_twinkle") => Bool,
        ("written_book_content", "resolved") => Bool,
        ("kinetic_weapon", _) | ("piercing_weapon", _) | ("swing_animation", _) | ("attack_range", _) | ("use_effects", _) => {
            return numeric_default_float(path);
        }
        ("death_protection", "death_effects.probability") => Float,
        ("equippable", "dispensable")
        | ("equippable", "swappable")
        | ("equippable", "damage_on_hurt")
        | ("equippable", "equip_on_interact") => Bool,
        ("equippable", "can_be_sheared") => Bool,
        ("trim", "show_in_tooltip") => Bool,
        ("profile", "id") => return None,
        _ => return None,
    })
}

/// Components whose numeric fields are mostly floats (fractional or not).
fn numeric_default_float(path: &str) -> Option<Num> {
    if path.ends_with("ticks") || path.ends_with("_ticks") || path.contains("damage_per") || path == "max_reach_count" {
        Some(Num::Int)
    } else if path.starts_with("can_") || path.starts_with("is_") || path == "dismount" {
        Some(Num::Bool)
    } else {
        Some(Num::Float)
    }
}

/// Convert a component's JSON value (`name` = component type) to its persistent NBT form.
pub fn component_json_to_nbt(name: &str, v: &Value) -> Tag {
    convert(v, &|path: &str| numeric_kind(name, path), "")
}

/// Generic JSON → NBT (no type hints): integral → Int (Long if out of range), fractional →
/// Double (vanilla `JsonOps` → `NbtOps` conversion of an untyped number), bool → Byte.
pub fn json_to_nbt(v: &Value) -> Tag {
    convert(v, &|_| None, "")
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_owned() } else { format!("{path}.{key}") }
}

fn convert(v: &Value, hint: &dyn Fn(&str) -> Option<Num>, path: &str) -> Tag {
    match v {
        Value::Null => Tag::Compound(Compound::new()),
        Value::Bool(b) => Tag::Byte(*b as i8),
        Value::Number(n) => {
            let kind = hint(path);
            let f = n.as_f64().unwrap_or(0.0);
            match kind {
                Some(Num::Float) => Tag::Float(f as f32),
                Some(Num::Double) => Tag::Double(f),
                Some(Num::Long) => Tag::Long(n.as_i64().unwrap_or(f as i64)),
                Some(Num::Byte) | Some(Num::Bool) => Tag::Byte(n.as_i64().unwrap_or(f as i64) as i8),
                Some(Num::Int) => Tag::Int(n.as_i64().map(|x| x as i32).unwrap_or(f as i32)),
                None => match n.as_i64() {
                    Some(i) if i32::try_from(i).is_ok() => Tag::Int(i as i32),
                    Some(i) => Tag::Long(i),
                    None if hint_is_default(path) => Tag::Float(f as f32),
                    None => Tag::Double(f),
                },
            }
        }
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(a) => Tag::List(List::from_tags(a.iter().map(|e| convert(e, hint, path)).collect())),
        Value::Object(o) => {
            let mut c = Compound::new();
            for (k, e) in o {
                c.insert(k.clone(), convert(e, hint, &join(path, k)));
            }
            Tag::Compound(c)
        }
    }
}

/// Fractional numbers in component values default to `Float` (most component codecs use
/// `Codec.FLOAT`); generic conversion ([`json_to_nbt`]) keeps `Double`.
fn hint_is_default(_path: &str) -> bool {
    true
}

/// NBT → JSON (vanilla `NbtOps` → `JsonOps`): numbers become JSON numbers, byte arrays/int
/// arrays/long arrays become arrays, wrapped heterogeneous list elements are unwrapped.
pub fn nbt_to_json(t: &Tag) -> Value {
    match t {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => serde_json::Number::from_f64(*v as f64).map(Value::Number).unwrap_or(Value::Null),
        Tag::Double(v) => serde_json::Number::from_f64(*v).map(Value::Number).unwrap_or(Value::Null),
        Tag::ByteArray(v) => Value::Array(v.iter().map(|x| Value::from(*x)).collect()),
        Tag::IntArray(v) => Value::Array(v.iter().map(|x| Value::from(*x)).collect()),
        Tag::LongArray(v) => Value::Array(v.iter().map(|x| Value::from(*x)).collect()),
        Tag::String(s) => Value::String(s.clone()),
        Tag::List(l) => Value::Array(l.iter().map(|e| nbt_to_json(&super::unwrap_list_element(e))).collect()),
        Tag::Compound(c) => Value::Object(c.iter().map(|(k, v)| (k.clone(), nbt_to_json(v))).collect()),
    }
}

/// Structural equality where numbers compare by value (any numeric tag types) and strings,
/// compounds and lists compare exactly (order-sensitive lists, order-insensitive compounds).
pub fn nbt_eq(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Compound(x), Tag::Compound(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| nbt_eq(v, w))),
        (Tag::List(x), Tag::List(y)) => {
            x.len() == y.len()
                && x.iter().zip(y.iter()).all(|(p, q)| nbt_eq(&super::unwrap_list_element(p), &super::unwrap_list_element(q)))
        }
        (Tag::String(x), Tag::String(y)) => x == y,
        (Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_), _) | (_, Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_)) => {
            array_elems(a).is_some() && array_elems(a) == array_elems(b)
        }
        _ => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => {
                // integral tags compare exactly as integers (no precision loss for longs)
                match (a.as_i64(), b.as_i64(), is_integral(a) && is_integral(b)) {
                    (Some(p), Some(q), true) => p == q,
                    _ => x == y,
                }
            }
            _ => a == b,
        },
    }
}

fn is_integral(t: &Tag) -> bool {
    matches!(t, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_))
}

fn array_elems(t: &Tag) -> Option<Vec<i64>> {
    match t {
        Tag::ByteArray(v) => Some(v.iter().map(|x| *x as i64).collect()),
        Tag::IntArray(v) => Some(v.iter().map(|x| *x as i64).collect()),
        Tag::LongArray(v) => Some(v.clone()),
        Tag::List(l) => l.iter().map(|e| e.as_i64()).collect(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn typed_fields() {
        let food = component_json_to_nbt("minecraft:food", &json!({"nutrition": 4, "saturation": 2, "can_always_eat": true}));
        let c = food.as_compound().unwrap();
        assert_eq!(c.get("nutrition"), Some(&Tag::Int(4)));
        assert_eq!(c.get("saturation"), Some(&Tag::Float(2.0)));
        assert_eq!(c.get("can_always_eat"), Some(&Tag::Byte(1)));
        let ench = component_json_to_nbt("minecraft:enchantments", &json!({"minecraft:sharpness": 3}));
        assert_eq!(ench.as_compound().unwrap().get("minecraft:sharpness"), Some(&Tag::Int(3)));
    }

    #[test]
    fn numeric_equality() {
        assert!(nbt_eq(&Tag::Int(3), &Tag::Byte(3)));
        assert!(nbt_eq(&Tag::Float(0.5), &Tag::Double(0.5)));
        assert!(!nbt_eq(&Tag::String("3".into()), &Tag::Int(3)));
        let a = json_to_nbt(&json!({"a": [1, 2], "b": "x"}));
        let b = json_to_nbt(&json!({"b": "x", "a": [1, 2]}));
        assert!(nbt_eq(&a, &b));
    }
}
