//! Loot item functions (vanilla `LootItemFunction`, `LootItemFunctions`; 26.3 calls them item
//! modifiers). Every function is a `LootItemConditionalFunction` with an optional `condition`.
//!
//! Functions mcrs cannot run yet (they need systems that do not exist: maps, player profiles,
//! banner/firework/book data, attribute modifiers) parse successfully, so their tables still
//! load, and return the stack unchanged with a one-time `unimplemented:` warning.
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use serde_json::Value;

use super::number::{FloatProvider, IntProvider};
use super::{EntityTarget, Holder, LootContext, condition::Condition, floor_f, next_int_between, parse_holder};
use crate::command::nbt_path::NbtPath;
use crate::item::ItemStack;
use crate::predicate::{ItemPredicate, NameSet, NbtPredicate, PResult, Tags, obj, parse_name_set, warn_once};

/// vanilla `ListOperation`
#[derive(Clone, Debug)]
pub enum ListOp {
    ReplaceAll,
    ReplaceSection { offset: usize, size: Option<usize> },
    Insert { offset: usize },
    Append,
}

impl ListOp {
    fn parse(o: &serde_json::Map<String, Value>) -> PResult<ListOp> {
        let n = |k: &str| o.get(k).and_then(|v| v.as_u64()).map(|v| v as usize);
        Ok(match o.get("mode").and_then(|m| m.as_str()).ok_or("missing mode")? {
            "replace_all" => ListOp::ReplaceAll,
            "replace_section" => ListOp::ReplaceSection { offset: n("offset").unwrap_or(0), size: n("size") },
            "insert" => ListOp::Insert { offset: n("offset").unwrap_or(0) },
            "append" => ListOp::Append,
            m => return Err(format!("unknown list operation {m}")),
        })
    }
    pub fn apply<T: Clone>(&self, original: &[T], replacement: &[T], max: usize) -> Vec<T> {
        match self {
            ListOp::ReplaceAll => replacement.to_vec(),
            ListOp::ReplaceSection { offset, size } => {
                if *offset > original.len() {
                    tracing::error!("Cannot replace when offset is out of bounds");
                    return original.to_vec();
                }
                let mut v = original[..*offset].to_vec();
                v.extend_from_slice(replacement);
                let resume = offset + size.unwrap_or(replacement.len());
                if resume < original.len() {
                    v.extend_from_slice(&original[resume..]);
                }
                if v.len() > max {
                    tracing::error!("Contents overflow in section replacement");
                    return original.to_vec();
                }
                v
            }
            ListOp::Insert { offset } => {
                if *offset > original.len() {
                    tracing::error!("Cannot insert when offset is out of bounds");
                    return original.to_vec();
                }
                if original.len() + replacement.len() > max {
                    tracing::error!("Contents overflow in section insertion");
                    return original.to_vec();
                }
                let mut v = original[..*offset].to_vec();
                v.extend_from_slice(replacement);
                v.extend_from_slice(&original[*offset..]);
                v
            }
            ListOp::Append => {
                if original.len() + replacement.len() > max {
                    tracing::error!("Contents overflow in section append");
                    return original.to_vec();
                }
                [original, replacement].concat()
            }
        }
    }
}

/// vanilla `ApplyBonusCount` formulas
#[derive(Clone, Debug)]
pub enum BonusFormula {
    Binomial { extra: i32, probability: f32 },
    Uniform { multiplier: i32 },
    OreDrops,
}

/// Source of `copy_components` / `copy_name` (vanilla `LootContextArg`).
#[derive(Clone, Copy, Debug)]
pub enum ArgSource {
    Entity(EntityTarget),
    BlockEntity,
    Tool,
}

impl ArgSource {
    fn parse(v: &Value) -> PResult<ArgSource> {
        Ok(match v.as_str().ok_or("source must be a string")? {
            "block_entity" => ArgSource::BlockEntity,
            "tool" => ArgSource::Tool,
            _ => ArgSource::Entity(EntityTarget::parse(v)?),
        })
    }
}

/// Source of `copy_custom_data` (vanilla `NbtProvider`).
#[derive(Clone, Debug)]
pub enum NbtSource {
    Context(ArgSource),
    Storage(String),
}

#[derive(Clone, Debug)]
pub struct CopyOp {
    pub source: NbtPath,
    pub target: NbtPath,
    /// replace | append | merge
    pub op: String,
}

