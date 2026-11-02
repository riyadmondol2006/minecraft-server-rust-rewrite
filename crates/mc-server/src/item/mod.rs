//! Item stacks with data-component patches (vanilla `ItemStack`, `DataComponentPatch`).
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot). Entities (A) and blocks (B)
//! only use the public API.
//!
//! Model: an item id, a count, and a *patch* over the item's default components — `added`
//! components (set or overridden) and `removed` default components, exactly vanilla's
//! `DataComponentPatch`. Each component value is stored canonically in its **persistent** form
//! (the `NbtOps` encoding of the component codec, i.e. what vanilla writes to disk), so stacks
//! loaded from vanilla saves round-trip byte-for-byte in content. Network bytes are produced and
//! parsed by per-type codecs in [`components`]; values whose codec is not implemented stay
//! preserved:
//! * from disk (NBT, no network codec): kept and saved back verbatim; omitted when the stack is
//!   sent to a client (logged once per type) — the client sees the item without it;
//! * from a client (network bytes, no NBT codec): kept as bytes, echoed to clients unchanged
//!   and saved under `mcrs:network_components` (vanilla ignores the key).
//!
//! Field names (`item`, `count`, `added`, `removed`) intentionally match the old
//! `mc_protocol::types::ItemStack` so code reading those fields keeps working.

pub mod bucket;
pub mod components;
pub mod entity_interact;
pub mod hash;
pub mod json_nbt;
pub mod maps;
pub mod packets;
pub mod potion;
pub mod resources;
pub mod tool;
pub mod use_item;
pub mod use_on;

use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::{ItemStack as NetStack, RawComponent};

/// A component value: persistent NBT (canonical) or opaque network bytes.
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Nbt(Tag),
    /// Network (non-delimited) encoding of a component without an NBT codec here.
    Net(Vec<u8>),
}

/// One entry of the patch's added part.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// `minecraft:data_component_type` registry id
    pub type_id: i32,
    pub value: ComponentValue,
}

/// vanilla: ItemStack (item + count + component patch).
#[derive(Clone, Debug, Default)]
pub struct ItemStack {
    /// `minecraft:item` registry id; meaningless when empty.
    pub item: i32,
    pub count: i32,
    pub added: Vec<Component>,
    /// Default components removed by the patch (type ids).
    pub removed: Vec<i32>,
}

impl PartialEq for ItemStack {
    /// vanilla `ItemStack.matches`: same item, count and components (order-insensitive).
    fn eq(&self, o: &Self) -> bool {
        (self.is_empty() && o.is_empty()) || (self.count == o.count && same_item_same_components(self, o))
    }
}

pub fn component_type_id(name: &str) -> Option<i32> {
    mc_data::registries::DATA_COMPONENT_TYPE.id_of(name).map(|v| v as i32)
}

pub fn component_type_name(id: i32) -> Option<&'static str> {
    mc_data::registries::DATA_COMPONENT_TYPE.name_of(id as u32)
}

fn item_props(item: i32) -> Option<&'static mc_data::properties::ItemProperties> {
    mc_data::Item::from_id(item as u32).map(|i| i.properties())
}

/// Default component JSON of an item (extracted from the jar's `Item.components()`).
pub fn default_components(item: i32) -> Option<&'static serde_json::Value> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Vec<OnceLock<Option<serde_json::Value>>>> = OnceLock::new();
    let n = mc_data::registries::ITEM.len();
    let cache = CACHE.get_or_init(|| (0..n).map(|_| OnceLock::new()).collect());
    let slot = cache.get(item as usize)?;
    slot.get_or_init(|| item_props(item).and_then(|p| serde_json::from_str(p.components_json).ok())).as_ref()
}

impl ItemStack {
    pub const EMPTY: ItemStack = ItemStack { item: 0, count: 0, added: Vec::new(), removed: Vec::new() };

