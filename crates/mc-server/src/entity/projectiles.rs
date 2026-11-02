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
pub fn shoot_arrow_from_player(
    ctx: &mut Ctx,
    i: usize,
    weapon: &ItemStack,
    projectile: ItemStack,
    power: f32,
    uncertainty: f32,
    crit: bool,
) -> Option<crate::entity::Handle> {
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

// ---- TridentItem ------------------------------------------------------------------------------

/// `ItemStack.nextDamageWillBreak`
fn next_damage_will_break(s: &ItemStack) -> bool {
    s.is_damageable_item() && s.damage_value() >= s.max_damage() - 1
}

/// vanilla `EnchantmentHelper.getTridentSpinAttackStrength` (riptide)
pub fn trident_spin_attack_strength(s: &ItemStack) -> f32 {
    let mut r = mc_worldgen::random::LegacyRandom::new(0);
    crate::enchant::effects::modify(
        s,
        "minecraft:trident_spin_attack_strength",
        0.0,
        &mut r,
        crate::enchant::effects::Requirements::Unchecked,
    )
}

/// vanilla `Entity.isInWaterOrRain` for a player
fn player_in_water_or_rain(ctx: &Ctx, i: usize) -> bool {
    let p = &ctx.players[i];
    if p.combat.living.was_touching_water {
        return true;
    }
    if !ctx.level.is_raining() {
        return false;
    }
    let bp =
        mc_protocol::types::BlockPos::new(crate::physics::floor(p.pos.x), crate::physics::floor(p.pos.y), crate::physics::floor(p.pos.z));
    let top = mc_protocol::types::BlockPos::new(bp.x, crate::physics::floor(p.bounding_box().max[1]), bp.z);
    ctx.is_raining_at(bp) || ctx.is_raining_at(top)
}

/// vanilla `TridentItem.use`
pub fn trident_use(ctx: &mut Ctx, i: usize, main_hand: bool, stack: &ItemStack) -> InteractionResult {
    if next_damage_will_break(stack) {
        return InteractionResult::Fail;
    }
    if trident_spin_attack_strength(stack) > 0.0 && !player_in_water_or_rain(ctx, i) {
        return InteractionResult::Fail;
    }
    crate::item::use_item::start_using(ctx, i, main_hand);
    InteractionResult::Consume
}

/// vanilla `TridentItem.releaseUsing` (`remaining` = ticks left of the 72000 duration): throw a
/// `ThrownTrident` (power 2.5), or riptide (push + spin attack flag) in water / rain.
pub fn trident_release(ctx: &mut Ctx, i: usize, main_hand: bool, remaining: i32) {
    let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { OFFHAND_SLOT };
    let stack = ctx.players[i].inventory[slot].clone();
    if crate::item::use_item::INFINITE_USE - remaining < 10 {
        return;
    }
    let riptide = trident_spin_attack_strength(&stack);
    if riptide > 0.0 && !player_in_water_or_rain(ctx, i) {
        return;
    }
    if next_damage_will_break(&stack) {
        return;
    }
    let sound = crate::enchant::effects::pick_highest_level(&stack, "minecraft:trident_sound")
        .and_then(|v| {
            v.as_str().map(mc_registry::qualified).or_else(|| v.get("sound_id").and_then(|x| x.as_str()).map(mc_registry::qualified))
        })
        .unwrap_or_else(|| "minecraft:item.trident.throw".to_owned());
    crate::advancement::stats::award(ctx, i, "minecraft:used", "minecraft:trident", 1);
    // ItemStack.hurtWithoutBreaking(1, player)
    let infinite = ctx.players[i].has_infinite_materials();
    let mut held = stack.clone();
    if !infinite && held.is_damageable_item() {
        let mut r = mc_worldgen::random::LegacyRandom::new(rand::random());
        let n = crate::combat::enchant::process_durability_change(&held, 1, &mut r);
        if n != 0 {
            let d = (held.damage_value() + n).min(held.max_damage() - 1);
            held.set_component("minecraft:damage", mc_nbt::Tag::Int(d));
        }
    }
    if riptide == 0.0 {
        // consumeAndReturn(1, player): the thrown copy; the hand keeps the rest
        let thrown = held.copy_with_count(1);
        if !infinite {
            held.shrink(1);
        }
        ctx.players[i].inventory[slot] = held.normalized();
        crate::game::inventory::send_slot(&mut ctx.players[i], slot);
        let p = &ctx.players[i];
        let owner = (p.profile.id, p.entity_id);
        let (pos, eye, x_rot, y_rot, known, on_ground) = (p.pos, p.eye_pos().y, p.x_rot, p.y_rot, p.combat.known_movement, p.on_ground);
        let mut logic = crate::entity::types::arrow::ArrowEntity::new_trident(rand::random());
        logic.set_owner(Some((owner.0, owner.1, true)));
        let id = ctx.ids.allocate();
        let at = Vec3::new(pos.x, eye - 0.10000000149011612, pos.z);
        let mut e = crate::entity::Entity::new(
            crate::entity::types::kind("minecraft:trident"),
            id,
            at,
            Box::new(crate::entity::types::arrow::ArrowEntity::new_trident(0)),
        );
        {
            logic.set_trident_item(&mut e.base, &thrown);
            if infinite {
                logic.pickup = crate::entity::types::arrow::Pickup::CreativeOnly;
            }
            // shootFromRotation(player, xRot, yRot, 0, 2.5, 1.0)
            let d = 0.017453292f32;
            let xd = -crate::physics::mth_sin((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
            let yd = -crate::physics::mth_sin((x_rot * d) as f64);
            let zd = crate::physics::mth_cos((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
            logic.shoot(&mut e.base, xd as f64, yd as f64, zd as f64, 2.5, 1.0);
            e.base.delta =
                Vec3::new(e.base.delta.x + known.x, e.base.delta.y + if on_ground { 0.0 } else { known.y }, e.base.delta.z + known.z);
        }
        e.logic = Box::new(logic);
        let tpos = e.base.pos;
        ctx.add_fresh_entity(e);
        ctx.play_sound(None, tpos, &sound, crate::game::ctx::sound_source::PLAYERS, 1.0, 1.0);
        return;
    }
    ctx.players[i].inventory[slot] = held;
    crate::game::inventory::send_slot(&mut ctx.players[i], slot);
    // riptide: push along the look direction, spin attack for 20 ticks
    let p = &ctx.players[i];
    let (y_rot, x_rot) = (p.y_rot, p.x_rot);
    let d = 0.017453292f32;
    let mut xd = -crate::physics::mth_sin((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
    let mut yd = -crate::physics::mth_sin((x_rot * d) as f64);
    let mut zd = crate::physics::mth_cos((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
    let dist = (xd * xd + yd * yd + zd * zd).sqrt();
    xd *= riptide / dist;
    yd *= riptide / dist;
    zd *= riptide / dist;
    let p = &mut ctx.players[i];
    p.combat.delta = Vec3::new(p.combat.delta.x + xd as f64, p.combat.delta.y + yd as f64, p.combat.delta.z + zd as f64);
    p.combat.auto_spin_attack_ticks = 20;
    p.entity_data_dirty = true;
    crate::combat::player::send_motion(ctx, i);
    let at = ctx.players[i].pos;
    ctx.play_sound(None, at, &sound, crate::game::ctx::sound_source::PLAYERS, 1.0, 1.0);
}

// ---- CrossbowItem -----------------------------------------------------------------------------

/// vanilla quirk: `CrossbowItem.startSoundPlayed` / `midLoadSoundPlayed` are fields of the item
/// singleton, shared by every crossbow user on the server.
static CROSSBOW_SOUND_FLAGS: parking_lot::Mutex<(bool, bool)> = parking_lot::Mutex::new((false, false));

fn is_firework(s: &ItemStack) -> bool {
    s.is("minecraft:firework_rocket")
}

/// vanilla `Player.getProjectile(crossbow)`: a held arrow or firework rocket (offhand, then main
/// hand), else the first arrow of the inventory, else a free arrow with infinite materials.
pub fn crossbow_projectile(ctx: &Ctx, i: usize) -> Option<(Option<usize>, ItemStack)> {
    let p = &ctx.players[i];
    for slot in [OFFHAND_SLOT, p.selected_storage_slot()] {
        let s = &p.inventory[slot];
        if is_arrow(s) || is_firework(s) {
            return Some((Some(slot), s.clone()));
        }
    }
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

/// The `charged_projectiles` of a crossbow.
pub fn charged_projectiles(s: &ItemStack) -> Vec<ItemStack> {
    s.component("minecraft:charged_projectiles")
        .and_then(|t| t.as_list().map(|l| l.as_compounds().iter().filter_map(ItemStack::from_nbt).filter(|x| !x.is_empty()).collect()))
        .unwrap_or_default()
}

/// `ItemStackTemplate.CODEC` form of a stack (`count` omitted when 1)
fn template_nbt(s: &ItemStack) -> Option<mc_nbt::Compound> {
    let mut c = s.to_nbt()?;
    if c.get("count").and_then(|v| v.as_i32()) == Some(1) {
        c.shift_remove("count");
    }
    Some(c)
}

fn set_charged(s: &mut ItemStack, list: &[ItemStack]) {
    let tags: Vec<mc_nbt::Tag> = list.iter().filter_map(template_nbt).map(mc_nbt::Tag::Compound).collect();
    s.set_component("minecraft:charged_projectiles", mc_nbt::Tag::List(mc_nbt::List::from_tags(tags)));
}

/// vanilla `CrossbowItem.getChargeDuration` (quick charge: `crossbow_charge_time`)
pub fn crossbow_charge_duration(s: &ItemStack) -> i32 {
    let mut r = mc_worldgen::random::LegacyRandom::new(0);
    let t = crate::enchant::effects::modify(
        s,
        "minecraft:crossbow_charge_time",
        1.25,
        &mut r,
        crate::enchant::effects::Requirements::Unchecked,
    )
    .max(0.0);
    crate::physics::floor((t * 20.0) as f64)
}

/// vanilla `CrossbowItem.use`
pub fn crossbow_use(ctx: &mut Ctx, i: usize, main_hand: bool, stack: &ItemStack) -> InteractionResult {
    let charged = charged_projectiles(stack);
    if !charged.is_empty() {
        let power = if charged.iter().any(is_firework) { 1.6 } else { 3.15 };
        perform_shooting(ctx, i, main_hand, power, 1.0);
        return InteractionResult::Consume;
    }
    if crossbow_projectile(ctx, i).is_some() {
        *CROSSBOW_SOUND_FLAGS.lock() = (false, false);
        crate::item::use_item::start_using(ctx, i, main_hand);
        return InteractionResult::Consume;
    }
    InteractionResult::Fail
}

/// vanilla `CrossbowItem.onUseTick` (charging sounds, loading at full charge)
pub fn crossbow_use_tick(ctx: &mut Ctx, i: usize, main_hand: bool, remaining: i32) {
    let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { OFFHAND_SLOT };
    let stack = ctx.players[i].inventory[slot].clone();
    let sounds = crate::enchant::effects::pick_highest_level(&stack, "minecraft:crossbow_charging_sounds");
    let sound = |k: &str, default: &str| -> Option<String> {
        match &sounds {
            Some(v) => v.get(k).and_then(|x| {
                x.as_str().map(mc_registry::qualified).or_else(|| x.get("sound_id").and_then(|i| i.as_str()).map(mc_registry::qualified))
            }),
            None => Some(default.to_owned()),
        }
    };
    let tick_percent = (crate::item::use_item::INFINITE_USE - remaining) as f32 / crossbow_charge_duration(&stack) as f32;
    let at = ctx.players[i].pos;
    let mut flags = CROSSBOW_SOUND_FLAGS.lock();
    if tick_percent < 0.2 {
        *flags = (false, false);
    }
    let mut play = Vec::new();
    if tick_percent >= 0.2 && !flags.0 {
        flags.0 = true;
        play.extend(sound("start", "minecraft:item.crossbow.loading_start"));
    }
    if tick_percent >= 0.5 && !flags.1 {
        flags.1 = true;
        play.extend(sound("mid", "minecraft:item.crossbow.loading_middle"));
    }
    drop(flags);
    for s in play {
        ctx.play_sound(None, at, &s, crate::game::ctx::sound_source::PLAYERS, 0.5, 1.0);
    }
    if tick_percent >= 1.0 && charged_projectiles(&stack).is_empty() && try_load_projectiles(ctx, i, slot) {
        let pitch = 1.0 / (ctx.level.random.next_float() * 0.5 + 1.0) + 0.2;
        if let Some(s) = sound("end", "minecraft:item.crossbow.loading_end") {
            ctx.play_sound(None, at, &s, crate::game::ctx::sound_source::PLAYERS, 1.0, pitch);
        }
    }
}

/// vanilla `CrossbowItem.tryLoadProjectiles` → `ProjectileWeaponItem.draw`
fn try_load_projectiles(ctx: &mut Ctx, i: usize, weapon_slot: usize) -> bool {
    let Some((slot, projectile)) = crossbow_projectile(ctx, i) else { return false };
    let weapon = ctx.players[i].inventory[weapon_slot].clone();
    // EnchantmentHelper.processProjectileCount (multishot)
    let mut r = mc_worldgen::random::LegacyRandom::new(0);
    let count = (crate::enchant::effects::modify(
        &weapon,
        "minecraft:projectile_count",
        1.0,
        &mut r,
        crate::enchant::effects::Requirements::Unchecked,
    ) as i32)
        .max(0);
    let copy = projectile.clone();
    let mut drawn = Vec::new();
    for k in 0..count {
        let s = if k == 0 { draw_ammo(ctx, i, &weapon, slot, &projectile, false) } else { draw_ammo(ctx, i, &weapon, None, &copy, true) };
        if !s.is_empty() {
            drawn.push(s);
        }
    }
    if drawn.is_empty() {
        return false;
    }
    let mut w = ctx.players[i].inventory[weapon_slot].clone();
    set_charged(&mut w, &drawn);
    ctx.players[i].inventory[weapon_slot] = w;
    crate::game::inventory::send_slot(&mut ctx.players[i], weapon_slot);
    true
}

/// vanilla `ProjectileWeaponItem.useAmmo(weapon, projectile, holder, forceInfinite)`
fn draw_ammo(ctx: &mut Ctx, i: usize, weapon: &ItemStack, slot: Option<usize>, projectile: &ItemStack, force_infinite: bool) -> ItemStack {
    let n = if force_infinite || ctx.players[i].has_infinite_materials() {
        0
    } else {
        let mut r = mc_worldgen::random::LegacyRandom::new(0);
        let p2 = projectile.clone();
        let params = move |lvl: i32| crate::enchant::effects::item_params(&p2, lvl);
        crate::enchant::effects::modify(
            weapon,
            "minecraft:ammo_use",
            1.0,
            &mut r,
            crate::enchant::effects::Requirements::Loot { ctx, params: &params },
        ) as i32
    };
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

/// JOML `Quaternionf.setAngleAxis(angle, axis)` + `Vector3f.rotate` (float math)
fn rotate_about(v: [f32; 3], axis: [f32; 3], angle: f32) -> [f32; 3] {
    let h = angle / 2.0;
    let sin = (h as f64).sin() as f32;
    let inv = 1.0 / ((axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]) as f64).sqrt() as f32;
    let (x, y, z) = (axis[0] * inv * sin, axis[1] * inv * sin, axis[2] * inv * sin);
    // Math.cosFromSin(sin, angle)
    let cos = (1.0 - sin * sin).sqrt();
    let a = h + std::f32::consts::FRAC_PI_2;
    let two_pi = std::f32::consts::PI * 2.0;
    let mut b = a - ((a / two_pi) as i32) as f32 * two_pi;
    if b < 0.0 {
        b += two_pi;
    }
    let w = if b >= std::f32::consts::PI { -cos } else { cos };
    let (xx, yy, zz, ww) = (x * x, y * y, z * z, w * w);
    let (xy, xz, yz, xw, zw, yw) = (x * y, x * z, y * z, x * w, z * w, y * w);
    let k = 1.0 / (xx + yy + zz + ww);
    let [vx, vy, vz] = v;
    [
        (xx - yy - zz + ww) * k * vx + (2.0 * (xy - zw) * k) * vy + (2.0 * (xz + yw) * k) * vz,
        (2.0 * (xy + zw) * k) * vx + (yy - xx - zz + ww) * k * vy + (2.0 * (yz - xw) * k) * vz,
        (2.0 * (xz - yw) * k) * vx + (2.0 * (yz + xw) * k) * vy + ((zz - xx - yy + ww) * k) * vz,
    ]
}

/// vanilla `CrossbowItem.getShotPitch`
fn shot_pitch(r: &mut mc_worldgen::random::LegacyRandom, index: usize) -> f32 {
    if index == 0 {
        return 1.0;
    }
    let high = index & 1 == 1;
    let range = if high { 0.63 } else { 0.43 };
    1.0 / (r.next_float() * 0.5 + 1.8) + range
}

/// vanilla `CrossbowItem.performShooting` → `ProjectileWeaponItem.shoot` (players)
pub fn perform_shooting(ctx: &mut Ctx, i: usize, main_hand: bool, power: f32, uncertainty: f32) {
    let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { OFFHAND_SLOT };
    let mut weapon = ctx.players[i].inventory[slot].clone();
    let charged = charged_projectiles(&weapon);
    set_charged(&mut weapon, &[]);
    ctx.players[i].inventory[slot] = weapon.clone();
    crate::game::inventory::send_slot(&mut ctx.players[i], slot);
    if charged.is_empty() {
        return;
    }
    // EnchantmentHelper.processProjectileSpread (multishot: 10°)
    let mut r = mc_worldgen::random::LegacyRandom::new(0);
    let max_angle = crate::enchant::effects::modify(
        &weapon,
        "minecraft:projectile_spread",
        0.0,
        &mut r,
        crate::enchant::effects::Requirements::Unchecked,
    )
    .max(0.0);
    let n = charged.len();
    let step = if n == 1 { 0.0 } else { 2.0 * max_angle / (n - 1) as f32 };
    let offset = (((n - 1) % 2) as f32 * step) / 2.0;
    let mut direction = 1.0f32;
    for (index, projectile) in charged.iter().enumerate() {
        if projectile.is_empty() {
            continue;
        }
        let angle = offset + direction * ((index + 1) / 2) as f32 * step;
        direction = -direction;
        let p = &ctx.players[i];
        let (pos, eye_y, x_rot, y_rot) = (p.pos, p.eye_pos().y, p.x_rot, p.y_rot);
        let owner = (p.profile.id, p.entity_id);
        // shootProjectile: the view vector rotated about the up vector by `angle`
        let up = crate::entity::types::firework::view_vector(x_rot - 90.0, y_rot);
        let view = crate::entity::types::firework::view_vector(x_rot, y_rot);
        let shot =
            rotate_about([view.x as f32, view.y as f32, view.z as f32], [up.x as f32, up.y as f32, up.z as f32], angle * 0.017453292);
        if is_firework(projectile) {
            let at = Vec3::new(pos.x, eye_y - 0.15000000596046448, pos.z);
            let mut rocket = crate::entity::types::firework::new_rocket(ctx, at, projectile, Some((owner.0, owner.1)), true);
            {
                let crate::entity::Entity { base, logic } = &mut rocket;
                if let Some(f) = logic.as_any_mut().downcast_mut::<crate::entity::types::firework::FireworkRocket>() {
                    f.core.shoot(base, shot[0] as f64, shot[1] as f64, shot[2] as f64, power, uncertainty);
                }
            }
            ctx.add_fresh_entity(rocket);
        } else {
            let mut arrow = crate::entity::types::arrow::new_from_shooter(
                ctx,
                pos,
                eye_y,
                (owner.0, owner.1, true),
                projectile.clone(),
                Some(weapon.clone()),
            );
            {
                let crate::entity::Entity { base, logic } = &mut arrow;
                if let Some(a) = logic.as_any_mut().downcast_mut::<crate::entity::types::arrow::ArrowEntity>() {
                    // the AbstractArrow constructor: piercing from the weapon (projectile_piercing)
                    let mut r = mc_worldgen::random::LegacyRandom::new(0);
                    let pierce = (crate::enchant::effects::modify(
                        &weapon,
                        "minecraft:projectile_piercing",
                        0.0,
                        &mut r,
                        crate::enchant::effects::Requirements::Unchecked,
                    ) as i32)
                        .max(0);
                    if pierce > 0 {
                        crate::entity::types::arrow::ArrowEntity::set_pierce_level(base, pierce.min(127) as u8);
                    }
                    // createProjectile: players' crossbow arrows are critical, CROSSBOW_HIT sound
                    crate::entity::types::arrow::ArrowEntity::set_crit(base, true);
                    a.sound_event = "minecraft:item.crossbow.hit".into();
                    a.shoot(base, shot[0] as f64, shot[1] as f64, shot[2] as f64, power, uncertainty);
                }
            }
            ctx.add_fresh_entity(arrow);
        }
        let pitch = shot_pitch(&mut ctx.players[i].random, index);
        let at = ctx.players[i].pos;
        ctx.play_sound(None, at, "minecraft:item.crossbow.shoot", crate::game::ctx::sound_source::PLAYERS, 1.0, pitch);
        crate::combat::items::hurt_held_item(ctx, i, main_hand, if is_firework(projectile) { 3 } else { 1 });
        weapon = ctx.players[i].inventory[slot].clone();
        if weapon.is_empty() {
            break;
        }
    }
    crate::advancement::triggers::shot_crossbow(ctx, i, &weapon);
    crate::advancement::stats::award(ctx, i, "minecraft:used", "minecraft:crossbow", 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossbow_rotation_and_pitch() {
        // rotating the view vector about the up vector by 0 keeps it
        let v = rotate_about([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], 0.0);
        assert!((v[0]).abs() < 1e-6 && (v[2] - 1.0).abs() < 1e-6);
        // 90° about +y turns +z into +x
        let v = rotate_about([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], std::f32::consts::FRAC_PI_2);
        assert!((v[0] - 1.0).abs() < 1e-5 && v[2].abs() < 1e-5, "{v:?}");
        let mut r = mc_worldgen::random::LegacyRandom::new(3);
        assert_eq!(shot_pitch(&mut r, 0), 1.0);
        let p = shot_pitch(&mut r, 1);
        assert!(p > 0.63 && p < 1.19);
    }

    #[test]
    fn bow_power_curve() {
        assert_eq!(bow_power_for_time(0), 0.0);
        assert!((bow_power_for_time(10) - (0.25 + 1.0) / 3.0).abs() < 1e-6);
        assert_eq!(bow_power_for_time(20), 1.0);
        assert_eq!(bow_power_for_time(100), 1.0);
    }
}