#[derive(Clone, Debug)]
pub enum FunctionKind {
    SetCount { count: Holder<IntProvider>, add: bool },
    SetItem(i32),
    EnchantWithLevels { levels: Holder<IntProvider>, options: Option<NameSet>, additional_cost: bool },
    EnchantRandomly { options: Option<NameSet>, only_compatible: bool, additional_cost: bool },
    SetEnchantments { enchantments: Vec<(String, Holder<IntProvider>)>, add: bool },
    SetCustomData(Compound),
    SetComponents { added: Vec<(String, Tag)>, removed: Vec<String> },
    FurnaceSmelt { use_input_count: bool },
    EnchantedCountIncrease { enchantment: String, count: Holder<FloatProvider>, limit: i32 },
    SetDamage { damage: Holder<FloatProvider>, add: bool },
    SetName { name: Option<Tag>, entity: Option<EntityTarget>, item_name: bool },
    SetStewEffect(Vec<(String, Holder<IntProvider>)>),
    CopyName(ArgSource),
    Filtered { filter: ItemPredicate, on_pass: Option<Holder<Function>>, on_fail: Option<Holder<Function>> },
    LimitCount { min: Option<Holder<IntProvider>>, max: Option<Holder<IntProvider>> },
    ApplyBonus { enchantment: String, formula: BonusFormula },
    SetLootTable { table: String, seed: i64 },
    ExplosionDecay,
    SetLore { lore: Vec<Tag>, op: ListOp },
    CopyCustomData { source: NbtSource, ops: Vec<CopyOp> },
    CopyState { block: mc_data::Block, properties: Vec<String> },
    SetPotion(String),
    SetInstrument(NameSet),
    Sequence(Vec<Holder<Function>>),
    CopyComponents { source: ArgSource, include: Option<Vec<String>>, exclude: Option<Vec<String>> },
    SetOminousBottleAmplifier(Holder<IntProvider>),
    Discard,
    Unimplemented(String),
}

/// A loot item function with its optional condition.
#[derive(Clone, Debug)]
pub struct Function {
    pub condition: Option<Holder<Condition>>,
    pub kind: FunctionKind,
}

/// Text component JSON → its NBT form (vanilla `ComponentSerialization.CODEC` with `NbtOps`):
/// a plain unstyled text component is a string tag.
pub fn text_json_to_nbt(v: &Value) -> Tag {
    match v {
        Value::Object(o) if o.len() == 1 && o.get("text").is_some_and(|t| t.is_string()) => {
            Tag::String(o["text"].as_str().unwrap_or("").to_owned())
        }
        Value::Object(o) => {
            let mut c = Compound::new();
            for (k, e) in o {
                let t = match k.as_str() {
                    "extra" | "with" => match e {
                        Value::Array(a) => Tag::List(List::from_tags(a.iter().map(text_json_to_nbt).collect())),
                        _ => text_json_to_nbt(e),
                    },
                    _ => crate::item::json_nbt::json_to_nbt(e),
                };
                c.insert(k.clone(), t);
            }
            Tag::Compound(c)
        }
        Value::Array(a) => Tag::List(List::from_tags(a.iter().map(text_json_to_nbt).collect())),
        other => crate::item::json_nbt::json_to_nbt(other),
    }
}

fn needs_resolution(v: &Value) -> bool {
    match v {
        Value::Object(o) => {
            o.contains_key("selector") || o.contains_key("score") || o.contains_key("nbt") || o.values().any(needs_resolution)
        }
        Value::Array(a) => a.iter().any(needs_resolution),
        _ => false,
    }
}

fn need<'v>(o: &'v serde_json::Map<String, Value>, k: &str) -> PResult<&'v Value> {
    o.get(k).ok_or_else(|| format!("missing field {k}"))
}

fn enchantment(v: &Value, tags: &Tags) -> PResult<String> {
    let s = v.as_str().ok_or("enchantment must be an id")?;
    let q = mc_registry::qualified(s);
    if !tags.names("minecraft:enchantment").contains(&q) {
        return Err(format!("unknown enchantment {s}"));
    }
    Ok(q)
}

impl Function {
    /// `LootItemFunctions.CODEC` (holder: reference string, inline typed object, or a list =
    /// inline sequence).
    pub fn parse_holder(v: &Value, tags: &Tags) -> PResult<Holder<Function>> {
        parse_holder(v, |x| Function::parse_direct(x, tags))
    }

    /// `LootItemFunctions.DIRECT_CODEC`: typed function or a list (inline `sequence`).
    pub fn parse_direct(v: &Value, tags: &Tags) -> PResult<Function> {
        if let Value::Array(a) = v {
            let list = a.iter().map(|e| parse_holder(e, |x| Function::parse_typed(x, tags))).collect::<PResult<_>>()?;
            return Ok(Function { condition: None, kind: FunctionKind::Sequence(list) });
        }
        Function::parse_typed(v, tags)
    }

