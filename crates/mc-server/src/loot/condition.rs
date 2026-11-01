//! Loot conditions (vanilla `LootItemCondition` and `LootItemConditionTypes`).
//!
//! OWNERSHIP: agent C.

use serde_json::Value;

use super::number::{FloatProvider, IntProvider};
use super::{EntityTarget, Holder, LootContext, parse_holder};
use crate::enchant::LevelBasedValue;
use crate::predicate::block::{BlockPredicate, LocationPredicate};
use crate::predicate::entity::{DamageSourcePredicate, EntityPredicate};
use crate::predicate::{ItemPredicate, PResult, Tags, obj, opt_bool, warn_once};

/// vanilla `IntRangePredicate` (point = one provider; line = optional min/max providers)
#[derive(Clone, Debug)]
pub enum IntRange {
    Point(Holder<IntProvider>),
    Line(Option<Holder<IntProvider>>, Option<Holder<IntProvider>>),
}

impl IntRange {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<IntRange> {
        if let Value::Object(o) = v
            && !o.contains_key("type")
        {
            return Ok(IntRange::Line(
                o.get("min").map(|m| IntProvider::parse_holder(m, tags)).transpose()?,
                o.get("max").map(|m| IntProvider::parse_holder(m, tags)).transpose()?,
            ));
        }
        Ok(IntRange::Point(IntProvider::parse_holder(v, tags)?))
    }
    fn get(ctx: &mut LootContext, h: &Holder<IntProvider>) -> i32 {
        ctx.int_provider(h).map(|p| p.get_int(ctx)).unwrap_or(0)
    }
    /// vanilla test(context, int)
    pub fn test(&self, ctx: &mut LootContext, input: i32) -> bool {
        match self {
            IntRange::Point(p) => Self::get(ctx, p) == input,
            IntRange::Line(min, max) => {
                min.as_ref().is_none_or(|m| input >= Self::get(ctx, m)) && max.as_ref().is_none_or(|m| input <= Self::get(ctx, m))
            }
        }
    }
    /// vanilla test(context, ContextIntProvider): the line form with no bounds never evaluates
    /// the input.
    pub fn test_provider(&self, ctx: &mut LootContext, input: &Holder<IntProvider>) -> bool {
        if let IntRange::Line(None, None) = self {
            return true;
        }
        let v = Self::get(ctx, input);
        self.test(ctx, v)
    }
}

/// vanilla `FloatRangePredicate`
#[derive(Clone, Debug)]
pub enum FloatRange {
    Point(Holder<FloatProvider>),
    Line(Option<Holder<FloatProvider>>, Option<Holder<FloatProvider>>),
}

impl FloatRange {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<FloatRange> {
        if let Value::Object(o) = v
            && !o.contains_key("type")
        {
            return Ok(FloatRange::Line(
                o.get("min").map(|m| FloatProvider::parse_holder(m, tags)).transpose()?,
                o.get("max").map(|m| FloatProvider::parse_holder(m, tags)).transpose()?,
            ));
        }
        Ok(FloatRange::Point(FloatProvider::parse_holder(v, tags)?))
    }
    fn get(ctx: &mut LootContext, h: &Holder<FloatProvider>) -> f32 {
        ctx.float_provider(h).map(|p| p.get_float(ctx)).unwrap_or(0.0)
    }
    pub fn test(&self, ctx: &mut LootContext, input: f32) -> bool {
        match self {
            FloatRange::Point(p) => Self::get(ctx, p) == input,
            FloatRange::Line(min, max) => {
                min.as_ref().is_none_or(|m| input >= Self::get(ctx, m)) && max.as_ref().is_none_or(|m| input <= Self::get(ctx, m))
            }
        }
    }
    pub fn test_provider(&self, ctx: &mut LootContext, input: &Holder<FloatProvider>) -> bool {
        if let FloatRange::Line(None, None) = self {
            return true;
        }
        let v = Self::get(ctx, input);
        self.test(ctx, v)
    }
}

