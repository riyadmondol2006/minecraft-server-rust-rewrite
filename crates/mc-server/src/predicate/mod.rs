//! Data-driven predicates shared by loot tables, advancements, enchantments and commands
//! (vanilla `net.minecraft.advancements.predicates` + `core.component.predicates`).
//!
//! Predicates are parsed once from data-pack JSON into Rust values ([`ItemPredicate`],
//! [`block::BlockPredicate`], [`block::LocationPredicate`], [`entity::EntityPredicate`], ...)
//! and evaluated against item stacks, block states, a [`WorldView`] and entity snapshots.
//! Sub-predicates whose game mechanics mcrs does not have yet parse fine but evaluate to
//! `false` with a one-time `unimplemented:` warning (never silently `true`).
//!
//! OWNERSHIP: agent C.

pub mod block;
pub mod entity;

use std::borrow::Cow;
use std::collections::HashSet;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::BlockPos;
use serde_json::Value;

use crate::item::ItemStack;

pub type PResult<T> = Result<T, String>;

/// Log once per message (`unimplemented:` paths that evaluate to false).
pub fn warn_once(msg: &str) {
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.get_or_insert_with(HashSet::new).insert(msg.to_owned()) {
        tracing::warn!("unimplemented: {msg}");
    }
}

// ---- registries and tags available at load time -------------------------------------------------

/// Tag lookup for parsing (all registries' tags from the loaded data packs): at load time from
/// the data registries, later (commands) from the installed [`crate::item::resources::Resources`].
pub struct Tags<'a> {
    src: TagSrc<'a>,
}

enum TagSrc<'a> {
    Regs(&'a mc_registry::DataRegistries),
    Res(&'a crate::item::resources::Resources),
}

impl<'a> Tags<'a> {
    pub fn new(regs: &'a mc_registry::DataRegistries) -> Tags<'a> {
        Tags { src: TagSrc::Regs(regs) }
    }
    pub fn from_resources(res: &'a crate::item::resources::Resources) -> Tags<'a> {
        Tags { src: TagSrc::Res(res) }
    }
    /// Ids of tag `tag` (qualified, without `#`) in `registry`.
    pub fn ids(&self, registry: &str, tag: &str) -> Option<&Vec<u32>> {
        let all = match self.src {
            TagSrc::Regs(r) => r.all_tags(),
            TagSrc::Res(r) => &r.tags,
        };
        all.get(registry)?.get(&mc_registry::qualified(tag))
    }
    /// Entry names of a dynamic registry in registry order.
    pub fn names(&self, registry: &str) -> Vec<String> {
        match self.src {
            TagSrc::Regs(r) => r.entry_names(registry).map(|v| v.into_iter().map(str::to_owned).collect()).unwrap_or_default(),
            TagSrc::Res(r) => r.registry_names.get(registry).cloned().unwrap_or_default(),
        }
    }
    /// The JSON of a dynamic registry entry (load time only).
    pub fn json(&self, registry: &str, name: &str) -> Option<&'a serde_json::Value> {
        match self.src {
            TagSrc::Regs(r) => r.get_json(registry, name),
            TagSrc::Res(_) => None,
        }
    }
}

/// A resolved `HolderSet` over a static registry (protocol ids, sorted).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdSet(pub Vec<u32>);

impl IdSet {
    pub fn contains(&self, id: u32) -> bool {
        self.0.binary_search(&id).is_ok()
    }
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().copied()
    }
}

/// A resolved `HolderSet` over a dynamic registry (entry names, in set order).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameSet(pub Vec<String>);

impl NameSet {
    pub fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|n| n == name)
    }
}

fn set_elements(v: &Value) -> PResult<Vec<String>> {
    match v {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(a) => a
            .iter()
            .map(|e| e.as_str().map(str::to_owned).ok_or_else(|| "holder set elements must be ids".to_owned()))
            .collect(),
        _ => Err("expected a holder set (id, #tag or list of ids)".into()),
    }
}

