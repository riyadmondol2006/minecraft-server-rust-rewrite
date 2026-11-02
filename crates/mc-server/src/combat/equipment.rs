//! Equipment durability on hurt (vanilla `LivingEntity.doHurtEquipment`, `hurtArmor`,
//! `ItemStack.hurtAndBreak`) for mobs and players.
//!
//! OWNERSHIP: agent A (combat). Unbreaking (`EnchantmentHelper.processDurabilityChange`) goes
//! through [`super::enchant::process_durability_change`].

use super::items::{self, Slot};
use crate::entity::EntityBase;
use crate::entity::damage::DamageSource;
use crate::game::ctx::Ctx;
use crate::game::player::{HOTBAR_START, OFFHAND_SLOT, Player};
use crate::item::ItemStack;
use mc_nbt::Tag;

/// vanilla `ItemStack.canBeHurtBy(source)` (`damage_resistant` component: a damage type tag)
pub fn can_be_hurt_by(stack: &ItemStack, src: &DamageSource) -> bool {
    let Some(v) = items::component(stack, "minecraft:damage_resistant") else { return true };
    let Some(t) = v.get("types").and_then(|t| t.as_str()) else { return true };
    let Some(d) = crate::data::installed() else { return true };
    let tag = mc_registry::qualified(t.trim_start_matches('#'));
    let in_tag =
        d.registries.all_tags().get("minecraft:damage_type").and_then(|m| m.get(&tag)).is_some_and(|v| v.contains(&(src.ty.id as u32)));
    !in_tag
}

/// vanilla isBroken
pub fn is_broken(s: &ItemStack) -> bool {
    s.is_damageable_item() && s.damage_value() >= s.max_damage()
}

/// vanilla `hurtAndBreak(amount, …)` on a stack; returns whether it broke (stack shrunk).
pub fn hurt_and_break(stack: &mut ItemStack, amount: i32, infinite_materials: bool, rng: &mut mc_worldgen::random::LegacyRandom) -> bool {
    if !stack.is_damageable_item() || infinite_materials {
        return false;
    }
    let amount = if amount > 0 { super::enchant::process_durability_change(stack, amount, rng) } else { amount };
    if amount == 0 {
        return false;
    }
    let nd = stack.damage_value() + amount;
    stack.set("minecraft:damage", Tag::Int(nd.max(0)));
    if is_broken(stack) {
        stack.shrink(1);
        return true;
    }
    false
}

/// vanilla entityEventForEquipmentBreak
pub fn break_event(slot: Slot) -> i8 {
    match slot {
        Slot::MainHand => 47,
        Slot::OffHand => 48,
        Slot::Head => 49,
        Slot::Chest => 50,
        Slot::Legs => 51,
        Slot::Feet => 52,
        Slot::Body => 65,
        Slot::Saddle => 68,
    }
}

/// vanilla doHurtEquipment for a mob's equipment slots.
pub fn hurt_equipment(e: &mut EntityBase, _ctx: &mut Ctx, src: &DamageSource, damage: f32, slots: &[Slot]) {
    if damage <= 0.0 {
        return;
    }
    let dmg = (damage / 4.0).max(1.0) as i32;
    let Some(st) = e.living.as_deref_mut() else { return };
    let mut broken = Vec::new();
    for &slot in slots {
        let s = &st.equipment[slot as usize];
        let damage_on_hurt =
            items::component(s, "minecraft:equippable").map(|v| items::bool_of(&v, "damage_on_hurt", true)).unwrap_or(false);
        if items::equippable_slot(s).is_some() && damage_on_hurt && s.is_damageable_item() && can_be_hurt_by(s, src) {
            let mut stack = std::mem::take(&mut st.equipment[slot as usize]);
            if hurt_and_break(&mut stack, dmg, false, &mut st.random) {
                broken.push(slot);
            }
            st.equipment[slot as usize] = stack;
        }
    }
    for slot in broken {
        super::packets::broadcast_entity_event(e, break_event(slot));
    }
}

/// vanilla Mob/LivingEntity.hurtArmor (default: nothing; armored mobs damage their armor)
pub fn hurt_armor(e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, damage: f32) {
    // vanilla LivingEntity.hurtArmor is empty; Mob does not override it (only players and
    // wolves/horses with body armor do)
    let _ = (e, ctx, src, damage);
}

/// Storage index of a player's equipment slot.
pub fn player_slot_index(p: &Player, slot: Slot) -> Option<usize> {
    Some(match slot {
        Slot::MainHand => HOTBAR_START + p.selected,
        Slot::OffHand => OFFHAND_SLOT,
        Slot::Feet => 8,
        Slot::Legs => 7,
        Slot::Chest => 6,
        Slot::Head => 5,
        Slot::Body | Slot::Saddle => return None,
    })
}

/// The player's item in an equipment slot (vanilla getItemBySlot).
pub fn player_item(p: &Player, slot: Slot) -> ItemStack {
    player_slot_index(p, slot).map(|i| p.inventory[i].clone()).unwrap_or(ItemStack::EMPTY)
}

/// vanilla Player.hurtArmor / hurtHelmet (doHurtEquipment over armor slots) for player `i`.
pub fn hurt_player_equipment(ctx: &mut Ctx, i: usize, src: &DamageSource, damage: f32, slots: &[Slot]) {
    if damage <= 0.0 {
        return;
    }
    let dmg = (damage / 4.0).max(1.0) as i32;
    let infinite = ctx.players[i].has_infinite_materials();
    let mut broken = Vec::new();
    for &slot in slots {
        let Some(idx) = player_slot_index(&ctx.players[i], slot) else { continue };
        let s = &ctx.players[i].inventory[idx];
        let damage_on_hurt =
            items::component(s, "minecraft:equippable").map(|v| items::bool_of(&v, "damage_on_hurt", true)).unwrap_or(false);
        if items::equippable_slot(s).is_some() && damage_on_hurt && s.is_damageable_item() && can_be_hurt_by(s, src) {
            let p = &mut ctx.players[i];
            let mut stack = std::mem::take(&mut p.inventory[idx]);
            let mut rng = std::mem::replace(&mut p.random, mc_worldgen::random::LegacyRandom::new(0));
            if hurt_and_break(&mut stack, dmg, infinite, &mut rng) {
                broken.push(slot);
            }
            p.random = rng;
            p.inventory[idx] = stack;
        }
    }
    for slot in broken {
        let eid = ctx.players[i].entity_id;
        let pkt = mc_protocol::packets::play::EntityEvent { entity_id: eid, event: break_event(slot) };
        for (j, o) in ctx.players.iter().enumerate() {
            if j == i || o.tracking.contains(&eid) {
                o.send(&pkt);
            }
        }
    }
    // the inventory menu picks the durability change up in broadcastChanges
}
