//! Loot tables (vanilla 26.3 `net.minecraft.world.level.storage.loot`): tables, pools, entries,
//! item functions ("modifiers"), conditions ("predicates"), context number providers, loot
//! contexts and parameters, plus the entry points other systems call:
//!
//! * [`block_drops`] — vanilla `Block.getDrops` (agent B's block breaking / explosions);
//! * [`entity_drops`] — vanilla `LivingEntity.dropFromLootTable` (agent A's mob deaths);
//! * [`unpack_container`] — vanilla `RandomizableContainer.unpackLootTable` (chests, barrels,
//!   shulker boxes, ... on open/break/hopper access);
//! * [`LootTable::get_random_items`] / [`LootTable::fill`] for commands (`/loot`) and fishing.
//!
//! The JSON is parsed once ([`LootData::load`]) into typed values; references (`"minecraft:..."`
//! strings where vanilla accepts a registry holder) are resolved at evaluation time against the
//! active [`crate::item::resources::Resources`], like vanilla's late-bound holders.
//!
//! OWNERSHIP: agent C.

pub mod block_tables;
pub mod condition;
pub mod function;
pub mod number;
pub mod sequences;
pub mod world;

use std::collections::HashMap;
use std::sync::Arc;

use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};
#[cfg(test)]
use mc_protocol::types::BlockPos;
use mc_protocol::types::Vec3;
use mc_worldgen::random::Rng;
use serde_json::Value;

pub use condition::Condition;
pub use function::Function;
pub use number::{FloatProvider, IntProvider};

use crate::item::ItemStack;
use crate::item::resources::Resources;
use crate::predicate::entity::{DamageSourceSnapshot, EntitySnapshot};
use crate::predicate::{IdSet, PResult, Tags, WorldView, obj, parse_id_set};

/// A registry holder: an inline value or a reference resolved through [`LootData`].
#[derive(Clone, Debug)]
pub enum Holder<T> {
    Direct(Arc<T>),
    Ref(String),
}

/// Java `(int) d` for doubles: truncation toward zero, NaN → 0, saturating.
pub fn java_d2i(d: f64) -> i32 {
    if d.is_nan() {
        0
    } else if d >= i32::MAX as f64 {
        i32::MAX
    } else if d <= i32::MIN as f64 {
        i32::MIN
    } else {
        d as i32
    }
}

/// vanilla `Mth.floor(float)`
pub fn floor_f(v: f32) -> i32 {
    java_d2i((v as f64).floor())
}

/// vanilla `Mth.nextInt(random, min, max)`
pub fn next_int_between(rng: &mut dyn Rng, min: i32, max: i32) -> i32 {
    if min >= max { min } else { rng.next_int_bound(max.wrapping_sub(min).wrapping_add(1)).wrapping_add(min) }
}

/// vanilla `Mth.nextFloat(random, min, max)`
pub fn next_float_between(rng: &mut dyn Rng, min: f32, max: f32) -> f32 {
    if min >= max { min } else { rng.next_float() * (max - min) + min }
}

// ---- parameters and context ------------------------------------------------------------------------

/// vanilla `LootParams` (+ `LootContextParams`). Entities are snapshots (see
/// [`crate::predicate::entity`]).
#[derive(Clone, Debug, Default)]
pub struct LootParams {
    pub origin: Option<Vec3>,
    pub this_entity: Option<Arc<EntitySnapshot>>,
    pub interacting_entity: Option<Arc<EntitySnapshot>>,
    pub target_entity: Option<Arc<EntitySnapshot>>,
    pub attacking_entity: Option<Arc<EntitySnapshot>>,
    pub direct_attacking_entity: Option<Arc<EntitySnapshot>>,
    pub last_damage_player: Option<Arc<EntitySnapshot>>,
    pub damage_source: Option<DamageSourceSnapshot>,
    pub tool: Option<ItemStack>,
    pub block_state: Option<BlockState>,
    /// Block entity: type name + `saveWithFullMetadata` NBT.
    pub block_entity: Option<(String, Compound)>,
    pub explosion_radius: Option<f32>,
    pub enchantment_level: Option<i32>,
    pub enchantment_active: Option<bool>,
    pub additional_cost_component_allowed: bool,
    pub luck: f32,
    /// vanilla `LootParams.dynamicDrops` (`minecraft:contents`, `minecraft:sherds`, ...)
    pub dynamic_drops: HashMap<String, Vec<ItemStack>>,
}