/// Parse a `HolderSet` of a static registry (`minecraft:item`, `minecraft:block`, ...): `"id"`,
/// `"#tag"` or `["id", ...]`. Unknown ids/tags are an error, like vanilla.
pub fn parse_id_set(v: &Value, registry: &str, tags: &Tags) -> PResult<IdSet> {
    let reg = mc_data::registry::by_name(registry).ok_or_else(|| format!("unknown static registry {registry}"))?;
    let mut out = Vec::new();
    match v {
        Value::String(s) if s.starts_with('#') => {
            let ids = tags.ids(registry, &s[1..]).ok_or_else(|| format!("unknown tag {s} in {registry}"))?;
            out.extend(ids.iter().copied());
        }
        _ => {
            for e in set_elements(v)? {
                let id = reg.id_of(&mc_registry::qualified(&e)).ok_or_else(|| format!("unknown {registry} entry {e}"))?;
                out.push(id);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(IdSet(out))
}

/// Parse a `HolderSet` of a dynamic registry (`minecraft:enchantment`, `minecraft:worldgen/biome`,
/// ...). Order is kept (vanilla iterates holder sets in order: tag order or list order).
pub fn parse_name_set(v: &Value, registry: &str, tags: &Tags) -> PResult<NameSet> {
    let names = tags.names(registry);
    match v {
        Value::String(s) if s.starts_with('#') => {
            let ids = tags.ids(registry, &s[1..]).ok_or_else(|| format!("unknown tag {s} in {registry}"))?;
            Ok(NameSet(ids.iter().filter_map(|i| names.get(*i as usize).cloned()).collect()))
        }
        _ => {
            let mut out = Vec::new();
            for e in set_elements(v)? {
                let q = mc_registry::qualified(&e);
                if !names.is_empty() && !names.contains(&q) {
                    return Err(format!("unknown {registry} entry {e}"));
                }
                out.push(q);
            }
            Ok(NameSet(out))
        }
    }
}

// ---- bounds (vanilla MinMaxBounds) ------------------------------------------------------------------

/// vanilla `MinMaxBounds.Ints`
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ints {
    pub min: Option<i32>,
    pub max: Option<i32>,
}

impl Ints {
    pub const ANY: Ints = Ints { min: None, max: None };
    pub fn exactly(v: i32) -> Ints {
        Ints { min: Some(v), max: Some(v) }
    }
    pub fn is_any(&self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
    pub fn matches(&self, v: i32) -> bool {
        self.min.is_none_or(|m| m <= v) && self.max.is_none_or(|m| m >= v)
    }
    /// vanilla matchesSqr (bounds squared as longs)
    pub fn matches_sqr(&self, v: i64) -> bool {
        let sq = |x: i32| (x as i64) * (x as i64);
        self.min.is_none_or(|m| sq(m) <= v) && self.max.is_none_or(|m| sq(m) >= v)
    }
    /// Codec: a number (exact) or `{min, max}`; swapped bounds are an error.
    pub fn parse(v: &Value) -> PResult<Ints> {
        let b = match v {
            Value::Number(n) => {
                let x = num_i32(n);
                Ints { min: Some(x), max: Some(x) }
            }
            Value::Object(o) => Ints {
                min: o.get("min").and_then(|v| v.as_number()).map(num_i32),
                max: o.get("max").and_then(|v| v.as_number()).map(num_i32),
            },
            _ => return Err("expected an int range".into()),
        };
        if let (Some(a), Some(b)) = (b.min, b.max)
            && a > b
        {
            return Err("Swapped bounds".into());
        }
        Ok(b)
    }
    pub fn parse_opt(v: Option<&Value>) -> PResult<Ints> {
        v.map(Ints::parse).transpose().map(Option::unwrap_or_default)
    }
}

/// `Codec.INT` reading a JSON number (vanilla: `Number.intValue()`, truncation).
pub fn num_i32(n: &serde_json::Number) -> i32 {
    n.as_i64().map(|v| v as i32).unwrap_or_else(|| crate::loot::java_d2i(n.as_f64().unwrap_or(0.0)))
}

/// vanilla `MinMaxBounds.Doubles`
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Doubles {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Doubles {
    pub const ANY: Doubles = Doubles { min: None, max: None };
    pub fn is_any(&self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
    pub fn matches(&self, v: f64) -> bool {
        self.min.is_none_or(|m| m <= v) && self.max.is_none_or(|m| m >= v)
    }
    pub fn matches_sqr(&self, v: f64) -> bool {
        self.min.is_none_or(|m| m * m <= v) && self.max.is_none_or(|m| m * m >= v)
    }
    pub fn parse(v: &Value) -> PResult<Doubles> {
        let b = match v {
            Value::Number(n) => {
                let x = n.as_f64().unwrap_or(0.0);
                Doubles { min: Some(x), max: Some(x) }
            }
            Value::Object(o) => Doubles {
                min: o.get("min").and_then(|v| v.as_f64()),
                max: o.get("max").and_then(|v| v.as_f64()),
            },
            _ => return Err("expected a double range".into()),
        };
        if let (Some(a), Some(b)) = (b.min, b.max)
            && a > b
        {
            return Err("Swapped bounds".into());
        }
        Ok(b)
    }
    pub fn parse_opt(v: Option<&Value>) -> PResult<Doubles> {
        v.map(Doubles::parse).transpose().map(Option::unwrap_or_default)
    }
}

pub fn opt_bool(o: &serde_json::Map<String, Value>, k: &str) -> PResult<Option<bool>> {
    match o.get(k) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("{k}: expected a boolean")),
    }
}

pub fn obj(v: &Value) -> PResult<&serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| "expected an object".to_owned())
}

// ---- NBT predicate (vanilla NbtPredicate / NbtUtils.compareNbt) -----------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct NbtPredicate(pub Compound);

impl NbtPredicate {
    /// vanilla `TagParser.LENIENT_CODEC`: SNBT string or a compound.
    pub fn parse(v: &Value) -> PResult<NbtPredicate> {
        match v {
            Value::String(s) => match mc_nbt::parse_snbt(s).map_err(|e| format!("invalid SNBT: {e}"))? {
                Tag::Compound(c) => Ok(NbtPredicate(c)),
                _ => Err("expected a compound SNBT".into()),
            },
            Value::Object(_) => match crate::item::json_nbt::json_to_nbt(v) {
                Tag::Compound(c) => Ok(NbtPredicate(c)),
                _ => unreachable!(),
            },
            _ => Err("expected SNBT".into()),
        }
    }
    pub fn matches(&self, t: Option<&Tag>) -> bool {
        match t {
            Some(t) => compare_nbt(Some(&Tag::Compound(self.0.clone())), Some(t), true),
            None => false,
        }
    }
    pub fn matches_compound(&self, c: &Compound) -> bool {
        self.0.iter().all(|(k, v)| compare_nbt(Some(v), c.get(k), true))
    }
}

/// vanilla `NbtUtils.compareNbt(expected, actual, partialListMatches)`
pub fn compare_nbt(expected: Option<&Tag>, actual: Option<&Tag>, partial: bool) -> bool {
    let Some(e) = expected else { return true };
    let Some(a) = actual else { return false };
    if std::mem::discriminant(e) != std::mem::discriminant(a) {
        return false;
    }
    match (e, a) {
        (Tag::Compound(ec), Tag::Compound(ac)) => {
            ac.len() >= ec.len() && ec.iter().all(|(k, v)| compare_nbt(Some(v), ac.get(k), partial))
        }
        (Tag::List(el), Tag::List(al)) if partial => {
            if el.is_empty() {
                return al.is_empty();
            }
            if al.len() < el.len() {
                return false;
            }
            el.iter().all(|x| al.iter().any(|y| compare_nbt(Some(&x), Some(&y), partial)))
        }
        _ => e == a,
    }
}

// ---- item predicates --------------------------------------------------------------------------------

/// vanilla `ItemPredicate`
#[derive(Clone, Debug, Default)]
pub struct ItemPredicate {
    pub items: Option<IdSet>,
    pub count: Ints,
    pub components: ComponentMatchers,
}

/// vanilla `DataComponentMatchers` (`components` exact + `predicates` partial)
#[derive(Clone, Debug, Default)]
pub struct ComponentMatchers {
    pub exact: Vec<(String, Tag)>,
    pub partial: Vec<ComponentPredicate>,
}

/// vanilla `DataComponentPredicate` types (`DataComponentPredicates`)
#[derive(Clone, Debug)]
pub enum ComponentPredicate {
    Damage { durability: Ints, damage: Ints },
    Enchantments { stored: bool, list: Vec<EnchantmentPredicate> },
    Potions { potions: Option<NameSet>, effects: Option<Value> },
    CustomData(NbtPredicate),
    JukeboxPlayable(Option<NameSet>),
    Trim { material: Option<NameSet>, pattern: Option<NameSet> },
    /// vanilla `AnyValue`: a component type used as predicate type (component present)
    AnyValue(String),
    /// Parsed type mcrs cannot evaluate yet (evaluates to false).
    Unimplemented(String),
}

/// vanilla `EnchantmentPredicate`
#[derive(Clone, Debug)]
pub struct EnchantmentPredicate {
    pub enchantments: Option<NameSet>,
    pub levels: Ints,
}

impl EnchantmentPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<EnchantmentPredicate> {
        let o = obj(v)?;
        Ok(EnchantmentPredicate {
            enchantments: o.get("enchantments").map(|e| parse_name_set(e, "minecraft:enchantment", tags)).transpose()?,
            levels: Ints::parse_opt(o.get("levels"))?,
        })
    }
    /// vanilla containedIn(ItemEnchantments)
    pub fn contained_in(&self, ench: &[(String, i32)]) -> bool {
        if let Some(set) = &self.enchantments {
            return set.0.iter().any(|e| {
                let lvl = ench.iter().find(|(n, _)| n == e).map(|(_, l)| *l).unwrap_or(0);
                lvl != 0 && (self.levels.is_any() || self.levels.matches(lvl))
            });
        }
        if self.levels.is_any() {
            return !ench.is_empty();
        }
        ench.iter().any(|(_, l)| self.levels.matches(*l))
    }
}

/// Enchantments of an `ItemEnchantments` NBT value (`{name: level}`), in map order.
/// Whether an item `HolderSet` in persistent NBT form (`"id"`, `"#tag"` or a list of ids)
/// contains `item` (vanilla `HolderSet.contains` for component values such as `repairable`).
pub fn item_holder_set_contains(t: &Tag, item: i32) -> bool {
    let one = |s: &str| -> bool {
        if let Some(tag) = s.strip_prefix('#') {
            crate::item::resources::get().item_in_tag(tag, item)
        } else {
            mc_data::registries::ITEM.id_of(&mc_registry::qualified(s)) == Some(item as u32)
        }
    };
    match t {
        Tag::String(s) => one(s),
        Tag::List(l) => l.iter().any(|e| e.as_str().is_some_and(one)),
        _ => false,
    }
}

pub fn enchantment_levels(t: Option<&Tag>) -> Vec<(String, i32)> {
    match t.and_then(|t| t.as_compound()) {
        Some(c) => c.iter().filter_map(|(k, v)| v.as_i32().map(|l| (mc_registry::qualified(k), l))).collect(),
        None => Vec::new(),
    }
}

impl ItemPredicate {
    pub fn parse(v: &Value, tags: &Tags) -> PResult<ItemPredicate> {
        let o = obj(v)?;
        Ok(ItemPredicate {
            items: o.get("items").map(|i| parse_id_set(i, "minecraft:item", tags)).transpose()?,
            count: Ints::parse_opt(o.get("count"))?,
            components: ComponentMatchers::parse(o, tags)?,
        })
    }
    /// vanilla ItemPredicate.test
    pub fn test(&self, s: &ItemStack) -> bool {
        if let Some(items) = &self.items
            && (s.is_empty() || !items.contains(s.item as u32))
        {
            return false;
        }
        self.count.matches(s.count) && self.components.test(s)
    }
}

impl ComponentMatchers {
    pub fn parse(o: &serde_json::Map<String, Value>, tags: &Tags) -> PResult<ComponentMatchers> {
        let mut m = ComponentMatchers::default();
        if let Some(c) = o.get("components") {
            for (k, v) in obj(c)? {
                let name = mc_registry::qualified(k);
                if crate::item::component_type_id(&name).is_none() {
                    return Err(format!("unknown component type {k}"));
                }
                m.exact.push((name.clone(), crate::item::json_nbt::component_json_to_nbt(&name, v)));
            }
        }
        if let Some(p) = o.get("predicates") {
            for (k, v) in obj(p)? {
                m.partial.push(ComponentPredicate::parse(&mc_registry::qualified(k), v, tags)?);
            }
        }
        Ok(m)
    }
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.partial.is_empty()
    }
    /// vanilla DataComponentMatchers.test over an item stack's components
    pub fn test(&self, s: &ItemStack) -> bool {
        self.test_getter(&|name| s.component(name))
    }
    /// Test against any component source (items, block entities, entities).
    pub fn test_getter<'a>(&self, get: &dyn Fn(&str) -> Option<Cow<'a, Tag>>) -> bool {
        for (name, expected) in &self.exact {
            match get(name) {
                Some(v) if crate::item::json_nbt::nbt_eq(&v, expected) => {}
                _ => return false,
            }
        }
        self.partial.iter().all(|p| p.matches(get))
    }
}

