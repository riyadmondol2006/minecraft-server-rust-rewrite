//! vanilla `EnchantmentValueEffect` (`add`, `multiply`, `set`, `remove_binomial`, `all_of`) and
//! the value hooks of `EnchantmentHelper` (`runIterationOnItem` + `Enchantment.modify*` with
//! `applyEffects`: conditional effects whose `requirements` are loot conditions evaluated in the
//! hook's loot context), plus `pickHighestLevel` for the list components (crossbow charging
//! sounds, trident sounds).
//!
//! Used by projectile weapons (multishot, piercing, quick charge, infinity), tridents (loyalty,
//! riptide) and fishing rods (lure, luck of the sea).
//!
//! OWNERSHIP: gameplay (enchantments).

use mc_worldgen::random::Rng;
use serde_json::Value;

use super::LevelBasedValue;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::loot::LootParams;

/// vanilla `EnchantmentValueEffect`
#[derive(Clone, Debug)]
pub enum ValueEffect {
    Add(LevelBasedValue),
    Multiply(LevelBasedValue),
    Set(LevelBasedValue),
    RemoveBinomial(LevelBasedValue),
    AllOf(Vec<ValueEffect>),
}

impl ValueEffect {
    pub fn parse(v: &Value) -> Result<ValueEffect, String> {
        let o = v.as_object().ok_or("value effect must be an object")?;
        let ty = o.get("type").and_then(|t| t.as_str()).ok_or("value effect needs a type")?;
        let lbv = |k: &str| o.get(k).ok_or_else(|| format!("missing {k}")).and_then(LevelBasedValue::parse);
        Ok(match ty.strip_prefix("minecraft:").unwrap_or(ty) {
            "add" => ValueEffect::Add(lbv("value")?),
            "multiply" => ValueEffect::Multiply(lbv("factor")?),
            "set" => ValueEffect::Set(lbv("value")?),
            "remove_binomial" => ValueEffect::RemoveBinomial(lbv("chance")?),
            "all_of" => ValueEffect::AllOf(
                o.get("effects")
                    .and_then(|e| e.as_array())
                    .ok_or("all_of needs effects")?
                    .iter()
                    .map(ValueEffect::parse)
                    .collect::<Result<_, _>>()?,
            ),
            other => return Err(format!("unknown value effect {other}")),
        })
    }
    /// vanilla `process(enchantmentLevel, random, value)`
    pub fn process(&self, level: i32, rng: &mut dyn Rng, value: f32) -> f32 {
        match self {
            ValueEffect::Add(v) => value + v.calculate(level),
            ValueEffect::Multiply(v) => value * v.calculate(level),
            ValueEffect::Set(v) => v.calculate(level),
            ValueEffect::RemoveBinomial(chance) => {
                let p = chance.calculate(level);
                let n = value;
                let mut drop = 0i32;
                if n <= 128.0 || n * p < 20.0 || n * (1.0 - p) < 20.0 {
                    let mut y = 0;
                    while (y as f32) < n {
                        if rng.next_float() < p {
                            drop += 1;
                        }
                        y += 1;
                    }
                } else {
                    let miu = (n * p).floor() as f64;
                    let sigma = (n as f64 * p as f64 * (1.0 - p) as f64).sqrt();
                    let d = (miu + rng.next_gaussian() * sigma).round() as i64;
                    drop = d.clamp(0, n as i64) as i32;
                }
                n - drop as f32
            }
            ValueEffect::AllOf(list) => {
                let mut v = value;
                for e in list {
                    v = e.process(level, rng, v);
                }
                v
            }
        }
    }
}

/// The `enchantments` component of a stack as (id, level) in NBT order (vanilla iterates its
/// `Object2IntOpenHashMap`; additive effects do not depend on the order).
pub fn enchantments_of(s: &ItemStack) -> Vec<(String, i32)> {
    if s.is_empty() {
        return Vec::new();
    }
    let Some(t) = s.component("minecraft:enchantments") else { return Vec::new() };
    let Some(c) = t.as_compound() else { return Vec::new() };
    c.iter().filter_map(|(k, v)| v.as_i32().filter(|l| *l > 0).map(|l| (mc_registry::qualified(k), l))).collect()
}

/// Requirement checks of conditional effects.
pub enum Requirements<'r, 'c, 'a> {
    /// effects with requirements are skipped (contexts mcrs cannot build here)
    Unchecked,
    /// evaluate with the loot condition engine; `params(level)` builds the hook's loot context
    Loot { ctx: &'r mut Ctx<'a>, params: &'c dyn Fn(i32) -> LootParams },
}

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::info!("unimplemented: {what}");
    }
}

fn requirements_hold(req: &Value, level: i32, r: &mut Requirements) -> bool {
    match r {
        Requirements::Unchecked => {
            once("enchantment effect requirements outside a loot context");
            false
        }
        Requirements::Loot { ctx, params } => {
            let res = crate::item::resources::get();
            let tags = crate::predicate::Tags::from_resources(&res);
            match crate::loot::condition::Condition::parse(req, &tags) {
                Ok(c) => crate::loot::world::test_condition(ctx, &c, &params(level)),
                Err(e) => {
                    once(&format!("enchantment requirement: {e}"));
                    false
                }
            }
        }
    }
}

