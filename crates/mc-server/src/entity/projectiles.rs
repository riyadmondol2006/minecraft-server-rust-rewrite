//! Player projectile weapons: vanilla `BowItem` (`use` / `releaseUsing`) with
//! `ProjectileWeaponItem.draw / useAmmo / shoot` and `Player.getProjectile`, firing agent A's
//! arrow entity (`entity::types::arrow`). The spawn API (`shoot_arrow_from_player`) is shared
//! with other projectile weapons.
//!
//! Not implemented (explicit): crossbows, tridents, thrown items (snowballs, eggs, ender
//! pearls, potions, experience bottles), fishing bobbers, multishot / piercing enchantment
//! effects beyond `infinity`'s ammo use (agent C's enchantment engine).
//!
//! OWNERSHIP: agent A2.

use mc_protocol::types::Vec3;

use crate::block::InteractionResult;
use crate::game::ctx::Ctx;
use crate::game::player::{HOTBAR_START, OFFHAND_SLOT};
use crate::item::ItemStack;

/// vanilla BowItem.getPowerForTime
pub fn bow_power_for_time(time_held: i32) -> f32 {
    let pow = time_held as f32 / 20.0;
    let p = (pow * pow + pow * 2.0) / 3.0;
    if p > 1.0 { 1.0 } else { p }
}

/// vanilla ProjectileWeaponItem.ARROW_ONLY (`#minecraft:arrows`)
fn is_arrow(s: &ItemStack) -> bool {
    crate::combat::items::has_tag(s, "minecraft:arrows")
}

/// vanilla Player.getProjectile(bow): held arrows (offhand, then main hand), then the inventory
/// (hotbar, then main), then a plain arrow for players with infinite materials. Returns the
/// inventory slot (`None` = the free creative arrow).
pub fn player_projectile(ctx: &Ctx, i: usize) -> Option<(Option<usize>, ItemStack)> {
    let p = &ctx.players[i];
    let main = p.selected_storage_slot();
    for slot in [OFFHAND_SLOT, main] {
        let s = &p.inventory[slot];
        if is_arrow(s) {
            return Some((Some(slot), s.clone()));
        }
    }
    // vanilla Inventory order: 0..9 hotbar, 9..36 main
    for slot in (HOTBAR_START..HOTBAR_START + 9).chain(9..HOTBAR_START) {
        let s = &p.inventory[slot];
        if is_arrow(s) {
            return Some((Some(slot), s.clone()));
        }
    }
    if p.has_infinite_materials() {
        return ItemStack::of("minecraft:arrow", 1).map(|s| (None, s));
    }
    None
}

/// vanilla BowItem.use: start drawing when there is ammunition (or infinite materials)
pub fn bow_use(ctx: &mut Ctx, i: usize, main_hand: bool) -> InteractionResult {
    if ctx.players[i].has_infinite_materials() || player_projectile(ctx, i).is_some() {
        crate::item::use_item::start_using(ctx, i, main_hand);
        return InteractionResult::Consume;
    }
    InteractionResult::Fail
}

/// vanilla EnchantmentHelper.processAmmoUse for a bow: `infinity` sets plain arrows to 0
fn ammo_use(weapon: &ItemStack, projectile: &ItemStack) -> i32 {
    if projectile.item_name() == "minecraft:arrow" && crate::enchant::item_enchantment_level("minecraft:infinity", weapon) > 0 {
        0
    } else {
        1
    }
}