    pub fn parse_typed(v: &Value, tags: &Tags) -> PResult<Function> {
        let o = obj(v)?;
        let ty = mc_registry::qualified(o.get("type").and_then(|t| t.as_str()).ok_or("function needs type")?);
        let condition = super::opt_condition(o, tags)?;
        let boolf = |k: &str, d: bool| o.get(k).and_then(|b| b.as_bool()).unwrap_or(d);
        let kind = match ty.as_str() {
            "minecraft:set_count" => {
                FunctionKind::SetCount { count: IntProvider::parse_holder(need(o, "count")?, tags)?, add: boolf("add", false) }
            }
            "minecraft:set_item" => {
                let n = need(o, "item")?.as_str().ok_or("item must be an id")?;
                FunctionKind::SetItem(
                    mc_data::registries::ITEM.id_of(&mc_registry::qualified(n)).ok_or_else(|| format!("unknown item {n}"))? as i32,
                )
            }
            "minecraft:enchant_with_levels" => FunctionKind::EnchantWithLevels {
                levels: IntProvider::parse_holder(need(o, "levels")?, tags)?,
                options: o.get("options").map(|x| parse_name_set(x, "minecraft:enchantment", tags)).transpose()?,
                additional_cost: boolf("include_additional_cost_component", false),
            },
            "minecraft:enchant_randomly" => FunctionKind::EnchantRandomly {
                options: o.get("options").map(|x| parse_name_set(x, "minecraft:enchantment", tags)).transpose()?,
                only_compatible: boolf("only_compatible", true),
                additional_cost: boolf("include_additional_cost_component", false),
            },
            "minecraft:set_enchantments" => {
                let mut list = Vec::new();
                if let Some(e) = o.get("enchantments") {
                    for (k, lv) in obj(e)? {
                        list.push((enchantment(&Value::String(k.clone()), tags)?, IntProvider::parse_holder(lv, tags)?));
                    }
                }
                FunctionKind::SetEnchantments { enchantments: list, add: boolf("add", false) }
            }
            "minecraft:set_custom_data" => FunctionKind::SetCustomData(NbtPredicate::parse(need(o, "tag")?)?.0),
            "minecraft:set_components" => {
                let mut added = Vec::new();
                let mut removed = Vec::new();
                for (k, cv) in obj(need(o, "components")?)? {
                    if let Some(r) = k.strip_prefix('!') {
                        let q = mc_registry::qualified(r);
                        crate::item::component_type_id(&q).ok_or_else(|| format!("unknown component {r}"))?;
                        removed.push(q);
                    } else {
                        let q = mc_registry::qualified(k);
                        crate::item::component_type_id(&q).ok_or_else(|| format!("unknown component {k}"))?;
                        added.push((q.clone(), component_value(&q, cv)));
                    }
                }
                FunctionKind::SetComponents { added, removed }
            }
            "minecraft:furnace_smelt" => FunctionKind::FurnaceSmelt { use_input_count: boolf("use_input_count", true) },
            "minecraft:enchanted_count_increase" => FunctionKind::EnchantedCountIncrease {
                enchantment: enchantment(need(o, "enchantment")?, tags)?,
                count: FloatProvider::parse_holder(need(o, "count")?, tags)?,
                limit: o.get("limit").and_then(|l| l.as_i64()).unwrap_or(0) as i32,
            },
            "minecraft:set_damage" => {
                FunctionKind::SetDamage { damage: FloatProvider::parse_holder(need(o, "damage")?, tags)?, add: boolf("add", false) }
            }
            "minecraft:set_name" => {
                let name_json = o.get("name");
                let entity = o.get("entity").map(EntityTarget::parse).transpose()?;
                if entity.is_some() && name_json.is_some_and(needs_resolution) {
                    warn_once("set_name text resolution (selector/score/nbt components are kept unresolved)");
                }
                FunctionKind::SetName {
                    name: name_json.map(text_json_to_nbt),
                    entity,
                    item_name: match o.get("target").and_then(|t| t.as_str()) {
                        None | Some("custom_name") => false,
                        Some("item_name") => true,
                        Some(t) => return Err(format!("invalid set_name target {t}")),
                    },
                }
            }
            "minecraft:set_stew_effect" => {
                let mut list = Vec::new();
                if let Some(Value::Array(a)) = o.get("effects") {
                    for e in a {
                        let eo = obj(e)?;
                        let id = mc_registry::qualified(need(eo, "type")?.as_str().ok_or("effect type must be an id")?);
                        if list.iter().any(|(x, _): &(String, _)| *x == id) {
                            return Err(format!("Encountered duplicate mob effect: '{id}'"));
                        }
                        list.push((id, IntProvider::parse_holder(need(eo, "duration")?, tags)?));
                    }
                }
                FunctionKind::SetStewEffect(list)
            }
            "minecraft:copy_name" => FunctionKind::CopyName(ArgSource::parse(need(o, "source")?)?),
            "minecraft:filtered" => FunctionKind::Filtered {
                filter: ItemPredicate::parse(need(o, "item_filter")?, tags)?,
                on_pass: o.get("on_pass").map(|f| Function::parse_holder(f, tags)).transpose()?,
                on_fail: o.get("on_fail").map(|f| Function::parse_holder(f, tags)).transpose()?,
            },
            "minecraft:limit_count" => {
                let l = obj(need(o, "limit")?)?;
                FunctionKind::LimitCount {
                    min: l.get("min").map(|m| IntProvider::parse_holder(m, tags)).transpose()?,
                    max: l.get("max").map(|m| IntProvider::parse_holder(m, tags)).transpose()?,
                }
            }
            "minecraft:apply_bonus" => {
                let formula = mc_registry::qualified(need(o, "formula")?.as_str().ok_or("formula must be an id")?);
                let params = o.get("parameters");
                let p = || params.and_then(|p| p.as_object()).ok_or("formula needs parameters");
                let formula = match formula.as_str() {
                    "minecraft:binomial_with_bonus_count" => {
                        let p = p()?;
                        BonusFormula::Binomial {
                            extra: p.get("extra").and_then(|x| x.as_number()).map(crate::predicate::num_i32).ok_or("missing extra")?,
                            probability: p.get("probability").and_then(|x| x.as_f64()).ok_or("missing probability")? as f32,
                        }
                    }
                    "minecraft:uniform_bonus_count" => BonusFormula::Uniform {
                        multiplier: p()?
                            .get("bonusMultiplier")
                            .and_then(|x| x.as_number())
                            .map(crate::predicate::num_i32)
                            .ok_or("missing bonusMultiplier")?,
                    },
                    "minecraft:ore_drops" => BonusFormula::OreDrops,
                    f => return Err(format!("No formula type with id: '{f}'")),
                };
                FunctionKind::ApplyBonus { enchantment: enchantment(need(o, "enchantment")?, tags)?, formula }
            }
            "minecraft:set_loot_table" => FunctionKind::SetLootTable {
                table: mc_registry::qualified(
                    need(o, "name").or_else(|_| need(o, "loot_table_id"))?.as_str().ok_or("loot table id must be a string")?,
                ),
                seed: o.get("seed").and_then(|s| s.as_i64()).unwrap_or(0),
            },
            "minecraft:explosion_decay" => FunctionKind::ExplosionDecay,
            "minecraft:set_lore" => FunctionKind::SetLore {
                lore: need(o, "lore")?.as_array().ok_or("lore must be a list")?.iter().map(text_json_to_nbt).collect(),
                op: ListOp::parse(o)?,
            },
            "minecraft:copy_custom_data" => {
                let source = match need(o, "source")? {
                    Value::String(_) => NbtSource::Context(ArgSource::parse(need(o, "source")?)?),
                    Value::Object(so) => match so.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).as_deref() {
                        Some("minecraft:context") => NbtSource::Context(ArgSource::parse(so.get("target").ok_or("context needs target")?)?),
                        Some("minecraft:storage") => NbtSource::Storage(mc_registry::qualified(
                            so.get("source").and_then(|s| s.as_str()).ok_or("storage needs source")?,
                        )),
                        _ => return Err("invalid nbt provider".into()),
                    },
                    _ => return Err("invalid nbt provider".into()),
                };
                let mut ops = Vec::new();
                for op in need(o, "ops")?.as_array().ok_or("ops must be a list")? {
                    let po = obj(op)?;
                    let p = |k: &str| -> PResult<NbtPath> {
                        NbtPath::parse(need(po, k)?.as_str().ok_or("path must be a string")?).map_err(|e| e.to_string())
                    };
                    ops.push(CopyOp {
                        source: p("source")?,
                        target: p("target")?,
                        op: need(po, "op")?.as_str().unwrap_or("replace").to_owned(),
                    });
                }
                FunctionKind::CopyCustomData { source, ops }
            }
            "minecraft:copy_state" => {
                let b = need(o, "block")?.as_str().ok_or("block must be an id")?;
                let block = mc_data::Block::from_name(&mc_registry::qualified(b)).ok_or_else(|| format!("unknown block {b}"))?;
                let props: Vec<String> = need(o, "properties")?
                    .as_array()
                    .ok_or("properties must be a list")?
                    .iter()
                    .filter_map(|p| p.as_str())
                    // vanilla: unknown property names are dropped
                    .filter(|p| block.properties().any(|d| d.name == *p))
                    .map(str::to_owned)
                    .collect();
                FunctionKind::CopyState { block, properties: props }
            }
            "minecraft:set_potion" => {
                FunctionKind::SetPotion(mc_registry::qualified(need(o, "id")?.as_str().ok_or("potion must be an id")?))
            }
            "minecraft:set_instrument" => FunctionKind::SetInstrument(parse_name_set(need(o, "options")?, "minecraft:instrument", tags)?),
            "minecraft:sequence" => FunctionKind::Sequence(
                need(o, "functions")?
                    .as_array()
                    .ok_or("functions must be a list")?
                    .iter()
                    .map(|e| parse_holder(e, |x| Function::parse_typed(x, tags)))
                    .collect::<PResult<_>>()?,
            ),
            "minecraft:copy_components" => {
                let names = |k: &str| -> PResult<Option<Vec<String>>> {
                    o.get(k)
                        .map(|v| {
                            v.as_array()
                                .ok_or_else(|| format!("{k} must be a list"))?
                                .iter()
                                .map(|n| n.as_str().map(mc_registry::qualified).ok_or_else(|| "component ids must be strings".to_owned()))
                                .collect()
                        })
                        .transpose()
                };
                FunctionKind::CopyComponents {
                    source: ArgSource::parse(need(o, "source")?)?,
                    include: names("include")?,
                    exclude: names("exclude")?,
                }
            }
            "minecraft:set_ominous_bottle_amplifier" => {
                FunctionKind::SetOminousBottleAmplifier(IntProvider::parse_holder(need(o, "amplifier")?, tags)?)
            }
            "minecraft:discard" => FunctionKind::Discard,
            "minecraft:exploration_map"
            | "minecraft:set_attributes"
            | "minecraft:set_contents"
            | "minecraft:modify_contents"
            | "minecraft:fill_player_head"
            | "minecraft:set_banner_pattern"
            | "minecraft:set_random_dyes"
            | "minecraft:set_random_potion"
            | "minecraft:set_fireworks"
            | "minecraft:set_firework_explosion"
            | "minecraft:set_book_cover"
            | "minecraft:set_written_book_pages"
            | "minecraft:set_writable_book_pages"
            | "minecraft:toggle_tooltips"
            | "minecraft:set_custom_model_data" => FunctionKind::Unimplemented(ty),
            other => return Err(format!("unknown loot function type {other}")),
        };
        Ok(Function { condition, kind })
    }

    /// vanilla `LootItemConditionalFunction.apply`
    pub fn apply(&self, s: ItemStack, ctx: &mut LootContext) -> ItemStack {
        if self.condition.is_some() && !ctx.test(&self.condition) {
            return s;
        }
        self.run(s, ctx)
    }

    fn run(&self, mut s: ItemStack, ctx: &mut LootContext) -> ItemStack {
        match &self.kind {
            FunctionKind::SetCount { count, add } => {
                let base = if *add { s.get_count() } else { 0 };
                let n = ctx.int_provider(count).map(|p| p.get_int(ctx)).unwrap_or(0);
                s.count = base.wrapping_add(n);
                s
            }
            FunctionKind::SetItem(item) => s.transmute_copy(*item, s.count),
            FunctionKind::EnchantWithLevels { levels, options, additional_cost } => {
                let cost = ctx.int_provider(levels).map(|p| p.get_int(ctx)).unwrap_or(0);
                let source: Vec<&crate::enchant::Enchantment> = match options {
                    Some(set) => ctx.res.enchantments.resolve(set).collect(),
                    None => ctx.res.enchantments.all().collect(),
                };
                let mut r = crate::enchant::enchant_item(ctx.rng, s, cost, &source);
                if *additional_cost && ctx.params.additional_cost_component_allowed && !r.is_empty() && cost > 0 {
                    r.set("minecraft:additional_trade_cost", Tag::Int(cost));
                }
                r
            }
            FunctionKind::EnchantRandomly { options, only_compatible, additional_cost } => {
                let is_book = s.is("minecraft:book");
                let check = !is_book && *only_compatible;
                let all: Vec<&crate::enchant::Enchantment> = match options {
                    Some(set) => ctx.res.enchantments.resolve(set).collect(),
                    None => ctx.res.enchantments.all().collect(),
                };
                let candidates: Vec<&crate::enchant::Enchantment> = all.into_iter().filter(|e| !check || e.can_enchant(&s)).collect();
                if candidates.is_empty() {
                    tracing::warn!("Couldn't find a compatible enchantment for {}", s.item_name());
                    return s;
                }
                let e = candidates[ctx.rng.next_int_bound(candidates.len() as i32) as usize];
                let level = next_int_between(ctx.rng, e.min_level(), e.max_level);
                if is_book {
                    s = ItemStack::of("minecraft:enchanted_book", 1).unwrap_or(ItemStack::EMPTY);
                }
                crate::enchant::enchant(&mut s, &e.id, level);
                if *additional_cost && ctx.params.additional_cost_component_allowed {
                    let v = 2 + ctx.rng.next_int_bound(5 + level * 10) + 3 * level;
                    s.set("minecraft:additional_trade_cost", Tag::Int(v));
                }
                s
            }
            FunctionKind::SetEnchantments { enchantments, add } => {
                if s.is("minecraft:book")
                    && let Some(id) = mc_data::registries::ITEM.id_of("minecraft:enchanted_book")
                {
                    s = s.transmute_copy(id as i32, s.count);
                }
                // levels are evaluated inside the update, in map order
                let mut values = Vec::with_capacity(enchantments.len());
                for (e, p) in enchantments {
                    values.push((e.clone(), ctx.int_provider(p).map(|p| p.get_int(ctx)).unwrap_or(0)));
                }
                let add = *add;
                crate::enchant::update_enchantments(&mut s, |list| {
                    for (e, v) in values {
                        let cur = list.iter().find(|(k, _)| *k == e).map(|(_, l)| *l).unwrap_or(0);
                        let level = if add { (cur + v).clamp(0, 255) } else { v.clamp(0, 255) };
                        crate::enchant::set_level(list, &e, level);
                    }
                });
                s
            }
            FunctionKind::SetCustomData(tag) => {
                let mut cur = s.component("minecraft:custom_data").and_then(|t| t.as_compound().cloned()).unwrap_or_default();
                merge_compound(&mut cur, tag);
                set_custom_data(&mut s, cur);
                s
            }
            FunctionKind::SetComponents { added, removed } => {
                for (k, v) in added {
                    s.set_component(k, v.clone());
                }
                for k in removed {
                    s.remove_component(k);
                }
                s
            }
            FunctionKind::FurnaceSmelt { use_input_count } => {
                if s.is_empty() {
                    return s;
                }
                match ctx.res.recipes.smelt(&s) {
                    Some(result) if !result.is_empty() => {
                        let n = if *use_input_count { s.get_count() } else { 1 }.wrapping_mul(result.get_count());
                        let max = result.max_stack_size();
                        result.copy_with_count(n.min(max))
                    }
                    _ => {
                        tracing::warn!("Couldn't smelt {} because there is no smelting recipe", s.item_name());
                        s
                    }
                }
            }
            FunctionKind::EnchantedCountIncrease { enchantment, count, limit } => {
                let Some(killer) = ctx.params.attacking_entity.clone() else { return s };
                if killer.living.is_none() {
                    return s;
                }
                let level = super::condition::living_enchantment_level(ctx, enchantment, &killer);
                if level == 0 {
                    return s;
                }
                let per = ctx.float_provider(count).map(|p| p.get_float(ctx)).unwrap_or(0.0);
                let addition = level as f32 * per;
                s.grow(crate::enchant::java_round_f32(addition));
                if *limit > 0 {
                    s.limit_size(*limit);
                }
                s
            }
            FunctionKind::SetDamage { damage, add } => {
                if s.is_damageable_item() {
                    let max = s.max_damage();
                    // vanilla quirk: integer division getDamageValue() / maxDamage
                    let base = if *add { 1.0 - (s.damage_value() / max) as f32 } else { 0.0 };
                    let d = ctx.float_provider(damage).map(|p| p.get_float(ctx)).unwrap_or(0.0);
                    let pct = 1.0 - (d + base).clamp(0.0, 1.0);
                    s.set_damage_value(floor_f(pct * max as f32));
                } else {
                    tracing::warn!("Couldn't set damage of loot item {}", s.item_name());
                }
                s
            }
            FunctionKind::SetName { name, item_name, .. } => {
                if let Some(n) = name {
                    s.set_component(if *item_name { "minecraft:item_name" } else { "minecraft:custom_name" }, n.clone());
                }
                s
            }
            FunctionKind::SetStewEffect(effects) => {
                if !s.is("minecraft:suspicious_stew") || effects.is_empty() {
                    return s;
                }
                let (id, dur) = &effects[ctx.rng.next_int_bound(effects.len() as i32) as usize];
                let mut duration = ctx.int_provider(dur).map(|p| p.get_int(ctx)).unwrap_or(0);
                if !matches!(id.as_str(), "minecraft:instant_health" | "minecraft:instant_damage" | "minecraft:saturation") {
                    duration = duration.wrapping_mul(20);
                }
                let mut list: Vec<Compound> = s
                    .component("minecraft:suspicious_stew_effects")
                    .and_then(|t| crate::item::components_list(&t))
                    .map(|l| l.into_iter().filter_map(|t| t.as_compound().cloned()).collect())
                    .unwrap_or_default();
                let mut e = Compound::new();
                e.insert("id".into(), Tag::String(id.clone()));
                // vanilla Entry codec: lenientOptionalFieldOf("duration", 160)
                if duration != 160 {
                    e.insert("duration".into(), Tag::Int(duration));
                }
                list.push(e);
                s.set_component("minecraft:suspicious_stew_effects", Tag::List(List::Compound(list)));
                s
            }
            FunctionKind::CopyName(src) => {
                let name = match src {
                    ArgSource::BlockEntity => ctx
                        .params
                        .block_entity
                        .as_ref()
                        .and_then(|(t, n)| super::block_entity_components(t, n).get("minecraft:custom_name").cloned()),
                    ArgSource::Entity(t) => ctx.params.entity(*t).and_then(|e| e.components.get("minecraft:custom_name").cloned()),
                    ArgSource::Tool => None,
                };
                // vanilla: Nameable.getCustomName() may be null → sets null (removes)
                match name {
                    Some(n) => s.set_component("minecraft:custom_name", n),
                    None => {
                        if matches!(src, ArgSource::BlockEntity | ArgSource::Entity(_)) {
                            s.unset("minecraft:custom_name");
                        }
                    }
                }
                s
            }
            FunctionKind::Filtered { filter, on_pass, on_fail } => {
                let f = if filter.test(&s) { on_pass } else { on_fail };
                match f {
                    Some(h) => ctx.apply(h, s),
                    None => s,
                }
            }
            FunctionKind::LimitCount { min, max } => {
                let v = s.get_count();
                let mn = min.as_ref().map(|m| ctx.int_provider(m).map(|p| p.get_int(ctx)).unwrap_or(0));
                let mx = max.as_ref().map(|m| ctx.int_provider(m).map(|p| p.get_int(ctx)).unwrap_or(0));
                s.count = match (mn, mx) {
                    (None, None) => v,
                    (None, Some(mx)) => mx.min(v),
                    (Some(mn), None) => mn.max(v),
                    // vanilla Mth.clamp(value, min, max)
                    (Some(mn), Some(mx)) => {
                        if v < mn {
                            mn
                        } else {
                            v.min(mx)
                        }
                    }
                };
                s
            }
            FunctionKind::ApplyBonus { enchantment, formula } => {
                let Some(tool) = ctx.params.tool.clone() else { return s };
                let level = crate::enchant::item_enchantment_level(enchantment, &tool);
                let count = s.get_count();
                s.count = match formula {
                    BonusFormula::Binomial { extra, probability } => {
                        let mut c = count;
                        for _ in 0..(level + extra) {
                            if ctx.rng.next_float() < *probability {
                                c += 1;
                            }
                        }
                        c
                    }
                    BonusFormula::Uniform { multiplier } => count + ctx.rng.next_int_bound(multiplier * level + 1),
                    BonusFormula::OreDrops => {
                        if level > 0 {
                            let bonus = (ctx.rng.next_int_bound(level + 2) - 1).max(0);
                            count * (bonus + 1)
                        } else {
                            count
                        }
                    }
                };
                s
            }
            FunctionKind::SetLootTable { table, seed } => {
                if s.is_empty() {
                    return s;
                }
                let mut c = Compound::new();
                c.insert("loot_table".into(), Tag::String(table.clone()));
                if *seed != 0 {
                    c.insert("seed".into(), Tag::Long(*seed));
                }
                s.set_component("minecraft:container_loot", Tag::Compound(c));
                s
            }
            FunctionKind::ExplosionDecay => {
                if let Some(r) = ctx.params.explosion_radius {
                    let p = 1.0 / r;
                    let mut n = 0;
                    for _ in 0..s.get_count() {
                        if ctx.rng.next_float() <= p {
                            n += 1;
                        }
                    }
                    s.count = n;
                }
                s
            }
            FunctionKind::SetLore { lore, op } => {
                let old: Vec<Tag> = s.component("minecraft:lore").and_then(|t| crate::item::components_list(&t)).unwrap_or_default();
                if old.is_empty() && lore.is_empty() {
                    s.set_component("minecraft:lore", Tag::List(List::Empty));
                    return s;
                }
                let new = op.apply(&old, lore, 256);
                s.set_component("minecraft:lore", Tag::List(List::from_tags(new)));
                s
            }
            FunctionKind::CopyCustomData { source, ops } => {
                let src: Option<Tag> = match source {
                    NbtSource::Storage(id) => Some(Tag::Compound(ctx.world.storage(id).unwrap_or_default())),
                    NbtSource::Context(ArgSource::BlockEntity) => ctx.params.block_entity.as_ref().map(|(_, n)| Tag::Compound(n.clone())),
                    NbtSource::Context(ArgSource::Entity(t)) => ctx.params.entity(*t).and_then(|e| e.nbt.clone().map(Tag::Compound)),
                    NbtSource::Context(ArgSource::Tool) => None,
                };
                let Some(src) = src else { return s };
                let mut result: Option<Tag> = None;
                for op in ops {
                    let Ok(found) = op.source.get(&src) else { continue };
                    if found.is_empty() {
                        continue;
                    }
                    let target = result.get_or_insert_with(|| {
                        Tag::Compound(s.component("minecraft:custom_data").and_then(|t| t.as_compound().cloned()).unwrap_or_default())
                    });
                    match op.op.as_str() {
                        "replace" => {
                            let _ = op.target.set(target, found.last().cloned().unwrap_or(Tag::Compound(Compound::new())));
                        }
                        "append" => {
                            let _ = op.target.append_all(target, &found);
                        }
                        _ => {
                            let _ = op.target.merge_all(target, &found);
                        }
                    }
                }
                if let Some(Tag::Compound(c)) = result {
                    set_custom_data(&mut s, c);
                }
                s
            }
            FunctionKind::CopyState { properties, .. } => {
                if let Some(state) = ctx.params.block_state {
                    let mut cur = s.component("minecraft:block_state").and_then(|t| t.as_compound().cloned()).unwrap_or_default();
                    for p in properties {
                        if let Some(v) = state.get(p) {
                            cur.insert(p.clone(), Tag::String(v.to_owned()));
                        }
                    }
                    s.set_component("minecraft:block_state", Tag::Compound(cur));
                }
                s
            }
            FunctionKind::SetPotion(p) => {
                let mut cur = match s.component("minecraft:potion_contents").map(|t| t.into_owned()) {
                    Some(Tag::Compound(c)) => c,
                    Some(Tag::String(id)) => {
                        let mut c = Compound::new();
                        c.insert("potion".into(), Tag::String(id));
                        c
                    }
                    _ => Compound::new(),
                };
                cur.insert("potion".into(), Tag::String(p.clone()));
                s.set_component("minecraft:potion_contents", Tag::Compound(cur));
                s
            }
            FunctionKind::SetInstrument(set) => {
                if !set.0.is_empty() {
                    let i = ctx.rng.next_int_bound(set.0.len() as i32) as usize;
                    s.set_component("minecraft:instrument", Tag::String(set.0[i].clone()));
                }
                s
            }
            FunctionKind::Sequence(list) => {
                for f in list {
                    s = ctx.apply(f, s);
                }
                s
            }
            FunctionKind::CopyComponents { source, include, exclude } => {
                let comps: Option<Compound> = match source {
                    ArgSource::BlockEntity => ctx.params.block_entity.as_ref().map(|(t, n)| super::block_entity_components(t, n)),
                    ArgSource::Entity(t) => ctx.params.entity(*t).map(|e| e.components.clone()),
                    ArgSource::Tool => ctx.params.tool.as_ref().map(item_component_map),
                };
                let Some(comps) = comps else { return s };
                for (k, v) in comps {
                    if exclude.as_ref().is_some_and(|e| e.contains(&k)) || include.as_ref().is_some_and(|i| !i.contains(&k)) {
                        continue;
                    }
                    s.set_component(&k, v);
                }
                s
            }
            FunctionKind::SetOminousBottleAmplifier(p) => {
                let v = ctx.int_provider(p).map(|p| p.get_int(ctx)).unwrap_or(0).clamp(0, 4);
                s.set_component("minecraft:ominous_bottle_amplifier", Tag::Int(v));
                s
            }
            FunctionKind::Discard => ItemStack::EMPTY,
            FunctionKind::Unimplemented(n) => {
                warn_once(&format!("loot function {n} (item left unchanged)"));
                s
            }
        }
    }
}