/// vanilla `LootContext.EntityTarget`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityTarget {
    This,
    Attacker,
    DirectAttacker,
    AttackingPlayer,
    TargetEntity,
    InteractingEntity,
}

impl EntityTarget {
    pub fn parse(v: &Value) -> PResult<EntityTarget> {
        Ok(match v.as_str().ok_or("entity target must be a string")? {
            "this" => EntityTarget::This,
            "attacker" => EntityTarget::Attacker,
            "direct_attacker" => EntityTarget::DirectAttacker,
            "attacking_player" => EntityTarget::AttackingPlayer,
            "target_entity" => EntityTarget::TargetEntity,
            "interacting_entity" => EntityTarget::InteractingEntity,
            s => return Err(format!("Invalid entity target {s}")),
        })
    }
}

impl LootParams {
    pub fn entity(&self, t: EntityTarget) -> Option<&Arc<EntitySnapshot>> {
        match t {
            EntityTarget::This => self.this_entity.as_ref(),
            EntityTarget::Attacker => self.attacking_entity.as_ref(),
            EntityTarget::DirectAttacker => self.direct_attacking_entity.as_ref(),
            EntityTarget::AttackingPlayer => self.last_damage_player.as_ref(),
            EntityTarget::TargetEntity => self.target_entity.as_ref(),
            EntityTarget::InteractingEntity => self.interacting_entity.as_ref(),
        }
    }
}

/// vanilla `LootContext`
pub struct LootContext<'a> {
    pub params: &'a LootParams,
    pub rng: &'a mut dyn Rng,
    pub world: &'a dyn WorldView,
    pub res: &'a Resources,
    visited: Vec<usize>,
}

impl<'a> LootContext<'a> {
    pub fn new(params: &'a LootParams, rng: &'a mut dyn Rng, world: &'a dyn WorldView, res: &'a Resources) -> Self {
        LootContext { params, rng, world, res, visited: Vec::new() }
    }
    pub fn luck(&self) -> f32 {
        self.params.luck
    }
    pub fn table(&self, h: &Holder<LootTable>) -> Option<Arc<LootTable>> {
        match h {
            Holder::Direct(t) => Some(t.clone()),
            Holder::Ref(id) => self.res.loot.tables.get(id).cloned(),
        }
    }
    pub fn condition(&self, h: &Holder<Condition>) -> Option<Arc<Condition>> {
        match h {
            Holder::Direct(t) => Some(t.clone()),
            Holder::Ref(id) => self.res.loot.predicates.get(id).cloned(),
        }
    }
    pub fn function(&self, h: &Holder<Function>) -> Option<Arc<Function>> {
        match h {
            Holder::Direct(t) => Some(t.clone()),
            Holder::Ref(id) => self.res.loot.modifiers.get(id).cloned(),
        }
    }
    pub fn int_provider(&self, h: &Holder<IntProvider>) -> Option<Arc<IntProvider>> {
        match h {
            Holder::Direct(t) => Some(t.clone()),
            Holder::Ref(id) => self.res.loot.int_providers.get(id).cloned(),
        }
    }
    pub fn float_provider(&self, h: &Holder<FloatProvider>) -> Option<Arc<FloatProvider>> {
        match h {
            Holder::Direct(t) => Some(t.clone()),
            Holder::Ref(id) => self.res.loot.float_providers.get(id).cloned(),
        }
    }
    /// Test an optional condition holder (absent → true; unresolvable reference → false).
    pub fn test(&mut self, h: &Option<Holder<Condition>>) -> bool {
        match h {
            None => true,
            Some(h) => match self.condition(h) {
                Some(c) => c.test(self),
                None => {
                    tracing::warn!("unbound predicate reference {:?}", h);
                    false
                }
            },
        }
    }
    /// Apply an optional function holder.
    pub fn apply(&mut self, h: &Holder<Function>, s: ItemStack) -> ItemStack {
        match self.function(h) {
            Some(f) => f.apply(s, self),
            None => {
                tracing::warn!("unbound item modifier reference {:?}", h);
                s
            }
        }
    }
}

// ---- tables, pools, entries ------------------------------------------------------------------------