/// vanilla ProjectileWeaponItem.useAmmo for the first projectile
fn use_ammo(ctx: &mut Ctx, i: usize, weapon: &ItemStack, slot: Option<usize>, projectile: &ItemStack) -> ItemStack {
    let infinite = ctx.players[i].has_infinite_materials();
    let n = if infinite { 0 } else { ammo_use(weapon, projectile) };
    if n > projectile.count {
        return ItemStack::EMPTY;
    }
    if n == 0 {
        let mut s = projectile.copy_with_count(1);
        s.set("minecraft:intangible_projectile", mc_nbt::Tag::Compound(mc_nbt::Compound::new()));
        return s;
    }
    let Some(slot) = slot else { return projectile.copy_with_count(n) };
    let inv = &mut ctx.players[i].inventory[slot];
    let used = inv.copy_with_count(n);
    inv.count -= n;
    if inv.count <= 0 {
        *inv = ItemStack::EMPTY;
    }
    crate::game::inventory::send_slot(&mut ctx.players[i], slot);
    used
}

/// Spawn an arrow fired by player `i` (vanilla createProjectile + shootFromRotation +
/// spawnProjectile): `power` and `uncertainty` as for `Projectile.shoot`.
pub fn shoot_arrow_from_player(ctx: &mut Ctx, i: usize, weapon: &ItemStack, projectile: ItemStack, power: f32, uncertainty: f32, crit: bool) -> Option<crate::entity::Handle> {
    let p = &ctx.players[i];
    let owner = (p.profile.id, p.entity_id, true);
    let (pos, eye) = (p.pos, p.eye_pos().y);
    let (x_rot, y_rot) = (p.x_rot, p.y_rot);
    let known = p.combat.known_movement;
    let on_ground = p.on_ground;
    let mut arrow = crate::entity::types::arrow::new_from_shooter(ctx, pos, eye, owner, projectile, Some(weapon.clone()));
    {
        let crate::entity::Entity { base, logic } = &mut arrow;
        let a = logic.as_any_mut().downcast_mut::<crate::entity::types::arrow::ArrowEntity>()?;
        if crit {
            crate::entity::types::arrow::ArrowEntity::set_crit(base, true);
        }
        // vanilla Projectile.shootFromRotation(shooter, xRot, yRot, 0, power, uncertainty)
        let d = 0.017453292f32;
        let xd = -crate::physics::mth_sin((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
        let yd = -crate::physics::mth_sin((x_rot * d) as f64);
        let zd = crate::physics::mth_cos((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
        a.shoot(base, xd as f64, yd as f64, zd as f64, power, uncertainty);
        base.delta = Vec3::new(base.delta.x + known.x, base.delta.y + if on_ground { 0.0 } else { known.y }, base.delta.z + known.z);
    }
    ctx.add_fresh_entity(arrow)
}

/// vanilla BowItem.releaseUsing (`remaining` = use ticks left of the 72000 duration)
pub fn bow_release(ctx: &mut Ctx, i: usize, main_hand: bool, bow: &ItemStack, remaining: i32) {
    let Some((slot, projectile)) = player_projectile(ctx, i) else { return };
    let held = 72000 - remaining;
    let pow = bow_power_for_time(held);
    if (pow as f64) < 0.1 {
        return;
    }
    let drawn = use_ammo(ctx, i, bow, slot, &projectile);
    if !drawn.is_empty() {
        shoot_arrow_from_player(ctx, i, bow, drawn, pow * 3.0, 1.0, pow == 1.0);
        crate::combat::items::hurt_held_item(ctx, i, main_hand, 1);
    }
    let pitch = 1.0 / (ctx.level.random.next_float() * 0.4 + 1.2) + pow * 0.5;
    let at = ctx.players[i].pos;
    ctx.play_sound(None, at, "minecraft:entity.arrow.shoot", crate::game::ctx::sound_source::PLAYERS, 1.0, pitch);
    crate::advancement::stats::award(ctx, i, "minecraft:used", "minecraft:bow", 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bow_power_curve() {
        assert_eq!(bow_power_for_time(0), 0.0);
        assert!((bow_power_for_time(10) - (0.25 + 1.0) / 3.0).abs() < 1e-6);
        assert_eq!(bow_power_for_time(20), 1.0);
        assert_eq!(bow_power_for_time(100), 1.0);
    }
}