/// vanilla `LootItemCondition` (parsed once per data load and shared behind `Arc`s, so the
/// size spread between variants does not matter)
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Condition {
    Inverted(Holder<Condition>),
    AnyOf(Vec<Holder<Condition>>),
    AllOf(Vec<Holder<Condition>>),
    RandomChance(Holder<FloatProvider>),
    RandomChanceWithEnchantedBonus { unenchanted: f32, enchanted: LevelBasedValue, enchantment: String },
    EntityProperties { predicate: Option<EntityPredicate>, entity: EntityTarget },
    KilledByPlayer,
    EntityScores { scores: Vec<(String, IntRange)>, entity: EntityTarget },
    MatchBlock(BlockPredicate),
    MatchTool(Option<ItemPredicate>),
    TableBonus { enchantment: String, chances: Vec<f32> },
    SurvivesExplosion,
    DamageSource(Option<DamageSourcePredicate>),
    Location { predicate: Option<LocationPredicate>, offset: (i32, i32, i32) },
    Weather { raining: Option<bool>, thundering: Option<bool> },
    Time { clock: String, period: Option<i64>, value: IntRange },
    IntValue { value: Holder<IntProvider>, range: IntRange },
    FloatValue { value: Holder<FloatProvider>, range: FloatRange },
    EnchantmentActive(bool),
    Unimplemented(String),
}

fn terms(v: &Value, tags: &Tags) -> PResult<Vec<Holder<Condition>>> {
    super::parse_holder_set(v, |c| Condition::parse(c, tags))
}

fn enchantment_id(v: Option<&Value>, tags: &Tags) -> PResult<String> {
    let s = v.and_then(|e| e.as_str()).ok_or("missing enchantment")?;
    let q = mc_registry::qualified(s);
    if !tags.names("minecraft:enchantment").contains(&q) {
        return Err(format!("unknown enchantment {s}"));
    }
    Ok(q)
}

