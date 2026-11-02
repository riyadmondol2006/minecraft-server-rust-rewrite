//! Data-driven enchantments (vanilla `Enchantment` registry entries, `LevelBasedValue`,
//! `EnchantmentHelper`'s selection/cost logic used by loot functions, the enchanting table and
//! the anvil).
//!
//! The registry is the loaded `minecraft:enchantment` dynamic registry in vanilla order (the
//! order `listElements()` iterates, which random selection depends on). Effect components are
//! kept as JSON (`effects`); effects that need combat/projectile/mob systems are applied by
//! those systems (agent A) through the accessors here.
//!
//! OWNERSHIP: agent C.

pub mod effects;

use mc_nbt::{Compound, Tag};
use mc_worldgen::random::Rng;
use serde_json::Value;

use crate::item::ItemStack;
use crate::predicate::{IdSet, NameSet, PResult, Tags, obj, parse_id_set, parse_name_set};

/// vanilla `Enchantment.Cost`
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    pub base: i32,
    pub per_level_above_first: i32,
}

impl Cost {
    pub fn calculate(&self, level: i32) -> i32 {
        self.base.wrapping_add(self.per_level_above_first.wrapping_mul(level - 1))
    }
    fn parse(v: &Value) -> PResult<Cost> {
        let o = obj(v)?;
        let g = |k: &str| o.get(k).and_then(|x| x.as_number()).map(crate::predicate::num_i32).ok_or_else(|| format!("cost needs {k}"));
        Ok(Cost { base: g("base")?, per_level_above_first: g("per_level_above_first")? })
    }
}

/// One registry entry (vanilla `Enchantment` + `EnchantmentDefinition`).
#[derive(Clone, Debug)]
pub struct Enchantment {
    pub id: String,
    pub description: Value,
    pub supported_items: IdSet,
    pub primary_items: Option<IdSet>,
    pub weight: i32,
    pub max_level: i32,
    pub min_cost: Cost,
    pub max_cost: Cost,
    pub anvil_cost: i32,
    /// `EquipmentSlotGroup` names
    pub slots: Vec<String>,
    pub exclusive_set: NameSet,
    /// effect components (raw JSON, keyed by component type)
    pub effects: Value,
}