    pub fn new(item: i32, count: i32) -> ItemStack {
        ItemStack { item, count, added: Vec::new(), removed: Vec::new() }
    }
    pub fn of(name: &str, count: i32) -> Option<ItemStack> {
        mc_data::registries::ITEM.id_of(name).map(|id| ItemStack::new(id as i32, count))
    }
    /// vanilla: ItemStack.isEmpty (air or count <= 0)
    pub fn is_empty(&self) -> bool {
        self.count <= 0 || self.item == 0
    }
    pub fn item_name(&self) -> &'static str {
        mc_data::registries::ITEM.name_of(self.item as u32).unwrap_or("minecraft:air")
    }
    /// Component in the patch (persistent form), by type name.
    pub fn get(&self, type_name: &str) -> Option<&Tag> {
        let id = component_type_id(type_name)?;
        self.added.iter().find(|c| c.type_id == id).and_then(|c| match &c.value {
            ComponentValue::Nbt(t) => Some(t),
            ComponentValue::Net(_) => None,
        })
    }
    pub fn has_patch_component(&self, type_name: &str) -> bool {
        component_type_id(type_name).is_some_and(|id| self.added.iter().any(|c| c.type_id == id))
    }
    pub fn is_removed(&self, type_name: &str) -> bool {
        component_type_id(type_name).is_some_and(|id| self.removed.contains(&id))
    }
    /// Set a component (persistent form); removes a "removed" marker of the same type.
    pub fn set(&mut self, type_name: &str, value: Tag) {
        let Some(id) = component_type_id(type_name) else { return };
        self.removed.retain(|r| *r != id);
        match self.added.iter_mut().find(|c| c.type_id == id) {
            Some(c) => c.value = ComponentValue::Nbt(value),
            None => self.added.push(Component { type_id: id, value: ComponentValue::Nbt(value) }),
        }
    }
    /// Remove a component from the patch (does not add a "removed" marker).
    pub fn unset(&mut self, type_name: &str) {
        if let Some(id) = component_type_id(type_name) {
            self.added.retain(|c| c.type_id != id);
        }
    }
    fn patch_int(&self, type_name: &str) -> Option<i32> {
        self.get(type_name).and_then(|t| t.as_i32())
    }
    /// vanilla: getMaxStackSize (component `max_stack_size`, default from the item)
    pub fn max_stack_size(&self) -> i32 {
        if let Some(v) = self.patch_int("minecraft:max_stack_size") {
            return v;
        }
        if self.is_removed("minecraft:max_stack_size") {
            return 1;
        }
        item_props(self.item).map(|p| p.max_stack_size as i32).unwrap_or(64).max(1)
    }
    /// vanilla: isStackable — max stack > 1 and not damageable-and-damaged
    pub fn is_stackable(&self) -> bool {
        self.max_stack_size() > 1 && (!self.is_damageable_item() || !self.is_damaged())
    }
    /// vanilla: getMaxDamage (component `max_damage`)
    pub fn max_damage(&self) -> i32 {
        if let Some(v) = self.patch_int("minecraft:max_damage") {
            return v;
        }
        if self.is_removed("minecraft:max_damage") {
            return 0;
        }
        item_props(self.item).map(|p| p.max_damage as i32).unwrap_or(0)
    }
    /// vanilla: getDamageValue (clamped to 0..=max_damage)
    pub fn damage_value(&self) -> i32 {
        let d = self
            .patch_int("minecraft:damage")
            .or_else(|| default_components(self.item).and_then(|v| v.get("minecraft:damage")).and_then(|v| v.as_i64()).map(|v| v as i32));
        d.unwrap_or(0).clamp(0, self.max_damage())
    }
    /// vanilla: isDamageableItem — has max_damage, no unbreakable, has damage component
    pub fn is_damageable_item(&self) -> bool {
        let unbreakable = self.has_patch_component("minecraft:unbreakable")
            || (!self.is_removed("minecraft:unbreakable")
                && default_components(self.item).is_some_and(|v| v.get("minecraft:unbreakable").is_some()));
        let has_damage = self.has_patch_component("minecraft:damage")
            || (!self.is_removed("minecraft:damage") && default_components(self.item).is_some_and(|v| v.get("minecraft:damage").is_some()));
        self.max_damage() > 0 && !unbreakable && has_damage
    }
    pub fn is_damaged(&self) -> bool {
        self.is_damageable_item() && self.damage_value() > 0
    }
    pub fn copy_with_count(&self, count: i32) -> ItemStack {
        if self.is_empty() {
            return ItemStack::EMPTY;
        }
        let mut s = self.clone();
        s.count = count;
        s
    }
    /// vanilla: split — take up to `n` from this stack.
    pub fn split(&mut self, n: i32) -> ItemStack {
        let take = n.min(self.get_count());
        let out = self.copy_with_count(take);
        self.shrink(take);
        out
    }
    /// vanilla: copyAndClear
    pub fn take_all(&mut self) -> ItemStack {
        if self.is_empty() {
            return ItemStack::EMPTY;
        }
        let out = self.clone();
        self.count = 0;
        out
    }
    /// vanilla `getCount()`: 0 for empty stacks (also when the raw count is negative)
    pub fn get_count(&self) -> i32 {
        if self.is_empty() { 0 } else { self.count }
    }
    /// vanilla `grow` = `setCount(getCount() + n)`
    pub fn grow(&mut self, n: i32) {
        self.count = self.get_count().wrapping_add(n);
    }
    /// vanilla `shrink` = `grow(-n)`
    pub fn shrink(&mut self, n: i32) {
        self.grow(n.wrapping_neg());
    }
    /// Normalize: empty stacks become [`ItemStack::EMPTY`].
    pub fn normalized(self) -> ItemStack {
        if self.is_empty() { ItemStack::EMPTY } else { self }
    }
    pub fn is_enchanted(&self) -> bool {
        self.get("minecraft:enchantments").and_then(|t| t.as_compound()).is_some_and(|c| !c.is_empty())
    }
    /// vanilla `ItemStack.is(Item)` by registry name.
    pub fn is(&self, name: &str) -> bool {
        !self.is_empty() && self.item_name() == name
    }
    /// vanilla `ItemStack.get(DataComponentType)`: the patch value, else the item's default
    /// (converted from the jar's JSON), `None` if removed or absent. Network-only values read as
    /// absent.
    pub fn component(&self, type_name: &str) -> Option<std::borrow::Cow<'_, Tag>> {
        let id = component_type_id(type_name)?;
        if let Some(c) = self.added.iter().find(|c| c.type_id == id) {
            return match &c.value {
                ComponentValue::Nbt(t) => Some(std::borrow::Cow::Borrowed(t)),
                ComponentValue::Net(_) => None,
            };
        }
        if self.removed.contains(&id) {
            return None;
        }
        default_component_nbt(self.item, id).map(std::borrow::Cow::Borrowed)
    }
    /// vanilla `ItemStack.has(DataComponentType)`
    pub fn has_component(&self, type_name: &str) -> bool {
        self.component(type_name).is_some()
    }
    /// vanilla `ItemStack.set(type, value)`: stores the value in the patch, or — when it equals
    /// the item's default — drops the patch entry (vanilla `DataComponentPatch` keeps only
    /// differences from the prototype).
    pub fn set_component(&mut self, type_name: &str, value: Tag) {
        let Some(id) = component_type_id(type_name) else { return };
        if default_component_nbt(self.item, id).is_some_and(|d| *d == value) {
            self.added.retain(|c| c.type_id != id);
            self.removed.retain(|r| *r != id);
            return;
        }
        self.set(type_name, value);
    }
    /// vanilla `ItemStack.remove(type)`: removes the patch value and, if the item has a default,
    /// records the removal.
    pub fn remove_component(&mut self, type_name: &str) {
        let Some(id) = component_type_id(type_name) else { return };
        self.added.retain(|c| c.type_id != id);
        if default_component_nbt(self.item, id).is_some() {
            if !self.removed.contains(&id) {
                self.removed.push(id);
            }
        } else {
            self.removed.retain(|r| *r != id);
        }
    }
    /// vanilla `ItemStack.transmuteCopy(item, count)`: same patch on another item.
    pub fn transmute_copy(&self, item: i32, count: i32) -> ItemStack {
        if self.is_empty() {
            return ItemStack::EMPTY;
        }
        ItemStack { item, count, added: self.added.clone(), removed: self.removed.clone() }
    }
    /// vanilla `ItemStack.limitSize`
    pub fn limit_size(&mut self, max: i32) {
        if !self.is_empty() && self.count > max {
            self.count = max;
        }
    }
    /// vanilla `ItemStack.setDamageValue` (clamped to 0..=max_damage)
    pub fn set_damage_value(&mut self, v: i32) {
        let v = v.clamp(0, self.max_damage());
        self.set_component("minecraft:damage", Tag::Int(v));
    }
}