impl Condition {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<Condition> {
        let o = obj(v)?;
        let ty = mc_registry::qualified(o.get("type").and_then(|t| t.as_str()).ok_or("condition needs type")?);
        let need = |k: &str| o.get(k).ok_or_else(|| format!("missing field {k}"));
        Ok(match ty.as_str() {
            "minecraft:inverted" => Condition::Inverted(parse_holder(need("term")?, |c| Condition::parse(c, tags))?),
            "minecraft:any_of" => Condition::AnyOf(terms(need("terms")?, tags)?),
            "minecraft:all_of" => Condition::AllOf(terms(need("terms")?, tags)?),
            "minecraft:random_chance" => Condition::RandomChance(FloatProvider::parse_holder(need("chance")?, tags)?),
            "minecraft:random_chance_with_enchanted_bonus" => {
                let u = need("unenchanted_chance")?.as_f64().ok_or("unenchanted_chance must be a number")? as f32;
                if !(0.0..=1.0).contains(&u) {
                    return Err("unenchanted_chance out of range".into());
                }
                Condition::RandomChanceWithEnchantedBonus {
                    unenchanted: u,
                    enchanted: LevelBasedValue::parse(need("enchanted_chance")?)?,
                    enchantment: enchantment_id(o.get("enchantment"), tags)?,
                }
            }
            "minecraft:entity_properties" => Condition::EntityProperties {
                predicate: o.get("predicate").map(|p| EntityPredicate::parse(p, tags)).transpose()?,
                entity: EntityTarget::parse(need("entity")?)?,
            },
            "minecraft:killed_by_player" => Condition::KilledByPlayer,
            "minecraft:entity_scores" => {
                let mut scores = Vec::new();
                for (k, r) in obj(need("scores")?)? {
                    scores.push((k.clone(), IntRange::parse(r, tags)?));
                }
                Condition::EntityScores { scores, entity: EntityTarget::parse(need("entity")?)? }
            }
            "minecraft:match_block" => Condition::MatchBlock(BlockPredicate::parse(v, tags)?),
            "minecraft:match_tool" => Condition::MatchTool(o.get("predicate").map(|p| ItemPredicate::parse(p, tags)).transpose()?),
            "minecraft:table_bonus" => {
                let chances: Vec<f32> = need("chances")?
                    .as_array()
                    .ok_or("chances must be a list")?
                    .iter()
                    .map(|c| c.as_f64().map(|c| c as f32).ok_or("chances must be numbers"))
                    .collect::<Result<_, _>>()?;
                if chances.is_empty() {
                    return Err("chances must not be empty".into());
                }
                Condition::TableBonus { enchantment: enchantment_id(o.get("enchantment"), tags)?, chances }
            }
            "minecraft:survives_explosion" => Condition::SurvivesExplosion,
            "minecraft:damage_source_properties" => {
                Condition::DamageSource(o.get("predicate").map(|p| DamageSourcePredicate::parse(p, tags)).transpose()?)
            }
            "minecraft:location_check" => {
                let off = |k: &str| o.get(k).and_then(|x| x.as_number()).map(crate::predicate::num_i32).unwrap_or(0);
                Condition::Location {
                    predicate: o.get("predicate").map(|p| LocationPredicate::parse(p, tags)).transpose()?,
                    offset: (off("offsetX"), off("offsetY"), off("offsetZ")),
                }
            }
            "minecraft:weather_check" => Condition::Weather { raining: opt_bool(o, "raining")?, thundering: opt_bool(o, "thundering")? },
            "minecraft:time_check" => Condition::Time {
                clock: mc_registry::qualified(need("clock")?.as_str().ok_or("clock must be an id")?),
                period: o.get("period").and_then(|p| p.as_i64()),
                value: IntRange::parse(need("value")?, tags)?,
            },
            "minecraft:int_value_check" => Condition::IntValue {
                value: IntProvider::parse_holder(need("value")?, tags)?,
                range: IntRange::parse(need("test")?, tags)?,
            },
            "minecraft:float_value_check" => Condition::FloatValue {
                value: FloatProvider::parse_holder(need("value")?, tags)?,
                range: FloatRange::parse(need("test")?, tags)?,
            },
            "minecraft:enchantment_active_check" => {
                Condition::EnchantmentActive(need("active")?.as_bool().ok_or("active must be a boolean")?)
            }
            "minecraft:environment_attribute_check" => Condition::Unimplemented(ty),
            other => return Err(format!("unknown loot condition type {other}")),
        })
    }

    fn holder_test(h: &Holder<Condition>, ctx: &mut LootContext) -> bool {
        match ctx.condition(h) {
            Some(c) => c.test(ctx),
            None => {
                tracing::warn!("unbound predicate reference {:?}", h);
                false
            }
        }
    }