/// All components of an item stack (defaults + patch) as a compound.
fn item_component_map(s: &ItemStack) -> Compound {
    let mut c = Compound::new();
    if let Some(Value::Object(m)) = crate::item::default_components(s.item) {
        for k in m.keys() {
            if let Some(v) = s.component(k) {
                c.insert(k.clone(), v.into_owned());
            }
        }
    }
    for comp in &s.added {
        if let (Some(name), crate::item::ComponentValue::Nbt(t)) = (crate::item::component_type_name(comp.type_id), &comp.value) {
            c.insert(name.to_owned(), t.clone());
        }
    }
    c
}

/// vanilla `Filterable.codec(c)` value → its encoded form `{raw, filtered?}`.
fn filterable(v: &Value, text: bool) -> Tag {
    let conv = |x: &Value| if text { text_json_to_nbt(x) } else { crate::item::json_nbt::json_to_nbt(x) };
    match v {
        Value::Object(o) if o.contains_key("raw") => {
            let mut c = Compound::new();
            c.insert("raw".into(), conv(&o["raw"]));
            if let Some(f) = o.get("filtered") {
                c.insert("filtered".into(), conv(f));
            }
            Tag::Compound(c)
        }
        other => {
            let mut c = Compound::new();
            c.insert("raw".into(), conv(other));
            Tag::Compound(c)
        }
    }
}

