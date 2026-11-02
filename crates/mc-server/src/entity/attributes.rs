//! vanilla `Attributes`, `AttributeInstance`, `AttributeMap`, `AttributeModifier`.
//!
//! * Per-type defaults (`DefaultAttributes` suppliers) come from mc-data (`EntityKind::properties
//!   ().attributes`); ranges/defaults/syncability from `Attributes.java` ([`DEFS`], registry order).
//! * Modifier summation iterates each operation's map in fastutil `Object2ObjectOpenHashMap`
//!   order (descending slot of `HashCommon.mix(Identifier.hashCode())`), like vanilla, so float
//!   sums round identically ([`OpenHashOrder`]).
//! * Instances are created only where vanilla calls `getAttribute` ([`AttributeMap::instance_mut`]);
//!   [`AttributeMap::value`] reads the supplier like `AttributeMap.getValue`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, List, Tag};

/// vanilla RangedAttribute data: (registry name, default, min, max, client syncable).
pub struct AttrDef {
    pub name: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    pub syncable: bool,
}

const fn d(name: &'static str, default: f64, min: f64, max: f64, syncable: bool) -> AttrDef {
    AttrDef { name, default, min, max, syncable }
}

/// vanilla `Attributes` in registration (= protocol id) order.
pub static DEFS: [AttrDef; 40] = [
    d("minecraft:air_drag_modifier", 1.0, 0.0, 2048.0, true),
    d("minecraft:armor", 0.0, 0.0, 30.0, true),
    d("minecraft:armor_toughness", 0.0, 0.0, 20.0, true),
    d("minecraft:attack_damage", 2.0, 0.0, 2048.0, false),
    d("minecraft:attack_knockback", 0.0, 0.0, 5.0, false),
    d("minecraft:attack_speed", 4.0, 0.0, 1024.0, true),
    d("minecraft:below_name_distance", 10.0, 0.0, 512.0, true),
    d("minecraft:block_break_speed", 1.0, 0.0, 1024.0, true),
    d("minecraft:block_interaction_range", 4.5, 0.0, 64.0, true),
    d("minecraft:bounciness", 0.0, 0.0, 1.0, true),
    d("minecraft:burning_time", 1.0, 0.0, 1024.0, true),
    d("minecraft:camera_distance", 4.0, 0.0, 32.0, true),
    d("minecraft:explosion_knockback_resistance", 0.0, 0.0, 1.0, true),
    d("minecraft:entity_interaction_range", 3.0, 0.0, 64.0, true),
    d("minecraft:fall_damage_multiplier", 1.0, 0.0, 100.0, true),
    d("minecraft:flying_speed", 0.4, 0.0, 1024.0, true),
    d("minecraft:follow_range", 32.0, 0.0, 2048.0, false),
    d("minecraft:friction_modifier", 1.0, 0.0, 2048.0, true),
    d("minecraft:gravity", 0.08, -1.0, 1.0, true),
    d("minecraft:jump_strength", 0.41999998688697815, 0.0, 32.0, true),
    d("minecraft:knockback_resistance", 0.0, -2.0, 1.0, false),
    d("minecraft:luck", 0.0, -1024.0, 1024.0, true),
    d("minecraft:max_absorption", 0.0, 0.0, 2048.0, true),
    d("minecraft:max_health", 20.0, 1.0, 1024.0, true),
    d("minecraft:mining_efficiency", 0.0, 0.0, 1024.0, true),
    d("minecraft:movement_efficiency", 0.0, 0.0, 1.0, true),
    d("minecraft:movement_speed", 0.7, 0.0, 1024.0, true),
    d("minecraft:name_tag_distance", 64.0, 0.0, 512.0, true),
    d("minecraft:oxygen_bonus", 0.0, 0.0, 1024.0, true),
    d("minecraft:safe_fall_distance", 3.0, -1024.0, 1024.0, true),
    d("minecraft:scale", 1.0, 0.0625, 16.0, true),
    d("minecraft:sneaking_speed", 0.3, 0.0, 1.0, true),
    d("minecraft:spawn_reinforcements", 0.0, 0.0, 1.0, false),
    d("minecraft:step_height", 0.6, 0.0, 10.0, true),
    d("minecraft:submerged_mining_speed", 0.2, 0.0, 20.0, true),
    d("minecraft:sweeping_damage_ratio", 0.0, 0.0, 1.0, true),
    d("minecraft:tempt_range", 10.0, 0.0, 2048.0, false),
    d("minecraft:water_movement_efficiency", 0.0, 0.0, 1.0, true),
    d("minecraft:waypoint_transmit_range", 0.0, 0.0, 6.0E7, false),
    d("minecraft:waypoint_receive_range", 0.0, 0.0, 6.0E7, false),
];