impl Enchantment {
    pub fn parse(id: &str, v: &Value, tags: &Tags) -> PResult<Enchantment> {
        let o = obj(v)?;
        let int = |k: &str| o.get(k).and_then(|x| x.as_number()).map(crate::predicate::num_i32).ok_or_else(|| format!("missing {k}"));
        let weight = int("weight")?;
        let max_level = int("max_level")?;
        if !(1..=1024).contains(&weight) || !(1..=255).contains(&max_level) {
            return Err("weight/max_level out of range".into());
        }
        Ok(Enchantment {
            id: id.to_owned(),
            description: o.get("description").cloned().unwrap_or(Value::Null),
            supported_items: parse_id_set(o.get("supported_items").ok_or("missing supported_items")?, "minecraft:item", tags)?,
            primary_items: o.get("primary_items").map(|p| parse_id_set(p, "minecraft:item", tags)).transpose()?,
            weight,
            max_level,
            min_cost: Cost::parse(o.get("min_cost").ok_or("missing min_cost")?)?,
            max_cost: Cost::parse(o.get("max_cost").ok_or("missing max_cost")?)?,
            anvil_cost: int("anvil_cost")?,
            slots: o
                .get("slots")
                .and_then(|s| s.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                .unwrap_or_default(),
            exclusive_set: match o.get("exclusive_set") {
                Some(e) => parse_name_set(e, "minecraft:enchantment", tags)?,
                None => NameSet::default(),
            },
            effects: o.get("effects").cloned().unwrap_or(Value::Null),
        })
    }
    pub fn min_level(&self) -> i32 {
        1
    }
    /// vanilla canEnchant: supported_items contains the item
    pub fn can_enchant(&self, s: &ItemStack) -> bool {
        !s.is_empty() && self.supported_items.contains(s.item as u32)
    }
    pub fn is_supported_item(&self, s: &ItemStack) -> bool {
        self.can_enchant(s)
    }
    /// vanilla isPrimaryItem
    pub fn is_primary_item(&self, s: &ItemStack) -> bool {
        self.is_supported_item(s) && self.primary_items.as_ref().is_none_or(|p| p.contains(s.item as u32))
    }
    /// vanilla matchingSlot(EquipmentSlot)
    pub fn matching_slot(&self, slot: &str) -> bool {
        self.slots.iter().any(|g| slot_group_contains(g, slot))
    }
    pub fn has_effect(&self, component: &str) -> bool {
        self.effects.get(component).is_some()
    }
}

/// vanilla `EquipmentSlotGroup.test(EquipmentSlot)`
pub fn slot_group_contains(group: &str, slot: &str) -> bool {
    match group {
        "any" => true,
        "hand" => matches!(slot, "mainhand" | "offhand"),
        "armor" => matches!(slot, "feet" | "legs" | "chest" | "head" | "body"),
        g => g == slot,
    }
}

/// The loaded registry.
#[derive(Clone, Debug, Default)]
pub struct Enchantments {
    pub list: Vec<Enchantment>,
}

impl Enchantments {
    pub fn load(tags: &Tags) -> (Enchantments, Vec<String>) {
        let mut list = Vec::new();
        let mut errors = Vec::new();
        for name in tags.names("minecraft:enchantment") {
            let Some(json) = tags.json("minecraft:enchantment", &name) else { continue };
            match Enchantment::parse(&name, json, tags) {
                Ok(e) => list.push(e),
                Err(e) => errors.push(format!("enchantment {name}: {e}")),
            }
        }
        (Enchantments { list }, errors)
    }
    pub fn get(&self, id: &str) -> Option<&Enchantment> {
        self.list.iter().find(|e| e.id == id)
    }
    pub fn all(&self) -> impl Iterator<Item = &Enchantment> {
        self.list.iter()
    }
    /// Resolve a holder set (in its own order) to registry entries.
    pub fn resolve<'a>(&'a self, set: &'a NameSet) -> impl Iterator<Item = &'a Enchantment> + 'a {
        set.0.iter().filter_map(|n| self.get(n))
    }
}

/// vanilla `Enchantment.areCompatible`
pub fn are_compatible(a: &Enchantment, b: &Enchantment) -> bool {
    a.id != b.id && !a.exclusive_set.contains(&b.id) && !b.exclusive_set.contains(&a.id)
}

/// vanilla `LevelBasedValue`
#[derive(Clone, Debug, PartialEq)]
pub enum LevelBasedValue {
    Constant(f32),
    Linear { base: f32, per_level_above_first: f32 },
    Clamped { value: Box<LevelBasedValue>, min: f32, max: f32 },
    Fraction { numerator: Box<LevelBasedValue>, denominator: Box<LevelBasedValue> },
    LevelsSquared { added: f32 },
    Exponent { base: Box<LevelBasedValue>, power: Box<LevelBasedValue> },
    Lookup { values: Vec<f32>, fallback: Box<LevelBasedValue> },
}

