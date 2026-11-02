//! Item data components combat needs (`attribute_modifiers`, `equippable`, `blocks_attacks`,
//! `weapon`, `death_protection`, `food`), read from the stack's patch (persistent NBT) or the
//! item's default components (extracted JSON), like vanilla `ItemStack.get(DataComponents.X)`.
//!
//! OWNERSHIP: agent A (combat). Item use/eating itself is agent C's.

use mc_nbt::{List, Tag};
use serde_json::Value;

use crate::entity::attributes::{self, Modifier, Op};
use crate::item::ItemStack;

/// NBT (persistent component form) → JSON with the same shape as the extracted defaults.
pub fn nbt_to_json(t: &Tag) -> Value {
    match t {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => serde_json::Number::from_f64(*v as f64).map(Value::Number).unwrap_or(Value::Null),
        Tag::Double(v) => serde_json::Number::from_f64(*v).map(Value::Number).unwrap_or(Value::Null),
        Tag::String(s) => Value::String(s.clone()),
        Tag::ByteArray(v) => Value::Array(v.iter().map(|b| Value::from(*b)).collect()),
        Tag::IntArray(v) => Value::Array(v.iter().map(|b| Value::from(*b)).collect()),
        Tag::LongArray(v) => Value::Array(v.iter().map(|b| Value::from(*b)).collect()),
        Tag::List(l) => Value::Array(list_to_json(l)),
        Tag::Compound(c) => Value::Object(c.iter().map(|(k, v)| (k.clone(), nbt_to_json(v))).collect()),
    }
}

fn list_to_json(l: &List) -> Vec<Value> {
    l.iter().map(|t| nbt_to_json(&t)).collect()
}

/// vanilla `stack.get(type)`: patch value, else the default unless removed.
pub fn component(stack: &ItemStack, name: &str) -> Option<Value> {
    if stack.is_empty() {
        return None;
    }
    if let Some(t) = stack.get(name) {
        return Some(nbt_to_json(t));
    }
    if stack.is_removed(name) {
        return None;
    }
    crate::item::default_components(stack.item)?.get(name).cloned()
}

pub fn f32_of(v: &Value, key: &str, default: f32) -> f32 {
    v.get(key).and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(default)
}

pub fn bool_of(v: &Value, key: &str, default: bool) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        _ => default,
    }
}

/// vanilla EquipmentSlot (ordinal order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    MainHand = 0,
    OffHand = 1,
    Feet = 2,
    Legs = 3,
    Chest = 4,
    Head = 5,
    Body = 6,
    Saddle = 7,
}

impl Slot {
    pub const ALL: [Slot; 8] = [Slot::MainHand, Slot::OffHand, Slot::Feet, Slot::Legs, Slot::Chest, Slot::Head, Slot::Body, Slot::Saddle];
    pub fn name(self) -> &'static str {
        ["mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle"][self as usize]
    }
    pub fn by_name(s: &str) -> Option<Slot> {
        Slot::ALL.into_iter().find(|x| x.name() == s)
    }
    pub fn is_armor(self) -> bool {
        matches!(self, Slot::Feet | Slot::Legs | Slot::Chest | Slot::Head | Slot::Body)
    }
    pub fn is_hand(self) -> bool {
        matches!(self, Slot::MainHand | Slot::OffHand)
    }
    /// vanilla EquipmentSlotGroup.test(slot) for a group name
    pub fn in_group(self, group: &str) -> bool {
        match group {
            "any" => true,
            "hand" => self.is_hand(),
            "armor" => self.is_armor(),
            g => g == self.name(),
        }
    }
}

/// One `attribute_modifiers` entry.
#[derive(Clone, Debug)]
pub struct ItemModifier {
    pub attr: u8,
    pub modifier: Modifier,
    pub group: String,
}