impl ComponentPredicate {
    pub fn parse(name: &str, v: &Value, tags: &Tags) -> PResult<ComponentPredicate> {
        Ok(match name {
            "minecraft:damage" => {
                let o = obj(v)?;
                ComponentPredicate::Damage { durability: Ints::parse_opt(o.get("durability"))?, damage: Ints::parse_opt(o.get("damage"))? }
            }
            "minecraft:enchantments" | "minecraft:stored_enchantments" => {
                let list = v.as_array().ok_or("expected a list of enchantment predicates")?;
                ComponentPredicate::Enchantments {
                    stored: name == "minecraft:stored_enchantments",
                    list: list.iter().map(|e| EnchantmentPredicate::parse(e, tags)).collect::<PResult<_>>()?,
                }
            }
            "minecraft:potion_contents" => {
                let o = obj(v)?;
                ComponentPredicate::Potions {
                    potions: o.get("potions").map(|p| parse_name_set(p, "minecraft:potion", tags)).transpose()?,
                    effects: o.get("effects").cloned(),
                }
            }
            "minecraft:custom_data" => ComponentPredicate::CustomData(NbtPredicate::parse(v)?),
            "minecraft:jukebox_playable" => {
                let o = obj(v)?;
                ComponentPredicate::JukeboxPlayable(o.get("song").map(|s| parse_name_set(s, "minecraft:jukebox_song", tags)).transpose()?)
            }
            "minecraft:trim" => {
                let o = obj(v)?;
                ComponentPredicate::Trim {
                    material: o.get("material").map(|s| parse_name_set(s, "minecraft:trim_material", tags)).transpose()?,
                    pattern: o.get("pattern").map(|s| parse_name_set(s, "minecraft:trim_pattern", tags)).transpose()?,
                }
            }
            "minecraft:container"
            | "minecraft:bundle_contents"
            | "minecraft:firework_explosion"
            | "minecraft:fireworks"
            | "minecraft:writable_book_content"
            | "minecraft:written_book_content"
            | "minecraft:attribute_modifiers"
            | "minecraft:villager/variant" => ComponentPredicate::Unimplemented(name.to_owned()),
            // vanilla Type.CODEC: either a predicate type or any component type (AnyValue)
            _ if crate::item::component_type_id(name).is_some() => ComponentPredicate::AnyValue(name.to_owned()),
            _ => return Err(format!("unknown item sub-predicate type {name}")),
        })
    }