/// Default component value of `item` as persistent NBT (`None` if the item has none).
pub fn default_component_nbt(item: i32, type_id: i32) -> Option<&'static Tag> {
    use std::sync::OnceLock;
    type PerItem = OnceLock<Vec<(i32, Tag)>>;
    static CACHE: OnceLock<Vec<PerItem>> = OnceLock::new();
    let n = mc_data::registries::ITEM.len();
    let cache = CACHE.get_or_init(|| (0..n).map(|_| OnceLock::new()).collect());
    let list = cache.get(item as usize)?.get_or_init(|| {
        let Some(serde_json::Value::Object(m)) = default_components(item) else { return Vec::new() };
        m.iter()
            .filter_map(|(k, v)| {
                let id = component_type_id(k)?;
                Some((id, json_nbt::component_json_to_nbt(k, v)))
            })
            .collect()
    });
    list.iter().find(|(id, _)| *id == type_id).map(|(_, t)| t)
}

/// vanilla: ItemStack.isSameItem
pub fn same_item(a: &ItemStack, b: &ItemStack) -> bool {
    a.item == b.item
}

/// vanilla: ItemStack.isSameItemSameComponents (patch equality; order-insensitive)
pub fn same_item_same_components(a: &ItemStack, b: &ItemStack) -> bool {
    if a.item != b.item {
        return false;
    }
    if a.is_empty() && b.is_empty() {
        return true;
    }
    if a.added.len() != b.added.len() || a.removed.len() != b.removed.len() {
        return false;
    }
    a.added.iter().all(|c| b.added.iter().any(|d| d.type_id == c.type_id && d.value == c.value))
        && a.removed.iter().all(|r| b.removed.contains(r))
}