/// vanilla `LootTable`
#[derive(Clone, Debug, Default)]
pub struct LootTable {
    /// `type` (LootContextParamSets name)
    pub param_set: String,
    pub random_sequence: Option<String>,
    pub pools: Vec<LootPool>,
    pub modifier: Option<Holder<Function>>,
}

/// vanilla `LootPool`
#[derive(Clone, Debug)]
pub struct LootPool {
    pub entries: Vec<Entry>,
    pub condition: Option<Holder<Condition>>,
    pub modifier: Option<Holder<Function>>,
    pub rolls: Holder<IntProvider>,
    pub bonus_rolls: Holder<FloatProvider>,
}

/// vanilla `LootPoolEntryContainer`
#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: EntryKind,
    pub condition: Option<Holder<Condition>>,
    pub modifier: Option<Holder<Function>>,
}

#[derive(Clone, Debug)]
pub enum EntryKind {
    Item { item: i32, weight: i32, quality: i32 },
    Empty { weight: i32, quality: i32 },
    Tag { items: IdSet, expand: bool, weight: i32, quality: i32 },
    Table { value: Vec<Holder<LootTable>>, expand: bool, weight: i32, quality: i32 },
    Dynamic { name: String, weight: i32, quality: i32 },
    Alternatives(Vec<Entry>),
    Sequence(Vec<Entry>),
    Group(Vec<Entry>),
}

/// An expanded pool entry (vanilla `LootPoolEntry`) with the modifiers of its containers, inner
/// first (vanilla `adjustOutput` wrapping order).
struct Candidate<'e> {
    leaf: Leaf<'e>,
    weight: i32,
    quality: i32,
    mods: Vec<&'e Holder<Function>>,
}

enum Leaf<'e> {
    Item(i32),
    Empty,
    TagAll(&'e IdSet),
    Table(&'e Holder<LootTable>),
    Tables(&'e [Holder<LootTable>]),
    Dynamic(&'e str),
}

impl Candidate<'_> {
    /// vanilla `EntryBase.getWeight`: max(floor(weight + quality * luck), 0)
    fn weight(&self, luck: f32) -> i32 {
        floor_f(self.weight as f32 + self.quality as f32 * luck).max(0)
    }
}

impl Entry {
    /// vanilla `LootPoolEntryContainer.expand`
    fn expand<'e>(&'e self, ctx: &mut LootContext, outer: &[&'e Holder<Function>], out: &mut Vec<Candidate<'e>>) -> bool {
        if !ctx.test(&self.condition) {
            return false;
        }
        let mut mods: Vec<&'e Holder<Function>> = Vec::with_capacity(outer.len() + 1);
        if let Some(m) = &self.modifier {
            mods.push(m);
        }
        mods.extend_from_slice(outer);
        let single = |leaf, weight, quality, out: &mut Vec<Candidate<'e>>, mods: &[&'e Holder<Function>]| {
            out.push(Candidate { leaf, weight, quality, mods: mods.to_vec() });
            true
        };
        match &self.kind {
            EntryKind::Item { item, weight, quality } => single(Leaf::Item(*item), *weight, *quality, out, &mods),
            EntryKind::Empty { weight, quality } => single(Leaf::Empty, *weight, *quality, out, &mods),
            EntryKind::Dynamic { name, weight, quality } => single(Leaf::Dynamic(name), *weight, *quality, out, &mods),
            EntryKind::Tag { items, expand, weight, quality } => {
                if *expand {
                    for id in items.iter() {
                        out.push(Candidate { leaf: Leaf::Item(id as i32), weight: *weight, quality: *quality, mods: mods.clone() });
                    }
                    true
                } else {
                    single(Leaf::TagAll(items), *weight, *quality, out, &mods)
                }
            }
            EntryKind::Table { value, expand, weight, quality } => {
                if *expand {
                    for t in value {
                        out.push(Candidate { leaf: Leaf::Table(t), weight: *weight, quality: *quality, mods: mods.clone() });
                    }
                    true
                } else {
                    single(Leaf::Tables(value), *weight, *quality, out, &mods)
                }
            }
            // vanilla CompositeEntryBase.compose
            EntryKind::Alternatives(children) => {
                for c in children {
                    if c.expand(ctx, &mods, out) {
                        return true;
                    }
                }
                false
            }
            EntryKind::Sequence(children) => {
                for c in children {
                    if !c.expand(ctx, &mods, out) {
                        return false;
                    }
                }
                true
            }
            EntryKind::Group(children) => {
                for c in children {
                    c.expand(ctx, &mods, out);
                }
                true
            }
        }
    }
}

/// Apply a modifier chain (inner → outer) to a produced stack and hand it to `sink`.
fn emit(ctx: &mut LootContext, mut s: ItemStack, chain: &[&Holder<Function>], sink: &mut Vec<ItemStack>) {
    for m in chain {
        s = ctx.apply(m, s);
    }
    sink.push(s);
}

impl Candidate<'_> {
    /// vanilla `LootPoolEntry.createItemStack`
    fn create(&self, ctx: &mut LootContext, chain: &[&Holder<Function>], sink: &mut Vec<ItemStack>) {
        let mut full: Vec<&Holder<Function>> = self.mods.clone();
        full.extend_from_slice(chain);
        match &self.leaf {
            Leaf::Item(id) => emit(ctx, ItemStack::new(*id, 1), &full, sink),
            Leaf::Empty => {}
            Leaf::TagAll(set) => {
                for id in set.iter() {
                    emit(ctx, ItemStack::new(id as i32, 1), &full, sink);
                }
            }
            Leaf::Table(t) => {
                if let Some(t) = ctx.table(t) {
                    t.get_random_items_raw(ctx, &full, sink);
                }
            }
            Leaf::Tables(ts) => {
                for t in ts.iter() {
                    if let Some(t) = ctx.table(t) {
                        t.get_random_items_raw(ctx, &full, sink);
                    }
                }
            }
            Leaf::Dynamic(name) => {
                if let Some(items) = ctx.params.dynamic_drops.get(*name) {
                    for s in items.clone() {
                        emit(ctx, s, &full, sink);
                    }
                }
            }
        }
    }
}