    pub fn matches<'a>(&self, get: &dyn Fn(&str) -> Option<Cow<'a, Tag>>) -> bool {
        match self {
            ComponentPredicate::Damage { durability, damage } => {
                let Some(d) = get("minecraft:damage").and_then(|t| t.as_i32()) else { return false };
                let max = get("minecraft:max_damage").and_then(|t| t.as_i32()).unwrap_or(0);
                durability.matches(max.wrapping_sub(d)) && damage.matches(d)
            }
            ComponentPredicate::Enchantments { stored, list } => {
                // vanilla SingleComponentItemPredicate: component absent → false
                let t = get(if *stored { "minecraft:stored_enchantments" } else { "minecraft:enchantments" });
                let Some(t) = t else { return false };
                let levels = enchantment_levels(Some(&t));
                list.iter().all(|p| p.contained_in(&levels))
            }
            ComponentPredicate::Potions { potions, effects } => {
                let Some(t) = get("minecraft:potion_contents") else { return false };
                let potion = match &*t {
                    Tag::String(s) => Some(mc_registry::qualified(s)),
                    Tag::Compound(c) => c.get("potion").and_then(|p| p.as_str()).map(mc_registry::qualified),
                    _ => None,
                };
                if let Some(set) = potions
                    && !potion.as_deref().is_some_and(|p| set.contains(p))
                {
                    return false;
                }
                if effects.is_some() {
                    warn_once("potion_contents effects predicate (CollectionPredicate over mob effects)");
                    return false;
                }
                true
            }
            ComponentPredicate::CustomData(p) => match get("minecraft:custom_data") {
                Some(t) => p.matches(Some(&t)),
                // vanilla: getOrDefault(CUSTOM_DATA, EMPTY).matchedBy(tag)
                None => p.0.is_empty(),
            },
            ComponentPredicate::JukeboxPlayable(song) => {
                let Some(t) = get("minecraft:jukebox_playable") else { return false };
                match song {
                    None => true,
                    Some(set) => {
                        let s = match &*t {
                            Tag::String(s) => Some(s.clone()),
                            Tag::Compound(c) => c.get("song").and_then(|v| v.as_str()).map(str::to_owned),
                            _ => None,
                        };
                        s.is_some_and(|s| set.contains(&mc_registry::qualified(&s)))
                    }
                }
            }
            ComponentPredicate::Trim { material, pattern } => {
                let Some(t) = get("minecraft:trim") else { return false };
                let c = t.as_compound();
                let field = |k: &str| c.and_then(|c| c.get(k)).and_then(|v| v.as_str()).map(mc_registry::qualified);
                material.as_ref().is_none_or(|m| field("material").is_some_and(|x| m.contains(&x)))
                    && pattern.as_ref().is_none_or(|p| field("pattern").is_some_and(|x| p.contains(&x)))
            }
            ComponentPredicate::AnyValue(n) => get(n).is_some(),
            ComponentPredicate::Unimplemented(n) => {
                warn_once(&format!("item sub-predicate {n}"));
                false
            }
        }
    }
}