/// Attribute ids (protocol ids of `minecraft:attribute`).
pub mod attr {
    pub const AIR_DRAG_MODIFIER: u8 = 0;
    pub const ARMOR: u8 = 1;
    pub const ARMOR_TOUGHNESS: u8 = 2;
    pub const ATTACK_DAMAGE: u8 = 3;
    pub const ATTACK_KNOCKBACK: u8 = 4;
    pub const ATTACK_SPEED: u8 = 5;
    pub const BELOW_NAME_DISTANCE: u8 = 6;
    pub const BLOCK_BREAK_SPEED: u8 = 7;
    pub const BLOCK_INTERACTION_RANGE: u8 = 8;
    pub const BOUNCINESS: u8 = 9;
    pub const BURNING_TIME: u8 = 10;
    pub const CAMERA_DISTANCE: u8 = 11;
    pub const EXPLOSION_KNOCKBACK_RESISTANCE: u8 = 12;
    pub const ENTITY_INTERACTION_RANGE: u8 = 13;
    pub const FALL_DAMAGE_MULTIPLIER: u8 = 14;
    pub const FLYING_SPEED: u8 = 15;
    pub const FOLLOW_RANGE: u8 = 16;
    pub const FRICTION_MODIFIER: u8 = 17;
    pub const GRAVITY: u8 = 18;
    pub const JUMP_STRENGTH: u8 = 19;
    pub const KNOCKBACK_RESISTANCE: u8 = 20;
    pub const LUCK: u8 = 21;
    pub const MAX_ABSORPTION: u8 = 22;
    pub const MAX_HEALTH: u8 = 23;
    pub const MINING_EFFICIENCY: u8 = 24;
    pub const MOVEMENT_EFFICIENCY: u8 = 25;
    pub const MOVEMENT_SPEED: u8 = 26;
    pub const NAME_TAG_DISTANCE: u8 = 27;
    pub const OXYGEN_BONUS: u8 = 28;
    pub const SAFE_FALL_DISTANCE: u8 = 29;
    pub const SCALE: u8 = 30;
    pub const SNEAKING_SPEED: u8 = 31;
    pub const SPAWN_REINFORCEMENTS: u8 = 32;
    pub const STEP_HEIGHT: u8 = 33;
    pub const SUBMERGED_MINING_SPEED: u8 = 34;
    pub const SWEEPING_DAMAGE_RATIO: u8 = 35;
    pub const TEMPT_RANGE: u8 = 36;
    pub const WATER_MOVEMENT_EFFICIENCY: u8 = 37;
    pub const WAYPOINT_TRANSMIT_RANGE: u8 = 38;
    pub const WAYPOINT_RECEIVE_RANGE: u8 = 39;
}

pub const COUNT: usize = 40;

pub fn id_of(name: &str) -> Option<u8> {
    let q = mc_registry::qualified(name);
    DEFS.iter().position(|d| d.name == q).map(|i| i as u8)
}

/// vanilla RangedAttribute.sanitizeValue: NaN → min, else clamp.
pub fn sanitize(a: u8, v: f64) -> f64 {
    let def = &DEFS[a as usize];
    if v.is_nan() { def.min } else { v.clamp(def.min, def.max) }
}