impl LootPool {
    /// vanilla `LootPool.addRandomItem`
    fn add_random_item(&self, ctx: &mut LootContext, chain: &[&Holder<Function>], sink: &mut Vec<ItemStack>) {
        let mut valid: Vec<Candidate> = Vec::new();
        let mut total: i32 = 0;
        let luck = ctx.luck();
        for e in &self.entries {
            let mut tmp = Vec::new();
            e.expand(ctx, &[], &mut tmp);
            for c in tmp {
                let w = c.weight(luck);
                if w > 0 {
                    total = total.wrapping_add(w);
                    valid.push(c);
                }
            }
        }
        if total == 0 || valid.is_empty() {
            return;
        }
        if valid.len() == 1 {
            valid[0].create(ctx, chain, sink);
            return;
        }
        let mut index = ctx.rng.next_int_bound(total);
        for c in &valid {
            index -= c.weight(luck);
            if index < 0 {
                c.create(ctx, chain, sink);
                return;
            }
        }
    }

    /// vanilla `LootPool.addRandomItems`
    pub fn add_random_items(&self, ctx: &mut LootContext, chain: &[&Holder<Function>], sink: &mut Vec<ItemStack>) {
        if self.condition.is_some() && !ctx.test(&self.condition) {
            return;
        }
        let mut full: Vec<&Holder<Function>> = Vec::with_capacity(chain.len() + 1);
        if let Some(m) = &self.modifier {
            full.push(m);
        }
        full.extend_from_slice(chain);
        let rolls = ctx.int_provider(&self.rolls).map(|p| p.get_int(ctx)).unwrap_or(0);
        let bonus = ctx.float_provider(&self.bonus_rolls).map(|p| p.get_float(ctx)).unwrap_or(0.0);
        let count = rolls.wrapping_add(floor_f(bonus * ctx.luck()));
        for _ in 0..count.max(0) {
            self.add_random_item(ctx, &full, sink);
        }
    }
}

impl LootTable {
    /// vanilla `getRandomItemsRaw(context, output)` with the outer decorations `chain`.
    pub fn get_random_items_raw(&self, ctx: &mut LootContext, chain: &[&Holder<Function>], sink: &mut Vec<ItemStack>) {
        let key = self as *const LootTable as usize;
        if ctx.visited.contains(&key) || ctx.visited.len() >= 256 {
            tracing::warn!("Detected infinite loop in loot tables");
            return;
        }
        ctx.visited.push(key);
        let mut full: Vec<&Holder<Function>> = Vec::with_capacity(chain.len() + 1);
        if let Some(m) = &self.modifier {
            full.push(m);
        }
        full.extend_from_slice(chain);
        for p in &self.pools {
            p.add_random_items(ctx, &full, sink);
        }
        ctx.visited.retain(|v| *v != key);
    }