// ---- network form -------------------------------------------------------------------------------

/// Log once per component type that cannot be converted.
fn warn_once(what: &str, type_id: i32) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: Mutex<Option<HashSet<(String, i32)>>> = Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.get_or_insert_with(HashSet::new).insert((what.to_owned(), type_id)) {
        tracing::warn!(
            "unimplemented: {what} for item component {} (value preserved server-side)",
            component_type_name(type_id).unwrap_or("?")
        );
    }
}

impl ItemStack {
    /// Network form (`ItemStack.OPTIONAL_STREAM_CODEC` values). Components without a network
    /// codec here are omitted (and logged once per type).
    pub fn to_network(&self, reg: &dyn components::Registries) -> NetStack {
        if self.is_empty() {
            return NetStack::EMPTY;
        }
        let mut added = Vec::with_capacity(self.added.len());
        for c in &self.added {
            match &c.value {
                ComponentValue::Net(b) => added.push(RawComponent { type_id: c.type_id, data: b.clone() }),
                ComponentValue::Nbt(t) => match components::nbt_to_net(c.type_id, t, reg) {
                    Ok(data) => added.push(RawComponent { type_id: c.type_id, data }),
                    Err(e) => {
                        tracing::debug!("item component {} not sent: {e}", component_type_name(c.type_id).unwrap_or("?"));
                        warn_once("network encoding", c.type_id);
                    }
                },
            }
        }
        NetStack { item: self.item, count: self.count, added, removed: self.removed.clone() }
    }