    /// vanilla `test(LootContext)`
    pub fn test(&self, ctx: &mut LootContext) -> bool {
        match self {
            Condition::Inverted(t) => !Self::holder_test(t, ctx),
            // vanilla Util.anyOf / allOf short-circuit in order
            Condition::AnyOf(ts) => ts.iter().any(|t| Self::holder_test(t, ctx)),
            Condition::AllOf(ts) => ts.iter().all(|t| Self::holder_test(t, ctx)),
            Condition::RandomChance(c) => {
                let p = ctx.float_provider(c).map(|f| f.get_float(ctx)).unwrap_or(0.0);
                ctx.rng.next_float() < p
            }
            Condition::RandomChanceWithEnchantedBonus { unenchanted, enchanted, enchantment } => {
                // vanilla: EnchantmentHelper.getEnchantmentLevel(enchantment, LivingEntity killer)
                let level = match &ctx.params.attacking_entity {
                    Some(e) if e.living.is_some() => living_enchantment_level(ctx, enchantment, e),
                    _ => 0,
                };
                let chance = if level > 0 { enchanted.calculate(level) } else { *unenchanted };
                ctx.rng.next_float() < chance
            }
            Condition::EntityProperties { predicate, entity } => {
                let Some(p) = predicate else { return true };
                let e = ctx.params.entity(*entity).cloned();
                p.matches(ctx.world, ctx.params.origin, e.as_deref())
            }
            Condition::KilledByPlayer => ctx.params.last_damage_player.is_some(),
            Condition::EntityScores { scores, entity } => {
                let Some(e) = ctx.params.entity(*entity).cloned() else { return false };
                let holder = if e.player.is_some() { e.name.clone() } else { e.uuid.to_string() };
                for (obj, range) in scores {
                    if !ctx.world.has_objective(obj) {
                        return false;
                    }
                    let Some(v) = ctx.world.score(&holder, obj) else { return false };
                    if !range.test(ctx, v) {
                        return false;
                    }
                }
                true
            }
            Condition::MatchBlock(p) => match ctx.params.block_state {
                Some(s) => p.matches_state(s) && p.matches_block_entity(ctx.params.block_entity.as_ref()),
                None => false,
            },
            Condition::MatchTool(p) => match &ctx.params.tool {
                Some(t) => p.as_ref().is_none_or(|p| p.test(t)),
                None => false,
            },
            Condition::TableBonus { enchantment, chances } => {
                let level = ctx.params.tool.as_ref().map(|t| crate::enchant::item_enchantment_level(enchantment, t)).unwrap_or(0);
                let chance = chances[(level.max(0) as usize).min(chances.len() - 1)];
                ctx.rng.next_float() < chance
            }
            Condition::SurvivesExplosion => match ctx.params.explosion_radius {
                Some(r) => ctx.rng.next_float() <= 1.0 / r,
                None => true,
            },
            Condition::DamageSource(p) => {
                let (Some(pos), Some(src)) = (ctx.params.origin, ctx.params.damage_source.as_ref()) else { return false };
                p.as_ref().is_none_or(|p| p.matches(ctx.world, pos, src))
            }
            Condition::Location { predicate, offset } => match ctx.params.origin {
                Some(o) => predicate
                    .as_ref()
                    .is_none_or(|p| p.matches(ctx.world, o.x + offset.0 as f64, o.y + offset.1 as f64, o.z + offset.2 as f64)),
                None => false,
            },
            Condition::Weather { raining, thundering } => {
                raining.is_none_or(|r| r == ctx.world.is_raining()) && thundering.is_none_or(|t| t == ctx.world.is_thundering())
            }
            Condition::Time { clock, period, value } => {
                let Some(mut time) = ctx.world.clock_ticks(clock) else {
                    warn_once(&format!("time_check on unknown clock {clock}"));
                    return false;
                };
                if let Some(p) = period
                    && *p != 0
                {
                    time %= *p;
                }
                value.test(ctx, time as i32)
            }
            Condition::IntValue { value, range } => range.test_provider(ctx, value),
            Condition::FloatValue { value, range } => range.test_provider(ctx, value),
            Condition::EnchantmentActive(a) => ctx.params.enchantment_active == Some(*a),
            Condition::Unimplemented(n) => {
                warn_once(&format!("loot condition {n}"));
                false
            }
        }
    }
}

/// vanilla `EnchantmentHelper.getEnchantmentLevel(enchantment, LivingEntity)`: the best level
/// among the slots the enchantment is active in.
pub fn living_enchantment_level(ctx: &LootContext, enchantment: &str, e: &crate::predicate::entity::EntitySnapshot) -> i32 {
    let Some(def) = ctx.res.enchantments.get(enchantment) else { return 0 };
    let Some(l) = &e.living else { return 0 };
    let mut best = 0;
    // vanilla EquipmentSlot.VALUES order
    for slot in ["mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle"] {
        if !def.matching_slot(slot) {
            continue;
        }
        if let Some((_, s)) = l.equipment.iter().find(|(n, _)| *n == slot) {
            best = best.max(crate::enchant::item_enchantment_level(enchantment, s));
        }
    }
    best
}