    /// vanilla `getRandomItems(LootContext)`: raw items through `createStackSplitter` (stacks at
    /// or above the max stack size are split; empty stacks pass through like vanilla).
    pub fn get_random_items(&self, ctx: &mut LootContext) -> Vec<ItemStack> {
        let mut raw = Vec::new();
        self.get_random_items_raw(ctx, &[], &mut raw);
        let mut out = Vec::with_capacity(raw.len());
        for s in raw {
            split_stack(s, &mut out);
        }
        out
    }

    /// vanilla `LootTable.fill(container, params, seed)`: generate, shuffle into free slots.
    pub fn fill(&self, ctx: &mut LootContext, container: &mut [ItemStack]) {
        let mut items = self.get_random_items(ctx);
        // vanilla getAvailableSlots + Util.shuffle
        let mut slots: Vec<usize> = (0..container.len()).filter(|i| container[*i].is_empty()).collect();
        shuffle(&mut slots, ctx.rng);
        shuffle_and_split(&mut items, slots.len(), ctx.rng);
        for s in items {
            let Some(slot) = slots.pop() else {
                tracing::warn!("Tried to over-fill a container");
                return;
            };
            container[slot] = if s.is_empty() { ItemStack::EMPTY } else { s };
        }
    }
}

/// vanilla `LootTable.createStackSplitter` output step
pub fn split_stack(s: ItemStack, out: &mut Vec<ItemStack>) {
    let max = s.max_stack_size();
    if s.count < max {
        out.push(s);
        return;
    }
    let mut count = s.count;
    while count > 0 {
        let c = s.copy_with_count(count.min(max));
        count -= c.count;
        out.push(c);
    }
}

/// vanilla `Util.shuffle(List, RandomSource)` (Fisher–Yates from the end)
pub fn shuffle<T>(v: &mut [T], rng: &mut dyn Rng) {
    let mut i = v.len();
    while i > 1 {
        let j = rng.next_int_bound(i as i32) as usize;
        v.swap(i - 1, j);
        i -= 1;
    }
}

/// vanilla `LootTable.shuffleAndSplitItems`
fn shuffle_and_split(result: &mut Vec<ItemStack>, available: usize, rng: &mut dyn Rng) {
    let mut splittable = Vec::new();
    let mut kept = Vec::with_capacity(result.len());
    for s in result.drain(..) {
        if s.is_empty() {
            continue;
        }
        if s.count > 1 { splittable.push(s) } else { kept.push(s) }
    }
    *result = kept;
    while available as i64 - result.len() as i64 - splittable.len() as i64 > 0 && !splittable.is_empty() {
        let idx = next_int_between(rng, 0, splittable.len() as i32 - 1) as usize;
        let mut s = splittable.remove(idx);
        let remove = next_int_between(rng, 1, s.count / 2);
        let copy = s.split(remove);
        if s.count > 1 && rng.next_bool() {
            splittable.push(s);
        } else {
            result.push(s);
        }
        if copy.count > 1 && rng.next_bool() {
            splittable.push(copy);
        } else {
            result.push(copy);
        }
    }
    result.append(&mut splittable);
    shuffle(result, rng);
}

// ---- loading ---------------------------------------------------------------------------------------

/// The reloadable loot registries.
#[derive(Default)]
pub struct LootData {
    pub tables: HashMap<String, Arc<LootTable>>,
    pub predicates: HashMap<String, Arc<Condition>>,
    pub modifiers: HashMap<String, Arc<Function>>,
    pub int_providers: HashMap<String, Arc<IntProvider>>,
    pub float_providers: HashMap<String, Arc<FloatProvider>>,
}