// ---- the world as predicates see it --------------------------------------------------------------

/// Read access to one dimension for location/block predicates and loot (vanilla `ServerLevel`
/// as used by predicates). Implemented for the live game (`loot::world`) and test fixtures.
pub trait WorldView {
    /// `minecraft:overworld`, ...
    fn dimension(&self) -> &str;
    fn is_loaded(&self, pos: BlockPos) -> bool;
    fn block_state(&self, pos: BlockPos) -> mc_data::BlockState;
    /// Block entity at `pos`: type name and `saveWithFullMetadata` NBT.
    fn block_entity(&self, pos: BlockPos) -> Option<(String, Compound)>;
    fn biome(&self, pos: BlockPos) -> Option<String>;
    fn can_see_sky(&self, pos: BlockPos) -> bool;
    /// vanilla `getMaxLocalRawBrightness`; `None` if mcrs has no light value there.
    fn max_local_raw_brightness(&self, pos: BlockPos) -> Option<i32>;
    /// vanilla `structureManager().getStructureWithPieceAt(pos, set).isValid()`; `None` when the
    /// structure data is not available.
    fn structure_with_piece_at(&self, pos: BlockPos, set: &NameSet) -> Option<bool>;
    fn is_raining(&self) -> bool;
    fn is_thundering(&self) -> bool;
    /// Total ticks of a world clock (`minecraft:overworld`, ...).
    fn clock_ticks(&self, clock: &str) -> Option<i64>;
    fn world_seed(&self) -> i64;
    /// Scoreboard value of `holder` (player name / entity UUID string) for `objective`.
    fn score(&self, _holder: &str, _objective: &str) -> Option<i32> {
        None
    }
    /// Whether `objective` exists.
    fn has_objective(&self, _objective: &str) -> bool {
        false
    }
    /// Command storage (`/data storage`) compound.
    fn storage(&self, _id: &str) -> Option<Compound> {
        None
    }
    /// Game time (ticks).
    fn game_time(&self) -> i64;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounds() {
        let b = Ints::parse(&json!({"min": 1})).unwrap();
        assert!(b.matches(1) && b.matches(100) && !b.matches(0));
        assert!(Ints::parse(&json!(3)).unwrap().matches(3));
        assert!(Ints::parse(&json!({"min": 3, "max": 1})).is_err());
        assert!(Ints::exactly(2).matches_sqr(4));
    }

    #[test]
    fn compare_nbt_partial_lists() {
        let e = mc_nbt::parse_snbt("{a:[1,2],b:{c:1b}}").unwrap();
        let a = mc_nbt::parse_snbt("{a:[3,2,1],b:{c:1b,d:2},x:5}").unwrap();
        assert!(compare_nbt(Some(&e), Some(&a), true));
        assert!(!compare_nbt(Some(&e), Some(&a), false));
        let empty = mc_nbt::parse_snbt("{a:[]}").unwrap();
        assert!(!compare_nbt(Some(&empty), Some(&a), true));
        // types must match exactly (1b != 1)
        let t = mc_nbt::parse_snbt("{b:{c:1}}").unwrap();
        assert!(!compare_nbt(Some(&t), Some(&a), true));
    }
}
