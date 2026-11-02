//! Mob item pickup and equipping (vanilla `Mob.wantsToPickUp / pickUpItem / equipItemIfPossible /
//! canReplaceCurrentItem / compareArmor / compareWeapons / canReplaceEqualItem`,
//! `LivingEntity.getEquipmentSlotForItem / isEquippableInSlot / take / onEquipItem`).
//!
//! OWNERSHIP: agent A2.

use mc_protocol::types::Vec3;
use serde_json::Value;

use crate::combat::items::{self, Slot};
use crate::entity::ai::MobLike;
use crate::entity::attributes::{Op, attr};
use crate::entity::{EntityBase, Handle};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `Mob.wantsToPickUp`: `canHoldItem(stack)`
pub fn wants_to_pick_up_default<M: MobLike>(m: &M, e: &EntityBase, stack: &ItemStack) -> bool {
    m.can_hold_item(e, stack)
}

/// vanilla `Equippable.canBeEquippedBy(type)`: `allowed_entities` absent or containing the type
pub fn can_be_equipped_by(eq: &Value, kind: mc_data::EntityKind) -> bool {
    let Some(allowed) = eq.get("allowed_entities") else { return true };
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    let matches = |s: &str| -> bool {
        if let Some(tag) = s.strip_prefix('#') {
            crate::entity::living::entity_has_tag(kind, tag)
        } else {
            mc_registry::qualified(s) == name
        }
    };
    match allowed {
        Value::String(s) => matches(s),
        Value::Array(list) => list.iter().filter_map(|v| v.as_str()).any(matches),
        _ => true,
    }
}

/// vanilla `LivingEntity.getEquipmentSlotForItem`
pub fn equipment_slot_for_item<M: MobLike>(m: &M, stack: &ItemStack) -> Slot {
    match items::equippable_slot(stack) {
        Some(s) if m.can_use_slot(s) => s,
        _ => Slot::MainHand,
    }
}

/// vanilla `LivingEntity.isEquippableInSlot`
pub fn is_equippable_in_slot<M: MobLike>(m: &M, e: &EntityBase, stack: &ItemStack, slot: Slot) -> bool {
    match items::component(stack, "minecraft:equippable") {
        None => slot == Slot::MainHand && m.can_use_slot(Slot::MainHand),
        Some(eq) => {
            let eq_slot = eq.get("slot").and_then(|v| v.as_str()).and_then(Slot::by_name);
            eq_slot == Some(slot) && m.can_use_slot(slot) && can_be_equipped_by(&eq, e.kind)
        }
    }
}

/// vanilla `EquipmentSlot.limit`: armour/body/saddle slots hold one item, hands are unlimited
pub fn slot_limit(slot: Slot, mut stack: ItemStack) -> ItemStack {
    if slot.is_hand() { stack } else { stack.split(1) }
}

/// vanilla `EnchantmentHelper.has(stack, PREVENT_ARMOR_CHANGE)`
pub fn has_prevent_armor_change(stack: &ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let res = crate::item::resources::get();
    let levels = crate::predicate::enchantment_levels(stack.component("minecraft:enchantments").as_deref());
    levels.iter().any(|(id, _)| res.enchantments.get(id).is_some_and(|en| en.has_effect("minecraft:prevent_armor_change")))
}

/// vanilla `Mob.getApproximateAttributeWith`: `ItemAttributeModifiers.compute(attribute,
/// base, slot)` starting from the mob's base value (0 when it lacks the attribute)
pub fn approximate_attribute_with(e: &EntityBase, stack: &ItemStack, a: u8, slot: Slot) -> f64 {
    let base = e.living.as_deref().filter(|l| l.attributes.has(a)).and_then(|l| l.attributes.get(a)).map(|i| i.base()).unwrap_or(0.0);
    let mut value = base;
    for m in items::attribute_modifiers(stack) {
        if m.attr != a || !slot.in_group(&m.group) {
            continue;
        }
        let amount = m.modifier.amount;
        value += match m.modifier.op {
            Op::AddValue => amount,
            Op::AddMultipliedBase => amount * base,
            Op::AddMultipliedTotal => amount * value,
        };
    }
    value
}

/// vanilla `Mob.canReplaceEqualItem`
pub fn can_replace_equal_item(new: &ItemStack, current: &ItemStack) -> bool {
    let count = |s: &ItemStack| crate::predicate::enchantment_levels(s.component("minecraft:enchantments").as_deref()).len();
    let (n, c) = (count(new), count(current));
    if n != c {
        return n > c;
    }
    let (nd, cd) = (new.damage_value(), current.damage_value());
    if nd != cd {
        return nd < cd;
    }
    new.component("minecraft:custom_name").is_some() && current.component("minecraft:custom_name").is_none()
}

/// vanilla `Mob.canReplaceCurrentItem`
pub fn can_replace_current_item_default<M: MobLike>(m: &M, e: &EntityBase, new: &ItemStack, current: &ItemStack, slot: Slot) -> bool {
    if current.is_empty() {
        return true;
    }
    if slot.is_armor() {
        // vanilla compareArmor
        if has_prevent_armor_change(current) {
            return false;
        }
        let (nd, od) = (approximate_attribute_with(e, new, attr::ARMOR, slot), approximate_attribute_with(e, current, attr::ARMOR, slot));
        let (nt, ot) = (
            approximate_attribute_with(e, new, attr::ARMOR_TOUGHNESS, slot),
            approximate_attribute_with(e, current, attr::ARMOR_TOUGHNESS, slot),
        );
        if nd != od {
            return nd > od;
        }
        if nt != ot {
            return nt > ot;
        }
        return can_replace_equal_item(new, current);
    }
    if slot == Slot::MainHand {
        // vanilla compareWeapons
        if let Some(tag) = m.preferred_weapon_tag() {
            let (cur_pref, new_pref) = (items::has_tag(current, tag), items::has_tag(new, tag));
            if cur_pref && !new_pref {
                return false;
            }
            if !cur_pref && new_pref {
                return true;
            }
        }
        let (na, oa) = (
            approximate_attribute_with(e, new, attr::ATTACK_DAMAGE, slot),
            approximate_attribute_with(e, current, attr::ATTACK_DAMAGE, slot),
        );
        if na != oa {
            return na > oa;
        }
        return can_replace_equal_item(new, current);
    }
    false
}