/// Iterate `data/<ns>/<dir>/<path>.json` → (`ns:path`, JSON).
fn json_files<'p>(paths: &'p [String], dir: &'p str) -> impl Iterator<Item = (String, &'p str)> + 'p {
    paths.iter().filter_map(move |p| {
        let rest = p.strip_prefix("data/")?;
        let (ns, rel) = rest.split_once('/')?;
        let id = rel.strip_prefix(dir)?.strip_prefix('/')?.strip_suffix(".json")?;
        Some((format!("{ns}:{id}"), p.as_str()))
    })
}

impl LootData {
    pub fn load(source: &dyn mc_registry::ResourceSource, paths: &[String], tags: &Tags) -> (LootData, Vec<String>) {
        let mut d = LootData::default();
        let mut errors = Vec::new();
        let read = |p: &str| -> Result<Value, String> {
            let bytes = source.read(p).ok_or_else(|| format!("{p}: unreadable"))?;
            serde_json::from_slice(&bytes).map_err(|e| format!("{p}: {e}"))
        };
        for (id, p) in json_files(paths, "context_int_provider") {
            match read(p).and_then(|v| IntProvider::parse(&v, tags)) {
                Ok(v) => drop(d.int_providers.insert(id, Arc::new(v))),
                Err(e) => errors.push(format!("context_int_provider {id}: {e}")),
            }
        }
        for (id, p) in json_files(paths, "context_float_provider") {
            match read(p).and_then(|v| FloatProvider::parse(&v, tags)) {
                Ok(v) => drop(d.float_providers.insert(id, Arc::new(v))),
                Err(e) => errors.push(format!("context_float_provider {id}: {e}")),
            }
        }
        for (id, p) in json_files(paths, "predicate") {
            match read(p).and_then(|v| Condition::parse(&v, tags)) {
                Ok(v) => drop(d.predicates.insert(id, Arc::new(v))),
                Err(e) => errors.push(format!("predicate {id}: {e}")),
            }
        }
        for (id, p) in json_files(paths, "item_modifier") {
            match read(p).and_then(|v| Function::parse_direct(&v, tags)) {
                Ok(v) => drop(d.modifiers.insert(id, Arc::new(v))),
                Err(e) => errors.push(format!("item_modifier {id}: {e}")),
            }
        }
        for (id, p) in json_files(paths, "loot_table") {
            match read(p).and_then(|v| parse_table(&v, tags)) {
                Ok(v) => drop(d.tables.insert(id, Arc::new(v))),
                Err(e) => errors.push(format!("loot_table {id}: {e}")),
            }
        }
        (d, errors)
    }
}

pub fn parse_holder<T>(v: &Value, parse: impl Fn(&Value) -> PResult<T>) -> PResult<Holder<T>> {
    match v {
        Value::String(s) if !s.starts_with('#') => Ok(Holder::Ref(mc_registry::qualified(s))),
        Value::String(s) => Err(format!("tag {s} is not allowed here")),
        _ => Ok(Holder::Direct(Arc::new(parse(v)?))),
    }
}

/// `HolderSet` of a reloadable registry: `#tag` (unsupported: reloadable registries have no tags
/// in vanilla data), a list of holders, or one holder.
pub fn parse_holder_set<T>(v: &Value, parse: impl Fn(&Value) -> PResult<T> + Copy) -> PResult<Vec<Holder<T>>> {
    match v {
        Value::Array(a) => a.iter().map(|e| parse_holder(e, parse)).collect(),
        _ => Ok(vec![parse_holder(v, parse)?]),
    }
}

pub fn opt_condition(o: &serde_json::Map<String, Value>, tags: &Tags) -> PResult<Option<Holder<Condition>>> {
    o.get("condition").map(|c| parse_holder(c, |v| Condition::parse(v, tags))).transpose()
}

pub fn opt_modifier(o: &serde_json::Map<String, Value>, tags: &Tags) -> PResult<Option<Holder<Function>>> {
    o.get("modifier").map(|c| Function::parse_holder(c, tags)).transpose()
}

pub fn parse_table(v: &Value, tags: &Tags) -> PResult<LootTable> {
    let o = obj(v)?;
    let pools = match o.get("pools") {
        Some(Value::Array(a)) => a.iter().map(|p| parse_pool(p, tags)).collect::<PResult<_>>()?,
        Some(_) => return Err("pools must be a list".into()),
        None => Vec::new(),
    };
    Ok(LootTable {
        param_set: o.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).unwrap_or_else(|| "minecraft:generic".into()),
        random_sequence: o.get("random_sequence").and_then(|t| t.as_str()).map(mc_registry::qualified),
        pools,
        modifier: opt_modifier(o, tags)?,
    })
}