/// vanilla ItemAttributeModifiers entries of a stack (enchantment-provided modifiers are agent
/// C's enchantment engine and are not included).
pub fn attribute_modifiers(stack: &ItemStack) -> Vec<ItemModifier> {
    let Some(Value::Array(list)) = component(stack, "minecraft:attribute_modifiers") else { return Vec::new() };
    let mut out = Vec::new();
    for e in list.iter().take(256) {
        let Some(attr) = e.get("type").and_then(|v| v.as_str()).and_then(attributes::id_of) else { continue };
        let Some(id) = e.get("id").and_then(|v| v.as_str()) else { continue };
        let Some(amount) = e.get("amount").and_then(|v| v.as_f64()) else { continue };
        let Some(op) = e.get("operation").and_then(|v| v.as_str()).and_then(Op::parse) else { continue };
        let group = e.get("slot").and_then(|v| v.as_str()).unwrap_or("any").to_owned();
        out.push(ItemModifier { attr, modifier: Modifier::new(id, amount, op), group });
    }
    out
}

/// vanilla `ItemStack.forEachModifier(slot, …)` (attribute_modifiers part).
pub fn modifiers_for_slot(stack: &ItemStack, slot: Slot) -> Vec<(u8, Modifier)> {
    attribute_modifiers(stack).into_iter().filter(|m| slot.in_group(&m.group)).map(|m| (m.attr, m.modifier)).collect()
}

/// `equippable.slot`
pub fn equippable_slot(stack: &ItemStack) -> Option<Slot> {
    component(stack, "minecraft:equippable")?.get("slot")?.as_str().and_then(Slot::by_name)
}

/// vanilla BlocksAttacks.DamageReduction
#[derive(Clone, Debug)]
pub struct DamageReduction {
    pub horizontal_blocking_angle: f32,
    /// damage type names (resolved tag or list); `None` = any type
    pub types: Option<Vec<String>>,
    pub base: f32,
    pub factor: f32,
}

/// vanilla BlocksAttacks component.
#[derive(Clone, Debug)]
pub struct BlocksAttacks {
    pub block_delay_seconds: f32,
    pub disable_cooldown_scale: f32,
    pub damage_reductions: Vec<DamageReduction>,
    /// ItemDamageFunction(threshold, base, factor)
    pub item_damage: (f32, f32, f32),
    pub bypassed_by: Option<Vec<String>>,
    pub block_sound: Option<String>,
    pub disabled_sound: Option<String>,
}

/// A `HolderSet<DamageType>` (tag `#x`, single id, or list) as damage type names.
fn damage_type_set(v: &Value) -> Option<Vec<String>> {
    let resolve_tag = |t: &str| -> Vec<String> {
        let Some(d) = crate::data::installed() else { return Vec::new() };
        let tag = mc_registry::qualified(t.trim_start_matches('#'));
        let ids = d.registries.all_tags().get("minecraft:damage_type").and_then(|m| m.get(&tag)).cloned().unwrap_or_default();
        ids.iter().filter_map(|id| d.name_of("minecraft:damage_type", *id as i32).map(str::to_owned)).collect()
    };
    match v {
        Value::String(s) if s.starts_with('#') => Some(resolve_tag(s)),
        Value::String(s) => Some(vec![mc_registry::qualified(s)]),
        Value::Array(a) => Some(a.iter().filter_map(|x| x.as_str()).map(mc_registry::qualified).collect()),
        _ => None,
    }
}

pub fn blocks_attacks(stack: &ItemStack) -> Option<BlocksAttacks> {
    let v = component(stack, "minecraft:blocks_attacks")?;
    let reductions = match v.get("damage_reductions") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|r| DamageReduction {
                horizontal_blocking_angle: f32_of(r, "horizontal_blocking_angle", 90.0),
                types: r.get("type").and_then(damage_type_set),
                base: f32_of(r, "base", 0.0),
                factor: f32_of(r, "factor", 0.0),
            })
            .collect(),
        _ => vec![DamageReduction { horizontal_blocking_angle: 90.0, types: None, base: 0.0, factor: 1.0 }],
    };
    let item_damage = match v.get("item_damage") {
        Some(d) => (f32_of(d, "threshold", 1.0), f32_of(d, "base", 0.0), f32_of(d, "factor", 1.0)),
        None => (1.0, 0.0, 1.0),
    };
    Some(BlocksAttacks {
        block_delay_seconds: f32_of(&v, "block_delay_seconds", 0.0),
        disable_cooldown_scale: f32_of(&v, "disable_cooldown_scale", 1.0),
        damage_reductions: reductions,
        item_damage,
        bypassed_by: v.get("bypassed_by").and_then(damage_type_set),
        block_sound: v.get("block_sound").and_then(sound_name),
        disabled_sound: v.get("disabled_sound").and_then(sound_name),
    })
}