impl LevelBasedValue {
    pub fn parse(v: &Value) -> PResult<LevelBasedValue> {
        if let Some(n) = v.as_f64() {
            return Ok(LevelBasedValue::Constant(n as f32));
        }
        let o = obj(v)?;
        let f = |k: &str| o.get(k).and_then(|x| x.as_f64()).map(|x| x as f32).ok_or_else(|| format!("missing {k}"));
        let sub = |k: &str| o.get(k).ok_or_else(|| format!("missing {k}")).and_then(LevelBasedValue::parse).map(Box::new);
        let ty = o.get("type").and_then(|t| t.as_str()).ok_or("missing type")?;
        Ok(match ty.strip_prefix("minecraft:").unwrap_or(ty) {
            "constant" => LevelBasedValue::Constant(f("value")?),
            "linear" => LevelBasedValue::Linear { base: f("base")?, per_level_above_first: f("per_level_above_first")? },
            "clamped" => {
                let (min, max) = (f("min")?, f("max")?);
                if max <= min {
                    return Err(format!("Max must be larger than min, min: {min}, max: {max}"));
                }
                LevelBasedValue::Clamped { value: sub("value")?, min, max }
            }
            "fraction" => LevelBasedValue::Fraction { numerator: sub("numerator")?, denominator: sub("denominator")? },
            "levels_squared" => LevelBasedValue::LevelsSquared { added: f("added")? },
            "exponent" => LevelBasedValue::Exponent { base: sub("base")?, power: sub("power")? },
            "lookup" => LevelBasedValue::Lookup {
                values: o
                    .get("values")
                    .and_then(|v| v.as_array())
                    .ok_or("missing values")?
                    .iter()
                    .map(|x| x.as_f64().map(|x| x as f32).ok_or("values must be numbers"))
                    .collect::<Result<_, _>>()?,
                fallback: sub("fallback")?,
            },
            other => return Err(format!("unknown level based value type {other}")),
        })
    }
    pub fn calculate(&self, level: i32) -> f32 {
        match self {
            LevelBasedValue::Constant(v) => *v,
            LevelBasedValue::Linear { base, per_level_above_first } => base + per_level_above_first * (level - 1) as f32,
            LevelBasedValue::Clamped { value, min, max } => value.calculate(level).clamp(*min, *max),
            LevelBasedValue::Fraction { numerator, denominator } => {
                let d = denominator.calculate(level);
                if d == 0.0 { 0.0 } else { numerator.calculate(level) / d }
            }
            LevelBasedValue::LevelsSquared { added } => level.wrapping_mul(level) as f32 + added,
            LevelBasedValue::Exponent { base, power } => (base.calculate(level) as f64).powf(power.calculate(level) as f64) as f32,
            LevelBasedValue::Lookup { values, fallback } => {
                if level <= values.len() as i32 {
                    // vanilla: values.get(level - 1) (level < 1 would throw; enchantment levels are >= 1)
                    values.get((level - 1).max(0) as usize).copied().unwrap_or(0.0)
                } else {
                    fallback.calculate(level)
                }
            }
        }
    }
}

// ---- EnchantmentHelper ------------------------------------------------------------------------------

/// Component holding an item's enchantments (`stored_enchantments` for enchanted books).
pub fn component_type(s: &ItemStack) -> &'static str {
    if s.item_name() == "minecraft:enchanted_book" { "minecraft:stored_enchantments" } else { "minecraft:enchantments" }
}

/// vanilla getItemEnchantmentLevel (the `enchantments` component only)
pub fn item_enchantment_level(id: &str, s: &ItemStack) -> i32 {
    if s.is_empty() {
        return 0;
    }
    level_in(s.component("minecraft:enchantments").as_deref(), id)
}

pub fn level_in(t: Option<&Tag>, id: &str) -> i32 {
    let Some(c) = t.and_then(|t| t.as_compound()) else { return 0 };
    c.iter().find(|(k, _)| mc_registry::qualified(k) == id).and_then(|(_, v)| v.as_i32()).unwrap_or(0)
}

/// vanilla `EnchantmentHelper.updateEnchantments`: no-op when the item has no enchantment
/// component (vanilla returns `EMPTY` without setting anything).
pub fn update_enchantments(s: &mut ItemStack, f: impl FnOnce(&mut Vec<(String, i32)>)) {
    let ty = component_type(s);
    let Some(old) = s.component(ty).map(|t| t.into_owned()) else { return };
    let mut list: Vec<(String, i32)> = crate::predicate::enchantment_levels(Some(&old));
    f(&mut list);
    let mut c = Compound::new();
    for (k, v) in list {
        if v > 0 {
            c.insert(k, Tag::Int(v.min(255)));
        }
    }
    s.set_component(ty, Tag::Compound(c));
}

/// vanilla `ItemEnchantments.Mutable.upgrade`
pub fn upgrade(list: &mut Vec<(String, i32)>, id: &str, level: i32) {
    if level <= 0 {
        return;
    }
    let level = level.min(255);
    match list.iter_mut().find(|(k, _)| k == id) {
        Some(e) => e.1 = e.1.max(level),
        None => list.push((id.to_owned(), level)),
    }
}