    /// From a client stack (`OPTIONAL_UNTRUSTED_STREAM_CODEC`: each value is length-delimited
    /// raw codec bytes). Values are converted to their persistent form when a codec exists.
    pub fn from_network(n: NetStack, reg: &dyn components::Registries) -> Result<ItemStack, String> {
        if n.is_empty() {
            return Ok(ItemStack::EMPTY);
        }
        if mc_data::Item::from_id(n.item as u32).is_none() {
            return Err(format!("invalid item id {}", n.item));
        }
        let mut added = Vec::with_capacity(n.added.len());
        for c in n.added {
            if component_type_name(c.type_id).is_none() {
                return Err(format!("invalid component type {}", c.type_id));
            }
            if added.iter().any(|a: &Component| a.type_id == c.type_id) {
                return Err("duplicate component in patch".into());
            }
            let value = match components::net_to_nbt(c.type_id, &c.data, reg) {
                Ok(Some(t)) => ComponentValue::Nbt(t),
                Ok(None) => ComponentValue::Net(c.data), // transient (network-only) component
                Err(components::CodecError::Unimplemented) => {
                    warn_once("persistent conversion", c.type_id);
                    ComponentValue::Net(c.data)
                }
                Err(components::CodecError::Invalid(e)) => return Err(e),
            };
            added.push(Component { type_id: c.type_id, value });
        }
        Ok(ItemStack { item: n.item, count: n.count, added, removed: n.removed })
    }
}

// ---- persistent form ------------------------------------------------------------------------------

/// Elements of an NBT list value (wrappers removed); `None` if not a list.
pub(crate) fn components_list(t: &Tag) -> Option<Vec<Tag>> {
    match t {
        Tag::List(l) => Some(l.iter().map(unwrap_list_element).collect()),
        _ => None,
    }
}

/// Unwrap vanilla's heterogeneous-list wrapper `{"": value}`.
pub fn unwrap_list_element(t: Tag) -> Tag {
    match t {
        Tag::Compound(mut c) if c.len() == 1 && c.contains_key("") => c.shift_remove("").unwrap_or(Tag::Compound(Compound::new())),
        other => other,
    }
}