/// vanilla `LivingEntity.onEquipItem` (server part): the equip sound when the item changes
pub fn on_equip_item(e: &EntityBase, ctx: &mut Ctx, slot: Slot, old: &ItemStack, new: &ItemStack) {
    if crate::item::same_item_same_components(old, new) || e.first_tick {
        return;
    }
    let Some(eq) = items::component(new, "minecraft:equippable") else { return };
    let silent = e.data.bool(crate::entity::data::base::SILENT);
    if !silent && eq.get("slot").and_then(|v| v.as_str()).and_then(Slot::by_name) == Some(slot) {
        let sound = match eq.get("equip_sound") {
            Some(Value::String(s)) => mc_registry::qualified(s),
            Some(Value::Object(o)) => o
                .get("sound_id")
                .and_then(|v| v.as_str())
                .map(mc_registry::qualified)
                .unwrap_or_else(|| "minecraft:item.armor.equip_generic".into()),
            _ => "minecraft:item.armor.equip_generic".into(),
        };
        let src = crate::entity::living::hurt::sound_source(e.kind);
        ctx.play_sound(None, e.pos, &sound, src, 1.0, 1.0);
    }
}

/// vanilla `Mob.setItemSlotAndDropWhenKilled` (setItemSlot + setGuaranteedDrop)
pub fn set_item_slot_and_drop_when_killed<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, slot: Slot, stack: ItemStack) {
    let old = std::mem::replace(&mut e.liv().equipment[slot as usize], stack.clone());
    on_equip_item(e, ctx, slot, &old, &stack);
    // vanilla DropChances.withGuaranteedDrop: chance 2.0 (> 1 = always, undamaged)
    m.ai_mut().drop_chances[slot as usize] = 2.0;
}

/// vanilla `Mob.equipItemIfPossible`: the stack that was equipped (empty when refused)
pub fn equip_item_if_possible<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, stack: ItemStack) -> ItemStack {
    let mut slot = equipment_slot_for_item(m, &stack);
    if !is_equippable_in_slot(m, e, &stack, slot) {
        return ItemStack::EMPTY;
    }
    let mut current = e.liv().equipment[slot as usize].clone();
    let mut can_replace = m.can_replace_current_item(e, &stack, &current, slot);
    if slot.is_armor() && !can_replace {
        slot = Slot::MainHand;
        current = e.liv().equipment[slot as usize].clone();
        can_replace = current.is_empty();
    }
    if can_replace && m.can_hold_item(e, &stack) {
        let chance = m.ai().drop_chances[slot as usize];
        if !current.is_empty() && (e.liv().random.next_float() - 0.1).max(0.0) < chance {
            crate::entity::living::hurt::spawn_at_location(ctx, e, current, 0.0);
        }
        let to_equip = slot_limit(slot, stack);
        set_item_slot_and_drop_when_killed(m, e, ctx, slot, to_equip.clone());
        m.ai_mut().persistence_required = true;
        return to_equip;
    }
    ItemStack::EMPTY
}

/// vanilla `LivingEntity.take(entity, count)`: the pickup animation for the item's trackers
pub fn take(ctx: &mut Ctx, item: Handle, taker_id: i32, amount: i32) {
    if let Some(x) = ctx.level.entities.get(item)
        && x.base.removed.is_none()
    {
        x.base.tracked.broadcast(&mc_protocol::packets::play::TakeItemEntity { item_id: x.base.id, player_id: taker_id, amount });
    }
}

/// The item entity's stack (clone) when it is still a live item entity.
pub fn item_stack_of(ctx: &Ctx, item: Handle) -> Option<ItemStack> {
    let x = ctx.level.entities.get(item)?;
    if x.base.removed.is_some() {
        return None;
    }
    x.logic_as::<crate::entity::types::item::ItemEntity>().map(|it| it.item.clone())
}

/// Shrink the item entity's stack by `n`, discarding it when empty (vanilla
/// `itemStack.shrink(n); if empty → entity.discard()`).
pub fn shrink_item_entity(ctx: &mut Ctx, item: Handle, n: i32) {
    let Some(x) = ctx.level.entities.get_mut(item) else { return };
    let crate::entity::Entity { base, logic } = x;
    let Some(it) = logic.as_any_mut().downcast_mut::<crate::entity::types::item::ItemEntity>() else { return };
    // vanilla ItemStack.shrink mutates the synched stack in place (no dirty flag)
    it.item.count -= n;
    if it.item.count <= 0 {
        it.item = ItemStack::EMPTY;
        base.discard();
    }
    it.sync_silently(base);
}

/// vanilla `Mob.pickUpItem` (default: equip the stack)
pub fn pick_up_item_default<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, item: Handle) {
    let Some(stack) = item_stack_of(ctx, item) else { return };
    let equipped = equip_item_if_possible(m, e, ctx, stack);
    if !equipped.is_empty() {
        // vanilla onItemPickup: the thrown_item_picked_up_by_entity criterion (advancements:
        // agent C2) is not triggered here
        take(ctx, item, e.id, equipped.count);
        shrink_item_entity(ctx, item, equipped.count);
    }
}

/// Distance helper used by sensors.
pub fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}