/// vanilla `ItemEnchantments.Mutable.set`
pub fn set_level(list: &mut Vec<(String, i32)>, id: &str, level: i32) {
    if level <= 0 {
        list.retain(|(k, _)| k != id);
    } else {
        match list.iter_mut().find(|(k, _)| k == id) {
            Some(e) => e.1 = level.min(255),
            None => list.push((id.to_owned(), level.min(255))),
        }
    }
}

/// vanilla `EnchantmentHelper.canStoreEnchantments` (the stack has its enchantment component)
pub fn can_store_enchantments(s: &ItemStack) -> bool {
    s.has_component(component_type(s))
}

/// vanilla `EnchantmentHelper.getEnchantmentsForCrafting` (levels in component order)
pub fn enchantments_for_crafting(s: &ItemStack) -> Vec<(String, i32)> {
    crate::predicate::enchantment_levels(s.component(component_type(s)).as_deref())
}

/// vanilla `EnchantmentHelper.setEnchantments` (levels ≤ 0 dropped, ≤ 255)
pub fn set_enchantments(s: &mut ItemStack, list: &[(String, i32)]) {
    let ty = component_type(s);
    let mut c = Compound::new();
    for (k, v) in list {
        if *v > 0 {
            c.insert(k.clone(), Tag::Int((*v).min(255)));
        }
    }
    s.set_component(ty, Tag::Compound(c));
}

/// vanilla `EnchantmentHelper.hasAnyEnchantments` (enchantments or stored enchantments)
pub fn has_any_enchantments(s: &ItemStack) -> bool {
    let non_empty = |n: &str| s.component(n).and_then(|t| t.as_compound().map(|c| !c.is_empty())).unwrap_or(false);
    non_empty("minecraft:enchantments") || non_empty("minecraft:stored_enchantments")
}

/// `#minecraft:curse` membership (vanilla `EnchantmentTags.CURSE`)
pub fn is_curse(id: &str) -> bool {
    let res = crate::item::resources::get();
    res.enchantment_tags.get("minecraft:curse").is_some_and(|v| v.iter().any(|e| e == id))
}

/// vanilla `EnchantmentHelper.updateEnchantments` returning the new levels (empty when the
/// item has no enchantment component, like vanilla's `ItemEnchantments.EMPTY`).
pub fn update_enchantments_returning(s: &mut ItemStack, f: impl FnOnce(&mut Vec<(String, i32)>)) -> Vec<(String, i32)> {
    let ty = component_type(s);
    let Some(old) = s.component(ty).map(|t| t.into_owned()) else { return Vec::new() };
    let mut list: Vec<(String, i32)> = crate::predicate::enchantment_levels(Some(&old));
    f(&mut list);
    list.retain(|(_, v)| *v > 0);
    set_enchantments(s, &list);
    list
}

/// vanilla `ItemStack.enchant`
pub fn enchant(s: &mut ItemStack, id: &str, level: i32) {
    update_enchantments(s, |l| upgrade(l, id, level));
}

/// `enchantable` component value (vanilla `Enchantable.value`)
pub fn enchantable_value(s: &ItemStack) -> Option<i32> {
    let t = s.component("minecraft:enchantable")?;
    match &*t {
        Tag::Compound(c) => c.get("value").and_then(|v| v.as_i32()),
        other => other.as_i32(),
    }
}

/// vanilla `WeightedRandom.getRandomItem` (`total` = sum of weights; empty when 0)
pub fn weighted_pick<T: Clone>(rng: &mut dyn Rng, items: &[T], weight: impl Fn(&T) -> i32) -> Option<T> {
    let total: i64 = items.iter().map(|i| weight(i) as i64).sum();
    if total <= 0 {
        return None;
    }
    let total = i32::try_from(total).unwrap_or(i32::MAX);
    let mut sel = rng.next_int_bound(total);
    for it in items {
        sel -= weight(it);
        if sel < 0 {
            return Some(it.clone());
        }
    }
    None
}