fn sound_name(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(mc_registry::qualified(s)),
        Value::Object(o) => o.get("sound_id").and_then(|s| s.as_str()).map(mc_registry::qualified),
        _ => None,
    }
}

impl BlocksAttacks {
    /// vanilla resolveBlockedDamage
    pub fn resolve_blocked_damage(&self, src: &crate::entity::damage::DamageSource, dealt: f32, angle: f64) -> f32 {
        let mut blocked = 0.0f32;
        for r in &self.damage_reductions {
            if angle > (0.017453292f32 * r.horizontal_blocking_angle) as f64 {
                continue;
            }
            if let Some(t) = &r.types
                && !t.contains(&src.ty.name)
            {
                continue;
            }
            blocked += (r.base + r.factor * dealt).clamp(0.0, dealt);
        }
        blocked.clamp(0.0, dealt)
    }
    /// vanilla ItemDamageFunction.apply
    pub fn item_damage_for(&self, dealt: f32) -> i32 {
        let (threshold, base, factor) = self.item_damage;
        if dealt < threshold { 0 } else { crate::physics::floor((base + factor * dealt) as f64) }
    }
    /// vanilla disableBlockingForTicks
    pub fn disable_ticks(&self, base_seconds: f32) -> i32 {
        let s = base_seconds * self.disable_cooldown_scale;
        if s > 0.0 { (s * 20.0).round() as i32 } else { 0 }
    }
    /// vanilla blockDelayTicks
    pub fn block_delay_ticks(&self) -> i32 {
        (self.block_delay_seconds * 20.0).round() as i32
    }
    pub fn bypassed(&self, src: &crate::entity::damage::DamageSource) -> bool {
        self.bypassed_by.as_ref().is_some_and(|b| b.contains(&src.ty.name))
    }
}

/// vanilla Weapon component: (item_damage_per_attack, disable_blocking_for_seconds)
pub fn weapon(stack: &ItemStack) -> Option<(i32, f32)> {
    let v = component(stack, "minecraft:weapon")?;
    Some((v.get("item_damage_per_attack").and_then(|x| x.as_i64()).unwrap_or(1) as i32, f32_of(&v, "disable_blocking_for_seconds", 0.0)))
}

/// vanilla `minimum_attack_charge` (default 0)
pub fn minimum_attack_charge(stack: &ItemStack) -> f32 {
    component(stack, "minecraft:minimum_attack_charge").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32
}

/// The `apply_effects` / `clear_all_effects` consume effects of `death_protection`.
#[derive(Clone, Debug)]
pub enum ConsumeEffect {
    ClearAllEffects,
    ApplyEffects { effects: Vec<crate::entity::effects::EffectInstance>, probability: f32 },
    RemoveEffects(Vec<u8>),
    Unsupported(String),
}