/// vanilla AttributeModifier.Operation (ordinal = network id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    AddValue = 0,
    AddMultipliedBase = 1,
    AddMultipliedTotal = 2,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::AddValue => "add_value",
            Op::AddMultipliedBase => "add_multiplied_base",
            Op::AddMultipliedTotal => "add_multiplied_total",
        }
    }
    pub fn parse(s: &str) -> Option<Op> {
        Some(match s {
            "add_value" => Op::AddValue,
            "add_multiplied_base" => Op::AddMultipliedBase,
            "add_multiplied_total" => Op::AddMultipliedTotal,
            _ => return None,
        })
    }
}

/// vanilla AttributeModifier(id, amount, operation).
#[derive(Clone, Debug, PartialEq)]
pub struct Modifier {
    /// Identifier, always qualified (`minecraft:sprinting`).
    pub id: String,
    pub amount: f64,
    pub op: Op,
}

impl Modifier {
    pub fn new(id: &str, amount: f64, op: Op) -> Modifier {
        Modifier { id: mc_registry::qualified(id), amount, op }
    }
    /// vanilla AttributeModifier.CODEC
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(self.id.clone()));
        c.insert("amount".into(), Tag::Double(self.amount));
        c.insert("operation".into(), Tag::String(self.op.name().into()));
        c
    }
    pub fn from_nbt(c: &Compound) -> Option<Modifier> {
        let id = c.get("id")?.as_str()?;
        let amount = c.get("amount")?.as_f64()?;
        let op = Op::parse(c.get("operation")?.as_str()?)?;
        Some(Modifier::new(id, amount, op))
    }
}

/// Java `String.hashCode` over UTF-16 code units.
pub fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    h
}

/// vanilla Identifier.hashCode: 31 * namespace.hashCode() + path.hashCode()
pub fn identifier_hash(id: &str) -> i32 {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    java_string_hash(ns).wrapping_mul(31).wrapping_add(java_string_hash(path))
}

/// fastutil HashCommon.mix(int)
fn mix(x: i32) -> i32 {
    let h = x.wrapping_mul(0x9E37_79B9_u32 as i32);
    h ^ ((h as u32) >> 16) as i32
}

/// The key layout of a fastutil `Object2ObjectOpenHashMap` (default constructor: 16 expected
/// entries, load factor 0.75 → 32 slots), to reproduce its iteration order.
#[derive(Clone, Debug)]
pub struct OpenHashOrder {
    keys: Vec<Option<String>>,
    size: usize,
    min_n: usize,
}

impl Default for OpenHashOrder {
    fn default() -> Self {
        OpenHashOrder { keys: vec![None; 32], size: 0, min_n: 32 }
    }
}

fn array_size(expected: usize) -> usize {
    // fastutil HashCommon.arraySize(expected, 0.75f)
    let s = ((expected as f64) / 0.75f32 as f64).ceil() as usize;
    s.next_power_of_two().max(2)
}

fn max_fill(n: usize) -> usize {
    // HashCommon.maxFill(n, f) = min(ceil(n * f), n - 1)
    (((n as f64) * 0.75f32 as f64).ceil() as usize).min(n - 1)
}