/// Component JSON value → NBT, with text components in their NBT form and the canonical
/// (vanilla codec) shapes of book contents.
pub fn component_value(name: &str, v: &Value) -> Tag {
    match name {
        "minecraft:written_book_content" | "minecraft:writable_book_content" => {
            let text = name == "minecraft:written_book_content";
            let Value::Object(o) = v else { return crate::item::json_nbt::json_to_nbt(v) };
            let mut c = Compound::new();
            for (k, e) in o {
                let t = match k.as_str() {
                    "title" => filterable(e, false),
                    "pages" => match e {
                        Value::Array(a) => Tag::List(List::from_tags(a.iter().map(|p| filterable(p, text)).collect())),
                        _ => continue,
                    },
                    // optionalFieldOf defaults are not encoded
                    "generation" if e.as_i64() == Some(0) => continue,
                    "resolved" if e.as_bool() == Some(false) => continue,
                    _ => crate::item::json_nbt::component_json_to_nbt(name, e),
                };
                c.insert(k.clone(), t);
            }
            Tag::Compound(c)
        }
        "minecraft:custom_name" | "minecraft:item_name" => text_json_to_nbt(v),
        "minecraft:lore" => match v {
            Value::Array(a) => Tag::List(List::from_tags(a.iter().map(text_json_to_nbt).collect())),
            _ => text_json_to_nbt(v),
        },
        _ => crate::item::json_nbt::component_json_to_nbt(name, v),
    }
}

/// vanilla `CompoundTag.merge` (deep merge of compounds; other tags replaced)
pub fn merge_compound(into: &mut Compound, from: &Compound) {
    for (k, v) in from {
        match (into.get_mut(k), v) {
            (Some(Tag::Compound(a)), Tag::Compound(b)) => merge_compound(a, b),
            _ => {
                into.insert(k.clone(), v.clone());
            }
        }
    }
}

/// vanilla `CustomData.set`: an empty tag removes the component
fn set_custom_data(s: &mut ItemStack, c: Compound) {
    if c.is_empty() {
        s.remove_component("minecraft:custom_data");
        s.unset("minecraft:custom_data");
    } else {
        s.set_component("minecraft:custom_data", Tag::Compound(c));
    }
}