pub fn consume_effects(list: Option<&Value>) -> Vec<ConsumeEffect> {
    let Some(Value::Array(a)) = list else { return Vec::new() };
    a.iter()
        .take(64)
        .map(|e| match e.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).as_deref() {
            Some("minecraft:clear_all_effects") => ConsumeEffect::ClearAllEffects,
            Some("minecraft:apply_effects") => {
                let effects = e
                    .get("effects")
                    .and_then(|x| x.as_array())
                    .map(|l| {
                        l.iter()
                            .filter_map(|x| {
                                let id = crate::entity::effects::id_of(x.get("id")?.as_str()?)?;
                                let amp = x.get("amplifier").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                                let dur = x.get("duration").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                                let ambient = bool_of(x, "ambient", false);
                                let vis = bool_of(x, "show_particles", true);
                                let icon = bool_of(x, "show_icon", vis);
                                Some(crate::entity::effects::EffectInstance::new(id, dur, amp, ambient, vis, icon))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ConsumeEffect::ApplyEffects { effects, probability: f32_of(e, "probability", 1.0) }
            }
            Some("minecraft:remove_effects") => {
                let ids = match e.get("effects") {
                    Some(Value::String(s)) => crate::entity::effects::id_of(s).into_iter().collect(),
                    Some(Value::Array(l)) => l.iter().filter_map(|x| x.as_str()).filter_map(crate::entity::effects::id_of).collect(),
                    _ => Vec::new(),
                };
                ConsumeEffect::RemoveEffects(ids)
            }
            other => ConsumeEffect::Unsupported(other.unwrap_or("?").to_owned()),
        })
        .collect()
}

/// `death_protection.death_effects`
pub fn death_protection(stack: &ItemStack) -> Option<Vec<ConsumeEffect>> {
    let v = component(stack, "minecraft:death_protection")?;
    Some(consume_effects(v.get("death_effects")))
}

pub fn has_tag(stack: &ItemStack, tag: &str) -> bool {
    if stack.is_empty() {
        return false;
    }
    let Some(d) = crate::data::installed() else { return false };
    let t = mc_registry::qualified(tag.trim_start_matches('#'));
    d.registries.all_tags().get("minecraft:item").and_then(|m| m.get(&t)).is_some_and(|v| v.contains(&(stack.item as u32)))
}

/// vanilla ItemStack.getAttackAnimation: the `minecraft:swing_animation` component or
/// SwingAnimation.DEFAULT (whack, 6). Returns (type id: 0 none / 1 whack / 2 stab, duration).
pub fn swing_animation(stack: &ItemStack) -> (i32, i32) {
    let Some(v) = component(stack, "minecraft:swing_animation") else { return (1, 6) };
    let kind = match v.get("type").and_then(|t| t.as_str()) {
        Some("none") => 0,
        Some("stab") => 2,
        _ => 1,
    };
    let duration = v.get("duration").and_then(|d| d.as_i64()).map(|d| d.clamp(0, i32::MAX as i64) as i32).unwrap_or(6);
    (kind, duration)
}

/// vanilla Mob.usePlayerItem → ItemStack.consume(1, player): one item less unless the player
/// has infinite materials (creative).
pub fn use_player_item(ctx: &mut crate::game::ctx::Ctx, i: usize, main_hand: bool) {
    let p = &mut ctx.players[i];
    if p.abilities.instabuild {
        return;
    }
    let slot = if main_hand { p.selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
    let it = &mut p.inventory[slot];
    if !it.is_empty() {
        it.count -= 1;
        if it.count <= 0 {
            *it = ItemStack::EMPTY;
        }
    }
    crate::game::inventory::send_slot(p, slot);
}

/// vanilla ItemUtils.createFilledResult(held, player, result) + setItemInHand: creative keeps
/// the held item and adds the result if missing; otherwise one held item becomes `result`
/// (stacked into the inventory or dropped when the hand still holds more).
pub fn create_filled_result(ctx: &mut crate::game::ctx::Ctx, i: usize, main_hand: bool, result: &str) {
    let Some(res) = ItemStack::of(result, 1) else { return };
    let creative = ctx.players[i].abilities.instabuild;
    let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
    if creative {
        let has = ctx.players[i].inventory.iter().any(|s| s.item == res.item);
        if !has {
            let _ = crate::game::admin::add_items(&mut ctx.players[i], res.item, 1);
        }
        crate::game::inventory::send_all(&mut ctx.players[i]);
        return;
    }
    let held = &mut ctx.players[i].inventory[slot];
    if held.count <= 1 {
        *held = res;
        crate::game::inventory::send_slot(&mut ctx.players[i], slot);
        return;
    }
    held.count -= 1;
    crate::game::inventory::send_slot(&mut ctx.players[i], slot);
    if crate::game::admin::capacity(&ctx.players[i], res.item) >= 1 {
        crate::game::admin::add_items(&mut ctx.players[i], res.item, 1);
        crate::game::inventory::send_all(&mut ctx.players[i]);
    } else {
        crate::entity::types::item::drop_from_player(ctx, i, res, false, false);
    }
}

/// vanilla ItemStack.hurtAndBreak(amount, player, hand slot) for a held tool: unbreaking draws
/// from the level random (`EnchantmentHelper.processDurabilityChange(serverLevel, ..)`); a
/// broken item sends the 47/48 entity event and awards the `broken` stat
/// (`ServerPlayer.onEquippedItemBroken`).
pub fn hurt_held_item(ctx: &mut crate::game::ctx::Ctx, i: usize, main_hand: bool, amount: i32) {
    if ctx.players[i].has_infinite_materials() {
        return;
    }
    let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
    let mut stack = std::mem::take(&mut ctx.players[i].inventory[slot]);
    if !stack.is_damageable_item() {
        ctx.players[i].inventory[slot] = stack;
        return;
    }
    let item_name = stack.item_name();
    let broke = crate::combat::equipment::hurt_and_break(&mut stack, amount, false, &mut ctx.level.random);
    let p = &mut ctx.players[i];
    p.inventory[slot] = if broke || stack.is_empty() { ItemStack::EMPTY } else { stack };
    crate::game::inventory::send_slot(p, slot);
    if broke {
        let ev = if main_hand { 47 } else { 48 };
        let eid = ctx.players[i].entity_id;
        crate::combat::player::broadcast_and_send(ctx, i, &mc_protocol::packets::play::EntityEvent { entity_id: eid, event: ev });
        crate::advancement::stats::award(ctx, i, "minecraft:broken", item_name, 1);
    }
}

/// vanilla `ItemStack.hurtAndBreak(amount, player, armor slot)` for an armor slot (storage index
/// 5 head … 8 feet): break event 49–52 and the `broken` stat.
pub fn hurt_player_slot(ctx: &mut crate::game::ctx::Ctx, i: usize, slot: usize, amount: i32) {
    if ctx.players[i].has_infinite_materials() || !(5..=8).contains(&slot) {
        return;
    }
    let mut stack = std::mem::take(&mut ctx.players[i].inventory[slot]);
    if !stack.is_damageable_item() {
        ctx.players[i].inventory[slot] = stack;
        return;
    }
    let item_name = stack.item_name();
    let broke = crate::combat::equipment::hurt_and_break(&mut stack, amount, false, &mut ctx.level.random);
    let p = &mut ctx.players[i];
    p.inventory[slot] = if broke || stack.is_empty() { ItemStack::EMPTY } else { stack };
    crate::game::inventory::send_slot(p, slot);
    if broke {
        // LivingEntity.entityEventForEquipmentBreak: HEAD 49, CHEST 50, LEGS 51, FEET 52
        let ev = 49 + (slot as i8 - 5);
        let eid = ctx.players[i].entity_id;
        crate::combat::player::broadcast_and_send(ctx, i, &mc_protocol::packets::play::EntityEvent { entity_id: eid, event: ev });
        crate::advancement::stats::award(ctx, i, "minecraft:broken", item_name, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_components_of_combat_items() {
        let sword = ItemStack::of("minecraft:diamond_sword", 1).unwrap();
        let m = modifiers_for_slot(&sword, Slot::MainHand);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].0, attributes::attr::ATTACK_DAMAGE);
        assert_eq!(m[0].1.amount, 6.0);
        assert!(modifiers_for_slot(&sword, Slot::OffHand).is_empty());
        assert_eq!(weapon(&sword), Some((1, 0.0)));
        let chest = ItemStack::of("minecraft:iron_chestplate", 1).unwrap();
        assert_eq!(equippable_slot(&chest), Some(Slot::Chest));
        assert_eq!(modifiers_for_slot(&chest, Slot::Chest)[0].1.amount, 6.0);
        let shield = ItemStack::of("minecraft:shield", 1).unwrap();
        let b = blocks_attacks(&shield).unwrap();
        assert_eq!(b.block_delay_ticks(), 5);
        assert_eq!(b.item_damage, (3.0, 1.0, 1.0));
        assert_eq!(b.damage_reductions.len(), 1);
        let totem = ItemStack::of("minecraft:totem_of_undying", 1).unwrap();
        let effects = death_protection(&totem).unwrap();
        assert!(matches!(effects[0], ConsumeEffect::ClearAllEffects));
        assert!(matches!(&effects[1], ConsumeEffect::ApplyEffects { effects, .. } if effects.len() == 3));
    }
}