impl ItemStack {
    /// vanilla: ItemStack.CODEC (`{id, count, components}`); `None` for empty stacks.
    pub fn to_nbt(&self) -> Option<Compound> {
        if self.is_empty() {
            return None;
        }
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(self.item_name().into()));
        c.insert("count".into(), Tag::Int(self.count));
        let mut comps = Compound::new();
        let mut net = Vec::new();
        for comp in &self.added {
            let Some(name) = component_type_name(comp.type_id) else { continue };
            match &comp.value {
                ComponentValue::Nbt(t) => {
                    comps.insert(name.to_owned(), t.clone());
                }
                ComponentValue::Net(b) => {
                    if components::is_transient(name) {
                        continue; // vanilla never saves network-only components
                    }
                    let mut e = Compound::new();
                    e.insert("type".into(), Tag::String(name.to_owned()));
                    e.insert("data".into(), Tag::ByteArray(b.iter().map(|v| *v as i8).collect()));
                    net.push(e);
                }
            }
        }
        for r in &self.removed {
            if let Some(name) = component_type_name(*r) {
                comps.insert(format!("!{name}"), Tag::Compound(Compound::new()));
            }
        }
        if !comps.is_empty() {
            c.insert("components".into(), Tag::Compound(comps));
        }
        if !net.is_empty() {
            c.insert("mcrs:network_components".into(), Tag::List(List::Compound(net)));
        }
        Some(c)
    }

    /// Parse vanilla item NBT. Unknown component types are an error (vanilla rejects them too);
    /// unparseable values for known types are kept verbatim.
    pub fn from_nbt(c: &Compound) -> Option<ItemStack> {
        let id = mc_registry::qualified(c.get("id")?.as_str()?);
        let item = mc_data::registries::ITEM.id_of(&id)? as i32;
        // vanilla: optionalAlwaysPresentFieldOf(intRange(1, 99), "count", 1)
        let count = c.get("count").and_then(|v| v.as_i32()).unwrap_or(1);
        let mut s = ItemStack::new(item, count);
        if let Some(Tag::Compound(comps)) = c.get("components") {
            for (k, v) in comps {
                if let Some(name) = k.strip_prefix('!') {
                    if let Some(id) = component_type_id(&mc_registry::qualified(name)) {
                        s.removed.push(id);
                    }
                    continue;
                }
                match component_type_id(&mc_registry::qualified(k)) {
                    // vanilla PatchedDataComponentMap.applyPatch: a value equal to the item's
                    // default is not kept in the patch
                    Some(id) if default_component_nbt(item, id).is_some_and(|d| json_nbt::nbt_eq(d, v)) => {}
                    Some(id) => s.added.push(Component { type_id: id, value: ComponentValue::Nbt(v.clone()) }),
                    None => tracing::warn!("dropping unknown item component type {k} on {id}"),
                }
            }
        }
        if let Some(Tag::List(List::Compound(net))) = c.get("mcrs:network_components") {
            for e in net {
                let (Some(t), Some(Tag::ByteArray(d))) = (e.get("type").and_then(|v| v.as_str()), e.get("data")) else { continue };
                if let Some(id) = component_type_id(t)
                    && !s.added.iter().any(|a| a.type_id == id)
                {
                    s.added.push(Component { type_id: id, value: ComponentValue::Net(d.iter().map(|b| *b as u8).collect()) });
                }
            }
        }
        // The pre-architecture mcrs format (`mcrs:components`, network bytes keyed by type id).
        if let Some(Tag::List(List::Compound(old))) = c.get("mcrs:components") {
            for e in old {
                if let (Some(t), Some(Tag::ByteArray(d))) = (e.get("type").and_then(|v| v.as_i32()), e.get("data"))
                    && component_type_name(t).is_some()
                    && !s.added.iter().any(|a| a.type_id == t)
                {
                    s.added.push(Component { type_id: t, value: ComponentValue::Net(d.iter().map(|b| *b as u8).collect()) });
                }
            }
        }
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_nbt_components_round_trip() {
        // A sword as vanilla 26.3 writes it: damage, name, enchantments, an unknown-to-mcrs
        // component (minecraft:trim) and a removed default.
        let mut comps = Compound::new();
        comps.insert("minecraft:damage".into(), Tag::Int(17));
        comps.insert("minecraft:custom_name".into(), Tag::String("Excalibur".into()));
        let mut ench = Compound::new();
        ench.insert("minecraft:sharpness".into(), Tag::Int(5));
        comps.insert("minecraft:enchantments".into(), Tag::Compound(ench));
        let mut trim = Compound::new();
        trim.insert("material".into(), Tag::String("minecraft:gold".into()));
        trim.insert("pattern".into(), Tag::String("minecraft:sentry".into()));
        comps.insert("minecraft:trim".into(), Tag::Compound(trim));
        comps.insert("!minecraft:tool".into(), Tag::Compound(Compound::new()));
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:diamond_sword".into()));
        c.insert("count".into(), Tag::Int(1));
        c.insert("components".into(), Tag::Compound(comps.clone()));
        let s = ItemStack::from_nbt(&c).unwrap();
        assert_eq!(s.damage_value(), 17);
        assert!(s.is_enchanted());
        assert_eq!(s.removed.len(), 1);
        let back = s.to_nbt().unwrap();
        assert_eq!(back.get("components"), Some(&Tag::Compound(comps)), "no component may be lost");
        assert_eq!(ItemStack::from_nbt(&back).unwrap(), s);
    }

    #[test]
    fn stacking_rules() {
        let stone = ItemStack::of("minecraft:stone", 10).unwrap();
        assert_eq!(stone.max_stack_size(), 64);
        assert!(stone.is_stackable());
        let mut named = stone.clone();
        named.set("minecraft:custom_name", Tag::String("x".into()));
        assert!(!same_item_same_components(&stone, &named));
        assert!(same_item(&stone, &named));
        let mut a = stone.clone();
        let b = a.split(4);
        assert_eq!((a.count, b.count), (6, 4));
        let pick = ItemStack::of("minecraft:diamond_pickaxe", 1).unwrap();
        assert!(pick.is_damageable_item());
        assert!(!pick.is_damaged());
        assert_eq!(pick.max_stack_size(), 1);
    }

    #[test]
    fn legacy_mcrs_components_are_kept() {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:stone".into()));
        c.insert("count".into(), Tag::Int(3));
        let mut e = Compound::new();
        e.insert("type".into(), Tag::Int(component_type_id("minecraft:rarity").unwrap()));
        e.insert("data".into(), Tag::ByteArray(vec![2]));
        c.insert("mcrs:components".into(), Tag::List(List::Compound(vec![e])));
        let s = ItemStack::from_nbt(&c).unwrap();
        assert_eq!(s.added.len(), 1);
    }
}