impl OpenHashOrder {
    fn n(&self) -> usize {
        self.keys.len()
    }
    fn find(&self, k: &str) -> Result<usize, usize> {
        let mask = self.n() - 1;
        let mut pos = (mix(identifier_hash(k)) as u32 as usize) & mask;
        loop {
            match &self.keys[pos] {
                None => return Err(pos),
                Some(c) if c == k => return Ok(pos),
                _ => pos = (pos + 1) & mask,
            }
        }
    }
    /// `put` (no-op for an existing key: the slot keeps its place).
    pub fn insert(&mut self, k: &str) {
        if let Err(pos) = self.find(k) {
            self.keys[pos] = Some(k.to_owned());
            let old = self.size;
            self.size += 1;
            if old >= max_fill(self.n()) {
                self.rehash(array_size(self.size + 1));
            }
        }
    }
    pub fn remove(&mut self, k: &str) {
        if let Ok(pos) = self.find(k) {
            self.size -= 1;
            self.shift_keys(pos);
            let n = self.n();
            if n > self.min_n && self.size < max_fill(n) / 4 && n > 16 {
                self.rehash(n / 2);
            }
        }
    }
    fn shift_keys(&mut self, mut pos: usize) {
        let mask = self.n() - 1;
        loop {
            let last = pos;
            pos = (last + 1) & mask;
            let curr = loop {
                let Some(curr) = self.keys[pos].clone() else {
                    self.keys[last] = None;
                    return;
                };
                let slot = (mix(identifier_hash(&curr)) as u32 as usize) & mask;
                let stop = if last <= pos { last >= slot || slot > pos } else { last >= slot && slot > pos };
                if stop {
                    break curr;
                }
                pos = (pos + 1) & mask;
            };
            self.keys[last] = Some(curr);
        }
    }
    fn rehash(&mut self, new_n: usize) {
        let mask = new_n - 1;
        let mut new_keys: Vec<Option<String>> = vec![None; new_n];
        // vanilla iterates the old table from the top (j-- over realSize, --i)
        for k in self.keys.iter().rev().flatten() {
            let mut pos = (mix(identifier_hash(k)) as u32 as usize) & mask;
            while new_keys[pos].is_some() {
                pos = (pos + 1) & mask;
            }
            new_keys[pos] = Some(k.clone());
        }
        self.keys = new_keys;
    }
    /// Iteration order (fastutil MapIterator: descending slot index).
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().rev().filter_map(|k| k.as_deref())
    }
    pub fn len(&self) -> usize {
        self.size
    }
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
}

/// vanilla AttributeInstance.
#[derive(Clone, Debug)]
pub struct Instance {
    pub attr: u8,
    base: f64,
    /// `modifierById` (Object2ObjectArrayMap: insertion order)
    modifiers: Vec<Modifier>,
    /// ids of `permanentModifiers` (insertion order)
    permanent: Vec<String>,
    /// `modifiersByOperation` key layout per operation
    by_op: [OpenHashOrder; 3],
    cached: f64,
}

impl Instance {
    fn new(attr: u8, base: f64) -> Instance {
        let mut i = Instance { attr, base, modifiers: Vec::new(), permanent: Vec::new(), by_op: Default::default(), cached: 0.0 };
        i.cached = i.calculate();
        i
    }
    pub fn base(&self) -> f64 {
        self.base
    }
    pub fn value(&self) -> f64 {
        self.cached
    }
    pub fn modifiers(&self) -> &[Modifier] {
        &self.modifiers
    }
    pub fn modifier(&self, id: &str) -> Option<&Modifier> {
        let q = mc_registry::qualified(id);
        self.modifiers.iter().find(|m| m.id == q)
    }
    pub fn has_modifier(&self, id: &str) -> bool {
        self.modifier(id).is_some()
    }
    /// vanilla calculateValue
    fn calculate(&self) -> f64 {
        let get = |id: &str| self.modifiers.iter().find(|m| m.id == id).map(|m| m.amount).unwrap_or(0.0);
        let mut base = self.base;
        for id in self.by_op[0].iter() {
            base += get(id);
        }
        let mut result = base;
        for id in self.by_op[1].iter() {
            result += base * get(id);
        }
        for id in self.by_op[2].iter() {
            result *= 1.0 + get(id);
        }
        sanitize(self.attr, result)
    }
    fn dirty(&mut self) {
        self.cached = self.calculate();
    }
}

/// vanilla AttributeMap with its supplier (the entity type's defaults).
#[derive(Clone, Debug)]
pub struct AttributeMap {
    instances: Vec<Option<Instance>>,
    supplier: &'static [(&'static str, f64)],
    /// `attributesToSync` (bit per attribute id)
    pub to_sync: u64,
    /// `attributesToUpdate`
    pub to_update: u64,
}