fn parse_pool(v: &Value, tags: &Tags) -> PResult<LootPool> {
    let o = obj(v)?;
    let entries = o.get("entries").and_then(|e| e.as_array()).ok_or("pool needs entries")?;
    Ok(LootPool {
        entries: entries.iter().map(|e| parse_entry(e, tags)).collect::<PResult<_>>()?,
        condition: opt_condition(o, tags)?,
        modifier: opt_modifier(o, tags)?,
        rolls: IntProvider::parse_holder(o.get("rolls").ok_or("pool needs rolls")?, tags)?,
        bonus_rolls: match o.get("bonus_rolls") {
            Some(b) => FloatProvider::parse_holder(b, tags)?,
            None => Holder::Direct(Arc::new(FloatProvider::Constant(0.0))),
        },
    })
}

fn int_field(o: &serde_json::Map<String, Value>, k: &str, default: i32) -> PResult<i32> {
    match o.get(k) {
        None => Ok(default),
        Some(Value::Number(n)) => Ok(crate::predicate::num_i32(n)),
        Some(_) => Err(format!("{k} must be a number")),
    }
}

pub fn parse_entry(v: &Value, tags: &Tags) -> PResult<Entry> {
    let o = obj(v)?;
    let ty = o.get("type").and_then(|t| t.as_str()).ok_or("entry needs type")?;
    let ty = mc_registry::qualified(ty);
    let weight = int_field(o, "weight", 1)?;
    let quality = int_field(o, "quality", 0)?;
    let expand = o.get("expand").and_then(|b| b.as_bool()).unwrap_or(false);
    let children = || -> PResult<Vec<Entry>> {
        match o.get("children") {
            Some(Value::Array(a)) => a.iter().map(|c| parse_entry(c, tags)).collect(),
            Some(_) => Err("children must be a list".into()),
            None => Ok(Vec::new()),
        }
    };
    let kind = match ty.as_str() {
        "minecraft:item" => {
            let name = o.get("name").and_then(|n| n.as_str()).ok_or("item entry needs name")?;
            let item = mc_data::registries::ITEM.id_of(&mc_registry::qualified(name)).ok_or_else(|| format!("unknown item {name}"))?;
            EntryKind::Item { item: item as i32, weight, quality }
        }
        "minecraft:empty" => EntryKind::Empty { weight, quality },
        "minecraft:tag" => EntryKind::Tag {
            items: parse_id_set(o.get("items").ok_or("tag entry needs items")?, "minecraft:item", tags)?,
            expand,
            weight,
            quality,
        },
        "minecraft:loot_table" => EntryKind::Table {
            value: parse_holder_set(o.get("value").ok_or("loot_table entry needs value")?, |t| parse_table(t, tags))?,
            expand,
            weight,
            quality,
        },
        "minecraft:dynamic" => EntryKind::Dynamic {
            name: mc_registry::qualified(o.get("name").and_then(|n| n.as_str()).ok_or("dynamic entry needs name")?),
            weight,
            quality,
        },
        "minecraft:alternatives" => EntryKind::Alternatives(children()?),
        "minecraft:sequence" => EntryKind::Sequence(children()?),
        "minecraft:group" => EntryKind::Group(children()?),
        "minecraft:slots" => return Err("unimplemented: loot entry type minecraft:slots (slot sources)".into()),
        other => return Err(format!("unknown loot entry type {other}")),
    };
    Ok(Entry { kind, condition: opt_condition(o, tags)?, modifier: opt_modifier(o, tags)? })
}

// ---- block entity components (vanilla BlockEntity.collectComponents) ------------------------------