/// vanilla `Enchantment.modify*` over every enchantment of `stack` for `component`: lists of
/// conditional effects (`{effect, requirements}`) or a single value effect.
pub fn modify(stack: &ItemStack, component: &str, value: f32, rng: &mut dyn Rng, mut req: Requirements) -> f32 {
    let list = enchantments_of(stack);
    if list.is_empty() {
        return value;
    }
    let res = crate::item::resources::get();
    let mut v = value;
    for (id, level) in list {
        let Some(e) = res.enchantments.get(&id) else { continue };
        let Some(eff) = e.effects.get(component) else { continue };
        match eff {
            Value::Array(items) => {
                for ce in items {
                    if let Some(rq) = ce.get("requirements")
                        && !requirements_hold(rq, level, &mut req)
                    {
                        continue;
                    }
                    match ce.get("effect").map(ValueEffect::parse) {
                        Some(Ok(ve)) => v = ve.process(level, rng, v),
                        Some(Err(err)) => once(&format!("enchantment effect {component}: {err}")),
                        None => {}
                    }
                }
            }
            single => match ValueEffect::parse(single) {
                Ok(ve) => v = ve.process(level, rng, v),
                Err(err) => once(&format!("enchantment effect {component}: {err}")),
            },
        }
    }
    v
}

/// vanilla `EnchantmentHelper.pickHighestLevel(stack, component)`: the list entry of the
/// highest-level enchantment that has the component (`list.get(min(level, size) - 1)`).
pub fn pick_highest_level(stack: &ItemStack, component: &str) -> Option<Value> {
    let res = crate::item::resources::get();
    let mut best: Option<(Vec<Value>, i32)> = None;
    for (id, level) in enchantments_of(stack) {
        let Some(e) = res.enchantments.get(&id) else { continue };
        let Some(Value::Array(list)) = e.effects.get(component) else { continue };
        if best.as_ref().is_none_or(|(_, l)| level > *l) {
            best = Some((list.clone(), level));
        }
    }
    let (list, level) = best?;
    if list.is_empty() {
        return None;
    }
    let i = (level.min(list.len() as i32) - 1).max(0) as usize;
    list.get(i).cloned()
}

/// Loot params of `Enchantment.itemContext` (tool + level).
pub fn item_params(item: &ItemStack, level: i32) -> LootParams {
    LootParams { tool: Some(item.clone()), enchantment_level: Some(level), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_effects() {
        let mut r = mc_worldgen::random::LegacyRandom::new(1);
        let add = ValueEffect::parse(
            &serde_json::json!({"type": "minecraft:add", "value": {"type": "minecraft:linear", "base": 2.0, "per_level_above_first": 2.0}}),
        )
        .unwrap();
        assert_eq!(add.process(1, &mut r, 1.0), 3.0);
        assert_eq!(add.process(2, &mut r, 1.0), 5.0);
        let set = ValueEffect::parse(&serde_json::json!({"type": "set", "value": 0})).unwrap();
        assert_eq!(set.process(1, &mut r, 7.0), 0.0);
        let all = ValueEffect::parse(
            &serde_json::json!({"type": "all_of", "effects": [{"type": "add", "value": 1}, {"type": "multiply", "factor": 3}]}),
        )
        .unwrap();
        assert_eq!(all.process(1, &mut r, 1.0), 6.0);
        // remove_binomial with chance 1 removes everything, 0 nothing
        let rb1 = ValueEffect::parse(&serde_json::json!({"type": "remove_binomial", "chance": 1.0})).unwrap();
        assert_eq!(rb1.process(1, &mut r, 5.0), 0.0);
        let rb0 = ValueEffect::parse(&serde_json::json!({"type": "remove_binomial", "chance": 0.0})).unwrap();
        assert_eq!(rb0.process(1, &mut r, 5.0), 5.0);
    }

    #[test]
    fn multishot_and_quick_charge_from_data() {
        if crate::item::resources::install_vanilla_for_tests().is_none() {
            return;
        }
        let mut r = mc_worldgen::random::LegacyRandom::new(1);
        let mut bow = ItemStack::of("minecraft:crossbow", 1).unwrap();
        crate::enchant::enchant(&mut bow, "minecraft:multishot", 1);
        crate::enchant::enchant(&mut bow, "minecraft:quick_charge", 3);
        assert_eq!(modify(&bow, "minecraft:projectile_count", 1.0, &mut r, Requirements::Unchecked), 3.0);
        assert_eq!(modify(&bow, "minecraft:projectile_spread", 0.0, &mut r, Requirements::Unchecked), 10.0);
        assert_eq!(modify(&bow, "minecraft:crossbow_charge_time", 1.25, &mut r, Requirements::Unchecked), 0.5);
        let sounds = pick_highest_level(&bow, "minecraft:crossbow_charging_sounds").unwrap();
        assert_eq!(sounds.get("start").and_then(|v| v.as_str()), Some("minecraft:item.crossbow.quick_charge_3"));
    }
}