impl AttributeMap {
    /// The map of an entity type (vanilla `DefaultAttributes.getSupplier(type)`).
    /// The type's default base value of `a` (vanilla DefaultAttributes supplier), else the
    /// attribute default.
    pub fn type_base(kind: mc_data::EntityKind, a: u8) -> f64 {
        let name = DEFS[a as usize].name;
        kind.properties().attributes.iter().find(|(n, _)| *n == name).map(|(_, v)| *v).unwrap_or(DEFS[a as usize].default)
    }
    pub fn for_kind(kind: mc_data::EntityKind) -> AttributeMap {
        AttributeMap { instances: vec![None; COUNT], supplier: kind.properties().attributes, to_sync: 0, to_update: 0 }
    }
    fn supplier_base(&self, a: u8) -> Option<f64> {
        let name = DEFS[a as usize].name;
        self.supplier.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
    /// vanilla hasAttribute
    pub fn has(&self, a: u8) -> bool {
        self.instances[a as usize].is_some() || self.supplier_base(a).is_some()
    }
    /// vanilla getValue (supplier value without creating an instance). Attributes the type lacks
    /// return the attribute default (vanilla throws).
    pub fn value(&self, a: u8) -> f64 {
        match &self.instances[a as usize] {
            Some(i) => i.value(),
            None => match self.supplier_base(a) {
                Some(b) => sanitize(a, b),
                None => {
                    tracing::debug!("attribute {} queried on a type without it", DEFS[a as usize].name);
                    DEFS[a as usize].default
                }
            },
        }
    }
    pub fn base_value(&self, a: u8) -> f64 {
        match &self.instances[a as usize] {
            Some(i) => i.base(),
            None => self.supplier_base(a).unwrap_or(DEFS[a as usize].default),
        }
    }
    pub fn get(&self, a: u8) -> Option<&Instance> {
        self.instances[a as usize].as_ref()
    }
    /// vanilla getInstance / getAttribute (creates the instance from the supplier; `None` if
    /// the type has no such attribute).
    pub fn instance_mut(&mut self, a: u8) -> Option<&mut Instance> {
        if self.instances[a as usize].is_none() {
            let base = self.supplier_base(a)?;
            self.instances[a as usize] = Some(Instance::new(a, base));
        }
        self.instances[a as usize].as_mut()
    }
    fn modified(&mut self, a: u8) {
        if let Some(i) = self.instances[a as usize].as_mut() {
            i.dirty();
        }
        self.to_update |= 1 << a;
        if DEFS[a as usize].syncable {
            self.to_sync |= 1 << a;
        }
    }
    pub fn set_base(&mut self, a: u8, v: f64) {
        let Some(i) = self.instance_mut(a) else { return };
        if i.base == v {
            return;
        }
        i.base = v;
        self.modified(a);
    }
    /// vanilla addModifier (refuses duplicates like vanilla's IllegalArgumentException: logged)
    fn add_modifier(&mut self, a: u8, m: Modifier) -> bool {
        let Some(i) = self.instance_mut(a) else { return false };
        if i.modifiers.iter().any(|x| x.id == m.id) {
            tracing::warn!("Modifier {} is already applied on attribute {}", m.id, DEFS[a as usize].name);
            return false;
        }
        i.by_op[m.op as usize].insert(&m.id);
        i.modifiers.push(m);
        self.modified(a);
        true
    }
    pub fn add_transient(&mut self, a: u8, m: Modifier) {
        self.add_modifier(a, m);
    }
    /// vanilla addOrUpdateTransientModifier
    pub fn add_or_update_transient(&mut self, a: u8, m: Modifier) {
        let Some(i) = self.instance_mut(a) else { return };
        if let Some(old) = i.modifiers.iter_mut().find(|x| x.id == m.id) {
            if *old == m {
                return;
            }
            // vanilla puts the new modifier into its operation's map (an operation change leaves
            // the old map's entry behind — vanilla quirk, reproduced)
            let op = m.op;
            *old = m.clone();
            i.by_op[op as usize].insert(&m.id);
        } else {
            i.by_op[m.op as usize].insert(&m.id);
            i.modifiers.push(m);
        }
        self.modified(a);
    }
    pub fn add_permanent(&mut self, a: u8, m: Modifier) {
        let id = m.id.clone();
        if self.add_modifier(a, m)
            && let Some(i) = self.instances[a as usize].as_mut()
            && !i.permanent.contains(&id)
        {
            i.permanent.push(id);
        }
    }
    /// vanilla addOrReplacePermanentModifier
    pub fn add_or_replace_permanent(&mut self, a: u8, m: Modifier) {
        self.remove_modifier(a, &m.id.clone());
        self.add_permanent(a, m);
    }
    /// vanilla removeModifier(Identifier) — only on an existing instance (`getInstance` would
    /// create it; vanilla callers use getAttribute first, which this mirrors).
    pub fn remove_modifier(&mut self, a: u8, id: &str) -> bool {
        let q = mc_registry::qualified(id);
        let Some(i) = self.instance_mut(a) else { return false };
        let Some(pos) = i.modifiers.iter().position(|m| m.id == q) else { return false };
        let m = i.modifiers.remove(pos);
        i.by_op[m.op as usize].remove(&q);
        i.permanent.retain(|p| *p != q);
        self.modified(a);
        true
    }
    pub fn has_modifier(&self, a: u8, id: &str) -> bool {
        self.instances[a as usize].as_ref().is_some_and(|i| i.has_modifier(id))
    }
    /// Instantiated client-syncable attributes (vanilla getSyncableAttributes).
    pub fn syncable(&self) -> impl Iterator<Item = &Instance> {
        self.instances.iter().flatten().filter(|i| DEFS[i.attr as usize].syncable)
    }
    pub fn instances(&self) -> impl Iterator<Item = &Instance> {
        self.instances.iter().flatten()
    }
    /// Take the dirty-sync set (vanilla getAttributesToSync + clear).
    pub fn take_to_sync(&mut self) -> Vec<&Instance> {
        let bits = std::mem::take(&mut self.to_sync);
        self.instances.iter().flatten().filter(|i| bits & (1 << i.attr) != 0).collect()
    }
    /// vanilla assignBaseValues (respawn)
    pub fn assign_base_values(&mut self, other: &AttributeMap) {
        for i in other.instances.iter().flatten() {
            self.set_base(i.attr, i.base);
        }
    }
    /// vanilla assignPermanentModifiers
    pub fn assign_permanent_modifiers(&mut self, other: &AttributeMap) {
        for i in other.instances.iter().flatten() {
            for id in &i.permanent {
                if let Some(m) = i.modifiers.iter().find(|m| &m.id == id) {
                    self.add_permanent(i.attr, m.clone());
                }
            }
        }
    }
    /// vanilla AttributeMap.pack → `attributes` list (registry order; vanilla's order is the
    /// identity-hash order of its map, i.e. arbitrary).
    pub fn save(&self) -> Tag {
        let mut out = Vec::new();
        for i in self.instances.iter().flatten() {
            let mut c = Compound::new();
            c.insert("id".into(), Tag::String(DEFS[i.attr as usize].name.into()));
            c.insert("base".into(), Tag::Double(i.base));
            let mods: Vec<Compound> =
                i.permanent.iter().filter_map(|id| i.modifiers.iter().find(|m| &m.id == id)).map(Modifier::to_nbt).collect();
            if !mods.is_empty() {
                c.insert("modifiers".into(), Tag::List(List::Compound(mods)));
            }
            out.push(c);
        }
        Tag::List(List::Compound(out))
    }
    /// vanilla AttributeMap.apply(packed list): base + permanent modifiers. Unknown attributes are
    /// skipped (vanilla logs them).
    pub fn load(&mut self, t: &Tag) {
        let Tag::List(List::Compound(list)) = t else { return };
        for c in list.iter().take(COUNT * 2) {
            let Some(a) = c.get("id").and_then(|v| v.as_str()).and_then(id_of) else {
                tracing::debug!("skipping unknown attribute {:?}", c.get("id"));
                continue;
            };
            let base = c.get("base").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let Some(inst) = self.instance_mut(a) else { continue };
            inst.base = base;
            if let Some(Tag::List(List::Compound(mods))) = c.get("modifiers") {
                for m in mods.iter().take(256).filter_map(Modifier::from_nbt) {
                    // vanilla apply(): put (replace) into all three maps without the duplicate check
                    if let Some(old) = inst.modifiers.iter_mut().find(|x| x.id == m.id) {
                        *old = m.clone();
                    } else {
                        inst.modifiers.push(m.clone());
                    }
                    inst.by_op[m.op as usize].insert(&m.id);
                    if !inst.permanent.contains(&m.id) {
                        inst.permanent.push(m.id.clone());
                    }
                }
            }
            self.modified(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defs_follow_the_registry() {
        assert_eq!(mc_data::registries::ATTRIBUTE.len(), DEFS.len());
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(mc_data::registries::ATTRIBUTE.name_of(i as u32), Some(d.name));
        }
        assert_eq!(id_of("movement_speed"), Some(attr::MOVEMENT_SPEED));
    }

    #[test]
    fn java_hashes() {
        // values of Java's String.hashCode()
        assert_eq!(java_string_hash(""), 0);
        assert_eq!(java_string_hash("abc"), 96354);
        assert_eq!(java_string_hash("minecraft"), 695073197);
        assert_eq!(java_string_hash("sprinting"), 1429809032);
        assert_eq!(java_string_hash("effect.speed"), -1444448854);
        assert_eq!(identifier_hash("minecraft:sprinting"), 695073197i32.wrapping_mul(31).wrapping_add(1429809032));
    }

    #[test]
    fn value_with_modifiers() {
        let zombie = mc_data::EntityKind::from_name("minecraft:zombie").unwrap();
        let mut m = AttributeMap::for_kind(zombie);
        assert_eq!(m.value(attr::MAX_HEALTH), 20.0);
        assert!(m.get(attr::MOVEMENT_SPEED).is_none(), "getValue does not instantiate");
        let base = m.value(attr::MOVEMENT_SPEED);
        m.add_transient(attr::MOVEMENT_SPEED, Modifier::new("sprinting", 0.30000001192092896, Op::AddMultipliedTotal));
        assert_eq!(m.value(attr::MOVEMENT_SPEED), base * (1.0 + 0.30000001192092896));
        m.add_permanent(attr::MAX_HEALTH, Modifier::new("effect.health_boost", 4.0, Op::AddValue));
        m.add_permanent(attr::MAX_HEALTH, Modifier::new("x", 0.5, Op::AddMultipliedBase));
        assert_eq!(m.value(attr::MAX_HEALTH), 24.0 + 24.0 * 0.5);
        assert!(m.remove_modifier(attr::MAX_HEALTH, "minecraft:x"));
        assert_eq!(m.value(attr::MAX_HEALTH), 24.0);
        // round trip
        let saved = m.save();
        let mut n = AttributeMap::for_kind(zombie);
        n.load(&saved);
        assert_eq!(n.value(attr::MAX_HEALTH), 24.0);
        assert!(!n.has_modifier(attr::MOVEMENT_SPEED, "sprinting"), "transient modifiers are not saved");
        // clamped to the range
        m.set_base(attr::MAX_HEALTH, 5000.0);
        assert_eq!(m.value(attr::MAX_HEALTH), 1024.0);
    }

    #[test]
    fn open_hash_order_is_stable_under_removal() {
        let mut o = OpenHashOrder::default();
        let ids: Vec<String> = (0..40).map(|i| format!("minecraft:m{i}")).collect();
        for id in &ids {
            o.insert(id);
        }
        assert_eq!(o.len(), 40);
        assert_eq!(o.n(), 64, "rehashed past maxFill 24");
        for id in ids.iter().step_by(2) {
            o.remove(id);
        }
        assert_eq!(o.len(), 20);
        let seen: Vec<&str> = o.iter().collect();
        assert_eq!(seen.len(), 20);
        for id in ids.iter().skip(1).step_by(2) {
            assert!(o.find(id).is_ok(), "{id} still findable after shifts");
        }
    }
}