/// Components a block entity exposes (`components` remainder + the type's implicit components:
/// names, locks, contents, loot table, patterns, bees, profile, pot decorations, sign texts).
pub fn block_entity_components(type_name: &str, nbt: &Compound) -> Compound {
    let mut out = Compound::new();
    if let Some(Tag::Compound(c)) = nbt.get("components") {
        for (k, v) in c {
            if !k.starts_with('!') {
                out.insert(mc_registry::qualified(k), v.clone());
            }
        }
    }
    let t = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
    let mut put = |k: &str, v: Option<&Tag>| {
        if let Some(v) = v {
            out.insert(format!("minecraft:{k}"), v.clone());
        }
    };
    let containers = [
        "chest",
        "trapped_chest",
        "barrel",
        "shulker_box",
        "hopper",
        "dispenser",
        "dropper",
        "furnace",
        "blast_furnace",
        "smoker",
        "brewing_stand",
        "crafter",
    ];
    if containers.contains(&t) {
        put("custom_name", nbt.get("CustomName"));
        put("lock", nbt.get("lock"));
        let items = items_to_container(nbt.get("Items"));
        out.insert("minecraft:container".into(), items);
    }
    if matches!(t, "chest" | "trapped_chest" | "barrel" | "shulker_box" | "hopper" | "dispenser" | "dropper" | "crafter" | "decorated_pot")
        && let Some(Tag::String(lt)) = nbt.get("LootTable")
    {
        let mut c = Compound::new();
        c.insert("loot_table".into(), Tag::String(lt.clone()));
        if let Some(seed) = nbt.get("LootTableSeed").and_then(|s| s.as_i64())
            && seed != 0
        {
            c.insert("seed".into(), Tag::Long(seed));
        }
        out.insert("minecraft:container_loot".into(), Tag::Compound(c));
    }
    let mut put2 = |k: &str, v: Option<&Tag>| {
        if let Some(v) = v {
            out.insert(format!("minecraft:{k}"), v.clone());
        }
    };
    match t {
        "banner" => {
            put2("banner_patterns", nbt.get("patterns"));
            put2("custom_name", nbt.get("CustomName"));
        }
        "enchanting_table" | "command_block" => put2("custom_name", nbt.get("CustomName")),
        "beacon" => {
            put2("custom_name", nbt.get("CustomName"));
            put2("lock", nbt.get("lock"));
        }
        "beehive" => put2("bees", Some(nbt.get("bees").cloned().unwrap_or(Tag::List(List::Empty))).as_ref()),
        "skull" => {
            put2("profile", nbt.get("profile"));
            put2("note_block_sound", nbt.get("note_block_sound"));
            put2("custom_name", nbt.get("custom_name"));
        }
        "decorated_pot" => {
            put2("pot_decorations", nbt.get("sherds"));
            let item = nbt.get("item").cloned();
            let list = match item.as_ref().and_then(|i| i.as_compound()) {
                Some(c) if !c.is_empty() => {
                    let mut e = Compound::new();
                    e.insert("slot".into(), Tag::Int(0));
                    e.insert("item".into(), Tag::Compound(c.clone()));
                    Tag::List(List::Compound(vec![e]))
                }
                _ => Tag::List(List::Empty),
            };
            out.insert("minecraft:container".into(), list);
        }
        "campfire" | "chiseled_bookshelf" | "shelf" => {
            out.insert("minecraft:container".into(), items_to_container(nbt.get("Items")));
        }
        "sign" | "hanging_sign" => {
            put2("sign_text_front", nbt.get("front_text"));
            put2("sign_text_back", nbt.get("back_text"));
            if nbt.get("is_waxed").and_then(|v| v.as_bool()) == Some(true) {
                out.insert("minecraft:waxed".into(), Tag::Compound(Compound::new()));
            }
        }
        _ => {}
    }
    out
}

/// `Items` ([{Slot, id, count, components}]) → `container` component ([{slot, item}]).
fn items_to_container(items: Option<&Tag>) -> Tag {
    let mut out = Vec::new();
    if let Some(Tag::List(List::Compound(list))) = items {
        let mut v: Vec<(i32, Compound)> = list
            .iter()
            .filter_map(|e| {
                let slot = e.get("Slot").and_then(|s| s.as_i32())? & 255;
                let mut item = e.clone();
                item.shift_remove("Slot");
                Some((slot, item))
            })
            .collect();
        v.sort_by_key(|(s, _)| *s);
        for (slot, item) in v {
            let mut e = Compound::new();
            e.insert("slot".into(), Tag::Int(slot));
            e.insert("item".into(), Tag::Compound(item));
            out.push(e);
        }
    }
    if out.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(out)) }
}

// ---- entry points ------------------------------------------------------------------------------

pub use world::{block_drops, entity_drops, unpack_container};

#[cfg(test)]
mod tests;