/// vanilla `EnchantmentHelper.getEnchantmentCost` (enchanting table slot costs)
pub fn enchantment_cost(rng: &mut dyn Rng, slot: i32, bookcases: i32, s: &ItemStack) -> i32 {
    if enchantable_value(s).is_none() {
        return 0;
    }
    let bookcases = bookcases.min(15);
    let selected = rng.next_int_bound(8) + 1 + (bookcases >> 1) + rng.next_int_bound(bookcases + 1);
    match slot {
        0 => (selected / 3).max(1),
        1 => selected * 2 / 3 + 1,
        _ => selected.max(bookcases * 2),
    }
}

/// vanilla `getAvailableEnchantmentResults`
pub fn available_enchantment_results<'a>(value: i32, s: &ItemStack, source: &[&'a Enchantment]) -> Vec<(&'a Enchantment, i32)> {
    let is_book = s.item_name() == "minecraft:book";
    let mut out = Vec::new();
    for e in source {
        if !(e.is_primary_item(s) || is_book) {
            continue;
        }
        let mut level = e.max_level;
        while level >= e.min_level() {
            if value >= e.min_cost.calculate(level) && value <= e.max_cost.calculate(level) {
                out.push((*e, level));
                break;
            }
            level -= 1;
        }
    }
    out
}

/// vanilla `EnchantmentHelper.selectEnchantment`
pub fn select_enchantment<'a>(rng: &mut dyn Rng, s: &ItemStack, cost: i32, source: &[&'a Enchantment]) -> Vec<(&'a Enchantment, i32)> {
    let mut results = Vec::new();
    let Some(ench_value) = enchantable_value(s) else { return results };
    let mut cost = cost + 1 + rng.next_int_bound(ench_value / 4 + 1) + rng.next_int_bound(ench_value / 4 + 1);
    let span = (rng.next_float() + rng.next_float() - 1.0) * 0.15;
    cost = java_round_f32(cost as f32 + cost as f32 * span).clamp(1, i32::MAX);
    let mut available = available_enchantment_results(cost, s, source);
    if available.is_empty() {
        return results;
    }
    if let Some(first) = weighted_pick(rng, &available, |(e, _)| e.weight) {
        results.push(first);
    }
    while rng.next_int_bound(50) <= cost {
        if let Some(last) = results.last() {
            let last: &Enchantment = last.0;
            available.retain(|(e, _)| are_compatible(last, e));
        }
        if available.is_empty() {
            break;
        }
        if let Some(p) = weighted_pick(rng, &available, |(e, _)| e.weight) {
            results.push(p);
        }
        cost /= 2;
    }
    results
}

/// vanilla `EnchantmentHelper.enchantItem(random, stack, cost, source)`
pub fn enchant_item(rng: &mut dyn Rng, s: ItemStack, cost: i32, source: &[&Enchantment]) -> ItemStack {
    let list = select_enchantment(rng, &s, cost, source);
    let mut s = s;
    if s.item_name() == "minecraft:book" {
        s = ItemStack::of("minecraft:enchanted_book", 1).unwrap_or(ItemStack::EMPTY);
    }
    for (e, level) in list {
        enchant(&mut s, &e.id, level);
    }
    s
}

/// vanilla `Math.round(float)`: floor(x + 0.5) with NaN → 0 and saturation.
pub fn java_round_f32(x: f32) -> i32 {
    if x.is_nan() {
        return 0;
    }
    let r = (x as f64 + 0.5).floor();
    if r >= i32::MAX as f64 {
        i32::MAX
    } else if r <= i32::MIN as f64 {
        i32::MIN
    } else {
        r as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_based_values() {
        let v =
            LevelBasedValue::parse(&serde_json::json!({"type": "minecraft:linear", "base": 0.1, "per_level_above_first": 0.05})).unwrap();
        assert!((v.calculate(3) - 0.2).abs() < 1e-6);
        assert_eq!(LevelBasedValue::parse(&serde_json::json!(2.5)).unwrap().calculate(7), 2.5);
        let sq = LevelBasedValue::LevelsSquared { added: 1.0 };
        assert_eq!(sq.calculate(3), 10.0);
    }

    #[test]
    fn java_round() {
        assert_eq!(java_round_f32(2.5), 3);
        assert_eq!(java_round_f32(-2.5), -2);
        assert_eq!(java_round_f32(f32::NAN), 0);
        assert_eq!(java_round_f32(1e20), i32::MAX);
    }
}
