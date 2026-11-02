//! The player's living side: vanilla `Player`/`ServerPlayer` `hurtServer`, `actuallyHurt`,
//! `die` (death screen, death message, inventory/xp drops, keepInventory), the respawn flow
//! (`PlayerList.respawn`), the living tick (air, drowning, fire, void, suffocation, effects,
//! equipment attributes, attack strength), fall damage from client moves, effect packets,
//! health sync, and the player NBT keys these own.
//!
//! OWNERSHIP: agent A (combat). Player fields live in `PlayerCombat` (`Player::combat`).

use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Vec3};

use super::items::Slot;
use super::packets;
use crate::entity::attributes::attr;
use crate::entity::damage::{CombatChange, CombatEntry, DamageSource, tag};
use crate::entity::effects::{self, EffectInstance};
use crate::entity::living::{self, EffectAction, LivingState};
use crate::game::Game;
use crate::game::ctx::Ctx;
use crate::game::player::Player;
use crate::physics::floor;

const PLAYER_KIND: &str = "minecraft:player";

fn kind() -> mc_data::EntityKind {
    crate::entity::types::kind(PLAYER_KIND)
}

/// Send `pkt` to the player and everyone tracking it (vanilla broadcastAndSend).
pub fn broadcast_and_send<P: mc_protocol::Packet>(ctx: &Ctx, i: usize, pkt: &P) {
    let eid = ctx.players[i].entity_id;
    let payload = mc_protocol::encode_packet(pkt);
    for (j, o) in ctx.players.iter().enumerate() {
        if j == i || o.tracking.contains(&eid) {
            o.out.send_payload(payload.clone());
        }
    }
}

/// Send to trackers only (vanilla sendToTrackingPlayers).
pub fn send_to_trackers<P: mc_protocol::Packet>(ctx: &Ctx, i: usize, pkt: &P) {
    let eid = ctx.players[i].entity_id;
    let payload = mc_protocol::encode_packet(pkt);
    for (j, o) in ctx.players.iter().enumerate() {
        if j != i && o.tracking.contains(&eid) {
            o.out.send_payload(payload.clone());
        }
    }
}

/// vanilla LivingEntity.setHealth for a player (clamped to max health).
pub fn set_health(p: &mut Player, h: f32) {
    let max = p.combat.living.max_health();
    p.health = h.clamp(0.0, max);
}

/// vanilla LivingEntity.heal
pub fn heal(ctx: &mut Ctx, i: usize, amount: f32) {
    let p = &mut ctx.players[i];
    if p.health > 0.0 {
        let h = p.health + amount;
        set_health(p, h);
    }
}

/// vanilla Player.isInvulnerableTo (+ base): game rules for drowning/fall/fire/freeze.
fn is_invulnerable_to(ctx: &Ctx, i: usize, src: &DamageSource) -> bool {
    let p = &ctx.players[i];
    if p.removed {
        return true;
    }
    // vanilla isInvulnerableToBase: isInvulnerable() is the entity's Invulnerable flag (players:
    // never set by mcrs) or temporary invulnerability
    if src.is(tag::IS_FALL) && living::entity_has_tag(kind(), "minecraft:fall_damage_immune") {
        return true;
    }
    if src.is(tag::IS_DROWNING) {
        return !ctx.rule_bool("minecraft:drowning_damage");
    }
    if src.is(tag::IS_FALL) {
        return !ctx.rule_bool("minecraft:fall_damage");
    }
    if src.is(tag::IS_FIRE) {
        return !ctx.rule_bool("minecraft:fire_damage");
    }
    src.is(tag::IS_FREEZING) && !ctx.rule_bool("minecraft:freeze_damage")
}

/// vanilla ServerPlayer.hurtServer → Player.hurtServer → LivingEntity.hurtServer.
pub fn hurt_player(ctx: &mut Ctx, i: usize, src: &DamageSource, damage: f32) -> bool {
    if i >= ctx.players.len() || ctx.players[i].combat.busy {
        return false;
    }
    if is_invulnerable_to(ctx, i, src) {
        return false;
    }
    // ServerPlayer: PvP (game rule minecraft:pvp)
    if src.causing.as_ref().is_some_and(|c| c.is_player && c.id != ctx.players[i].entity_id) && !ctx.rule_bool("minecraft:pvp") {
        return false;
    }
    // Player.hurtServer
    if ctx.players[i].abilities.invulnerable && !src.is(tag::BYPASSES_INVULNERABILITY) {
        return false;
    }
    ctx.players[i].combat.living.no_action_time = 0;
    if ctx.players[i].health <= 0.0 {
        return false;
    }
    let mut damage = damage;
    if src.scales_with_difficulty() {
        match ctx.world.difficulty as i32 {
            0 => damage = 0.0,
            1 => damage = (damage / 2.0 + 1.0).min(damage),
            3 => damage = damage * 3.0 / 2.0,
            _ => {}
        }
    }
    if damage == 0.0 {
        return false;
    }
    // LivingEntity.hurtServer
    if src.is(tag::IS_FIRE) && ctx.players[i].combat.living.effects.has(effects::id::FIRE_RESISTANCE) {
        return false;
    }
    let damage = damage.max(0.0);
    let original = damage;
    let blocked_amount = apply_item_blocking(ctx, i, src, damage);
    let mut dmg = damage - blocked_amount;
    let blocked = blocked_amount > 0.0;
    if src.is(tag::DAMAGES_HELMET) && !super::equipment::player_item(&ctx.players[i], Slot::Head).is_empty() {
        super::equipment::hurt_player_equipment(ctx, i, src, dmg, &[Slot::Head]);
        dmg *= 0.75;
    }
    if !dmg.is_finite() {
        dmg = f32::MAX;
    }
    let mut took_full = true;
    {
        let st = &mut ctx.players[i].combat.living;
        if st.damage_cooldown_time as f32 > 10.0 && !src.is(tag::BYPASSES_COOLDOWN) {
            if dmg <= st.last_hurt {
                return false;
            }
            let d = dmg - st.last_hurt;
            actually_hurt(ctx, i, src, d);
            ctx.players[i].combat.living.last_hurt = dmg;
            took_full = false;
        } else {
            st.last_hurt = dmg;
            st.damage_cooldown_time = 20;
            actually_hurt(ctx, i, src, dmg);
            let st = &mut ctx.players[i].combat.living;
            st.hurt_duration = 10;
            st.hurt_time = 10;
        }
    }
    let tick_count = ctx.players[i].combat.tick_count;
    if let Some(c) = &src.causing
        && c.is_living
        && !src.is(tag::NO_ANGER)
    {
        ctx.players[i].combat.living.set_last_hurt_by_mob(Some((c.id, c.uuid)), tick_count);
    }
    if let Some(c) = &src.causing
        && c.is_player
    {
        let st = &mut ctx.players[i].combat.living;
        st.last_hurt_by_player = Some(c.uuid);
        st.last_hurt_by_player_memory_time = living::PLAYER_HURT_EXPERIENCE_TIME;
    }
    if took_full {
        if blocked {
            if let Some((_, b)) = blocking_item(&ctx.players[i])
                && let Some(s) = b.block_sound.clone()
            {
                let pitch = 0.8 + ctx.level.random.next_float() * 0.4;
                let pos = ctx.players[i].pos;
                ctx.play_sound(None, pos, &s, crate::game::ctx::sound_source::PLAYERS, 1.0, pitch);
            }
        } else if src.ty.id >= 0 {
            let eid = ctx.players[i].entity_id;
            broadcast_and_send(ctx, i, &packets::damage_event(eid, src));
        }
        let mark_hurt = !src.is(tag::NO_IMPACT) && (!blocked || dmg > 0.0);
        let fully_blocked = blocked && dmg <= 0.0;
        if !src.is(tag::NO_KNOCKBACK) && !fully_blocked {
            // vanilla dealDefaultKnockback
            let (xd, zd) = src.knockback_dir(ctx.players[i].pos);
            knockback(ctx, i, 0.4000000059604645, xd, zd);
            if !blocked {
                // vanilla ServerPlayer.indicateDamage
                let p = &mut ctx.players[i];
                p.combat.living.hurt_dir = (crate::physics::mth_atan2(zd, xd) * 57.2957763671875 - p.y_rot as f64) as f32;
                let pkt = packets::HurtAnimation { id: p.entity_id, yaw: p.combat.living.hurt_dir };
                p.send(&pkt);
            }
        }
        if mark_hurt {
            // vanilla markHurt: the motion goes out with the next tracking pass
            ctx.players[i].combat.sync_velocity = true;
        }
    }
    if ctx.players[i].health <= 0.0 {
        if !check_totem(ctx, i, src) {
            if took_full {
                play_player_sound(ctx, i, "minecraft:entity.player.death", 1.0);
            }
            die(ctx, i, src);
        }
    } else if took_full {
        let s = player_hurt_sound(src);
        play_player_sound(ctx, i, s, 1.0);
    }
    let success = !blocked || dmg > 0.0;
    if success {
        let gt = ctx.game_time();
        let st = &mut ctx.players[i].combat.living;
        st.last_damage_source = Some(src.clone());
        st.last_damage_stamp = gt;
    }
    let _ = original;
    success
}

/// vanilla Player.getHurtSound (damage-type `effects`: drowning/burning/freezing/poking/thorns)
pub fn player_hurt_sound(src: &DamageSource) -> &'static str {
    match src.ty.effects.as_str() {
        "thorns" => "minecraft:enchant.thorns.hit",
        "drowning" => "minecraft:entity.player.hurt_drown",
        "burning" => "minecraft:entity.player.hurt_on_fire",
        "poking" => "minecraft:entity.player.hurt_sweet_berry_bush",
        "freezing" => "minecraft:entity.player.hurt_freeze",
        _ => "minecraft:entity.player.hurt",
    }
}

fn play_player_sound(ctx: &mut Ctx, i: usize, sound: &str, volume: f32) {
    // vanilla Player.playSound → level.playSound(player, …) excludes the player itself?
    // No: LivingEntity.makeSound → Entity.playSound → level.playSound(null, …): everyone
    let pos = ctx.players[i].pos;
    // vanilla Player.getVoicePitch = 1.0
    ctx.play_sound(None, pos, sound, crate::game::ctx::sound_source::PLAYERS, volume, 1.0);
}

/// vanilla Player.actuallyHurt
fn actually_hurt(ctx: &mut Ctx, i: usize, src: &DamageSource, dmg: f32) {
    if is_invulnerable_to(ctx, i, src) {
        return;
    }
    if !src.is(tag::BYPASSES_ARMOR) {
        super::equipment::hurt_player_equipment(ctx, i, src, dmg, &[Slot::Feet, Slot::Legs, Slot::Chest, Slot::Head]);
    }
    let armor_items: Vec<_> =
        [Slot::Feet, Slot::Legs, Slot::Chest, Slot::Head].iter().map(|s| super::equipment::player_item(&ctx.players[i], *s)).collect();
    let after_armor = living::armor_absorb(&ctx.players[i].combat.living, src, dmg);
    let prot = super::enchant::damage_protection_player(ctx, &armor_items, src);
    let dmg2 = living::magic_absorb(&ctx.players[i].combat.living, src, after_armor, prot);
    let p = &mut ctx.players[i];
    let dmg3 = (dmg2 - p.combat.living.absorption).max(0.0);
    let a = p.combat.living.absorption - (dmg2 - dmg3);
    p.combat.living.set_absorption(a);
    if dmg3 == 0.0 {
        return;
    }
    super::food::cause_food_exhaustion(p, src.food_exhaustion());
    let fall_location = player_fall_location(ctx, i);
    let p = &mut ctx.players[i];
    let fd = p.combat.fall_distance as f32;
    let tc = p.combat.tick_count;
    let alive = p.health > 0.0;
    let change = p.combat.living.combat.record_damage(
        tc,
        alive,
        CombatEntry { source: src.clone(), damage: dmg3, fall_location, fall_distance: fd },
    );
    send_combat_change(p, change);
    let h = p.health - dmg3;
    set_health(p, h);
}

fn player_fall_location(ctx: &Ctx, i: usize) -> Option<&'static str> {
    let st = &ctx.players[i].combat.living;
    if let Some(p) = st.last_climbable_pos {
        return Some(crate::entity::damage::fall_location_for_block(ctx.block_state(p)));
    }
    if st.in_water() {
        return Some("water");
    }
    None
}

fn send_combat_change(p: &Player, change: CombatChange) {
    match change {
        CombatChange::Entered => p.send(&packets::PlayerCombatEnter {}),
        CombatChange::Left => {
            let d = p.combat.living.combat.combat_duration(p.combat.tick_count);
            p.send(&packets::PlayerCombatEnd { duration: d });
        }
        CombatChange::None => {}
    }
}

/// vanilla LivingEntity.knockback on a player: the server-side delta + velocity sync.
pub fn knockback(ctx: &mut Ctx, i: usize, power: f64, xd: f64, zd: f64) {
    let p = &mut ctx.players[i];
    let (delta, on_ground) = (p.combat.delta, p.on_ground);
    if let Some(d) = living::knockback(&mut p.combat.living, delta, on_ground, power, xd, zd) {
        p.combat.delta = d;
    }
}

/// vanilla hurtMarked → ClientboundSetEntityMotionPacket to the player and its trackers.
pub fn send_motion(ctx: &Ctx, i: usize) {
    let p = &ctx.players[i];
    let pkt = play::SetEntityMotion { id: p.entity_id, movement: p.combat.delta };
    broadcast_and_send(ctx, i, &pkt);
}

/// The item a player is blocking with (vanilla getItemBlockingWith): the used item when its
/// `blocks_attacks` delay has passed.
pub fn blocking_item(p: &Player) -> Option<(bool, super::items::BlocksAttacks)> {
    let (main, ticks) = p.combat.using_item?;
    let s = p.item_in_hand(main);
    let b = super::items::blocks_attacks(s)?;
    // vanilla isBlocking: getTicksUsingItem() >= blockDelayTicks
    if ticks >= b.block_delay_ticks() { Some((main, b)) } else { None }
}

/// vanilla LivingEntity.applyItemBlocking for a player (shields).
fn apply_item_blocking(ctx: &mut Ctx, i: usize, src: &DamageSource, damage: f32) -> f32 {
    if damage <= 0.0 {
        return 0.0;
    }
    let Some((main, b)) = blocking_item(&ctx.players[i]) else { return 0.0 };
    if b.bypassed(src) {
        return 0.0;
    }
    // vanilla: piercing arrows are never blocked
    if src.direct.as_ref().and_then(|d| d.projectile).is_some_and(|pr| pr.is_arrow && pr.pierce_level > 0) {
        return 0.0;
    }
    let p = &ctx.players[i];
    let angle = match src.source_position() {
        Some(sp) => {
            // vanilla calculateViewVector(0, yHeadRot) · normalized horizontal vector to source
            let yr = p.y_rot;
            let f = yr * 0.017453292;
            let view = Vec3::new(-crate::physics::mth_sin(f as f64) as f64, 0.0, crate::physics::mth_cos(f as f64) as f64);
            let to = crate::physics::vec::normalize(Vec3::new(sp.x - p.pos.x, 0.0, sp.z - p.pos.z));
            (to.x * view.x + to.y * view.y + to.z * view.z).acos()
        }
        None => 3.1415927410125732,
    };
    let blocked = b.resolve_blocked_damage(src, damage, angle);
    // vanilla hurtBlockingItem: item damage
    let item_damage = b.item_damage_for(blocked);
    if item_damage > 0 {
        let infinite = ctx.players[i].has_infinite_materials();
        let idx = if main { ctx.players[i].selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
        let p = &mut ctx.players[i];
        let mut stack = std::mem::take(&mut p.inventory[idx]);
        let mut rng = std::mem::replace(&mut p.random, mc_worldgen::random::LegacyRandom::new(0));
        let broke = super::equipment::hurt_and_break(&mut stack, item_damage, infinite, &mut rng);
        p.random = rng;
        p.inventory[idx] = stack;
        if broke {
            p.combat.using_item = None;
            let ev = super::equipment::break_event(if main { Slot::MainHand } else { Slot::OffHand });
            let eid = p.entity_id;
            broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: ev });
        }
    }
    // vanilla blockUsingItem: the melee attacker is knocked back (and may disable the shield)
    if blocked > 0.0 && !src.is(tag::IS_PROJECTILE) && src.direct.as_ref().is_some_and(|d| d.is_living) {
        let direct = src.direct.clone().expect("checked");
        let fully = blocked >= damage;
        super::attack::blocked_by_item(ctx, &direct, i, src, damage, fully);
    }
    blocked
}

/// vanilla Player.blockUsingItem's disable part: `secondsToDisableBlocking` of the attacker.
pub fn disable_blocking(ctx: &mut Ctx, i: usize, seconds: f32) {
    let Some((main, b)) = blocking_item(&ctx.players[i]) else { return };
    let ticks = b.disable_ticks(seconds);
    if ticks <= 0 {
        return;
    }
    let item = ctx.players[i].item_in_hand(main).item;
    let now = ctx.tick;
    let p = &mut ctx.players[i];
    p.combat.cooldowns.retain(|(it, _, _)| *it != item);
    p.combat.cooldowns.push((item, now, now + ticks as u64));
    p.combat.using_item = None;
    send_cooldown(p, item, ticks);
    if let Some(s) = b.disabled_sound {
        let pitch = 0.8 + ctx.level.random.next_float() * 0.4;
        let pos = ctx.players[i].pos;
        ctx.play_sound(None, pos, &s, crate::game::ctx::sound_source::PLAYERS, 0.8, pitch);
    }
    let eid = ctx.players[i].entity_id;
    broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 30 });
}

/// vanilla ClientboundCooldownPacket (item cooldown group = the item id)
fn send_cooldown(p: &Player, item: i32, ticks: i32) {
    let Some(name) = mc_data::registries::ITEM.name_of(item as u32) else { return };
    let mut w = Vec::new();
    use mc_protocol::WriteExt;
    w.put_varint(mc_data::packets::play::clientbound::COOLDOWN);
    w.put_str(name);
    w.put_varint(ticks);
    p.out.send_payload(w);
}

/// vanilla checkTotemDeathProtection for a player
fn check_totem(ctx: &mut Ctx, i: usize, src: &DamageSource) -> bool {
    if src.is(tag::BYPASSES_INVULNERABILITY) {
        return false;
    }
    for main in [true, false] {
        let idx = if main { ctx.players[i].selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
        let Some(fx) = super::items::death_protection(&ctx.players[i].inventory[idx]) else { continue };
        let p = &mut ctx.players[i];
        p.inventory[idx].shrink(1);
        set_health(p, 1.0);
        let removed = super::totem::apply(&mut p.combat.living, kind(), &fx);
        for id in removed {
            p.send(&packets::RemoveMobEffect { entity_id: p.entity_id, effect: id as i32 });
        }
        resend_effects(p);
        let eid = p.entity_id;
        broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 35 });
        crate::game::inventory::send_slot(&mut ctx.players[i], idx);
        return true;
    }
    false
}

/// Send every active effect again (after bulk changes).
pub fn resend_effects(p: &Player) {
    for e in &p.combat.living.effects.list {
        p.send(&packets::update_mob_effect(p.entity_id, e, false));
    }
}

/// vanilla ServerPlayer.die
pub fn die(ctx: &mut Ctx, i: usize, src: &DamageSource) {
    let show = ctx.rule_bool("minecraft:show_death_messages");
    let victim = super::player_display_name(&ctx.players[i]);
    let credit = kill_credit_name(ctx, i);
    let msg = ctx.players[i].combat.living.combat.death_message(victim, credit.as_ref());
    let eid = ctx.players[i].entity_id;
    if show {
        ctx.players[i].send(&packets::PlayerCombatKill { player_id: eid, message: msg.clone() });
        tracing::info!("{}", msg.to_plain());
        let pkt = play::SystemChat { content: msg, overlay: false };
        for o in ctx.players.iter() {
            o.send(&pkt);
        }
    } else {
        ctx.players[i].send(&packets::PlayerCombatKill { player_id: eid, message: Component::text("") });
    }
    if !ctx.players[i].is_spectator() {
        drop_all_death_loot(ctx, i, src);
    }
    broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 3 });
    let p = &mut ctx.players[i];
    p.combat.remaining_fire_ticks = p.combat.remaining_fire_ticks.min(0);
    p.combat.ticks_frozen = 0;
    let tc = p.combat.tick_count;
    let change = p.combat.living.combat.recheck_status(tc, false);
    send_combat_change(p, change);
    let bp = BlockPos::new(floor(p.pos.x), floor(p.pos.y), floor(p.pos.z));
    let dim = ctx.level.name.clone();
    ctx.players[i].combat.last_death = Some((dim, bp));
    ctx.players[i].entity_data_dirty = true;
}

fn kill_credit_name(ctx: &Ctx, i: usize) -> Option<Component> {
    let st = &ctx.players[i].combat.living;
    if let Some(u) = st.last_hurt_by_player
        && let Some(p) = ctx.players.iter().find(|p| p.profile.id == u)
    {
        return Some(super::player_display_name(p));
    }
    if let Some((id, _)) = st.last_hurt_by_mob
        && let Some(h) = ctx.level.entities.handle_of_id(id)
        && let Some(e) = ctx.level.entities.get(h)
    {
        return Some(super::display_name_of(&e.base));
    }
    None
}

/// vanilla dropAllDeathLoot for a player: (loot: none for players) equipment = inventory
/// (keepInventory), experience (Player.getBaseExperienceReward).
fn drop_all_death_loot(ctx: &mut Ctx, i: usize, _src: &DamageSource) {
    let keep = ctx.rule_bool("minecraft:keep_inventory");
    if !keep {
        // vanilla Inventory.dropAll: the 36 main slots (hotbar first), then equipment
        let order: Vec<usize> = (0..9)
            .map(|s| crate::game::player::HOTBAR_START + s)
            .chain(9..36)
            .chain([crate::game::player::OFFHAND_SLOT, 8, 7, 6, 5])
            .collect();
        for idx in order {
            let stack = std::mem::take(&mut ctx.players[i].inventory[idx]);
            if !stack.is_empty() {
                crate::entity::types::item::drop_from_player(ctx, i, stack, true, false);
            }
        }
        // the 2x2 crafting grid is returned by the inventory menu on respawn/close (vanilla:
        // removed() of the old player's inventory menu)
        crate::game::inventory::send_all(&mut ctx.players[i]);
    }
    // vanilla dropExperience: isAlwaysExperienceDropper → reward = min(level * 7, 100)
    let p = &ctx.players[i];
    let reward = if keep || p.is_spectator() { 0 } else { (p.experience_level.saturating_mul(7)).min(100) };
    if reward > 0 {
        let pos = p.pos;
        crate::entity::types::experience_orb::award(ctx, pos, reward);
    }
}

// ---- effects ---------------------------------------------------------------------------------

/// vanilla LivingEntity.addEffect for a player (+ ServerPlayer packets). Returns changed.
pub fn add_effect(p: &mut Player, e: EffectInstance) -> bool {
    let id = e.effect;
    let (changed, added) = p.combat.living.add_effect(kind(), e);
    if changed && let Some(inst) = p.combat.living.effects.get(id) {
        p.send(&packets::update_mob_effect(p.entity_id, inst, added));
    }
    clamp_health(p);
    p.entity_data_dirty = true;
    changed
}

/// vanilla removeEffect for a player
pub fn remove_effect(p: &mut Player, id: u8) -> bool {
    if p.combat.living.remove_effect(id) {
        p.send(&packets::RemoveMobEffect { entity_id: p.entity_id, effect: id as i32 });
        clamp_health(p);
        p.entity_data_dirty = true;
        return true;
    }
    false
}

/// vanilla removeAllEffects for a player: the number removed
pub fn remove_all_effects(p: &mut Player) -> usize {
    let removed = p.combat.living.remove_all_effects();
    for id in &removed {
        p.send(&packets::RemoveMobEffect { entity_id: p.entity_id, effect: *id as i32 });
    }
    clamp_health(p);
    p.entity_data_dirty = true;
    removed.len()
}

fn clamp_health(p: &mut Player) {
    if p.combat.living.take_health_clamp() {
        let max = p.combat.living.max_health();
        if p.health > max {
            p.health = max;
        }
    }
}

// ---- ticking --------------------------------------------------------------------------------

/// vanilla ServerPlayer.tick (level phase): damage cooldown + creative interaction ranges.
pub fn server_tick(ctx: &mut Ctx, i: usize) {
    let p = &mut ctx.players[i];
    if p.combat.living.damage_cooldown_time > 0 {
        p.combat.living.damage_cooldown_time -= 1;
    }
    // vanilla updatePlayerAttributes
    let creative = p.is_creative();
    for (a, id, amount) in [
        (attr::BLOCK_INTERACTION_RANGE, "minecraft:creative_mode_block_range", 0.5),
        (attr::ENTITY_INTERACTION_RANGE, "minecraft:creative_mode_entity_range", 2.0),
    ] {
        let has = p.combat.living.attributes.has_modifier(a, id);
        if creative && !has {
            p.combat
                .living
                .attributes
                .add_or_update_transient(a, crate::entity::attributes::Modifier::new(id, amount, crate::entity::attributes::Op::AddValue));
        } else if !creative && has {
            p.combat.living.attributes.remove_modifier(a, id);
        }
    }
}

/// vanilla ServerPlayer.doTick → Player.tick → LivingEntity.tick/baseTick/aiStep for the
/// server-side state of a player (movement itself is the client's).
pub fn living_tick(ctx: &mut Ctx, i: usize) {
    let dead = ctx.players[i].health <= 0.0;
    ctx.players[i].combat.tick_count = ctx.players[i].combat.tick_count.wrapping_add(1);
    // ---- Entity.baseTick
    if ctx.players[i].combat.boarding_cooldown > 0 {
        ctx.players[i].combat.boarding_cooldown -= 1;
    }
    crate::entity::portal::handle_player_portal(ctx, i);
    update_fluids(ctx, i);
    update_swimming(ctx, i);
    // vanilla aiStep → updateFallFlying (+ fallFlyTicks in LivingEntity.tick)
    update_fall_flying(ctx, i);
    // vanilla aiStep: autoSpinAttackTicks countdown (riptide)
    if ctx.players[i].combat.auto_spin_attack_ticks > 0 {
        let p = &mut ctx.players[i];
        p.combat.auto_spin_attack_ticks -= 1;
        if p.combat.auto_spin_attack_ticks == 0 || p.on_ground {
            p.combat.auto_spin_attack_ticks = 0;
            p.entity_data_dirty = true;
        }
    }
    {
        let fire_immune = false;
        let in_lava = player_in_lava(&ctx.players[i]);
        let c = &mut ctx.players[i].combat;
        if c.remaining_fire_ticks > 0 {
            if fire_immune {
                c.remaining_fire_ticks = 0;
            } else {
                if c.remaining_fire_ticks % 20 == 0 && !in_lava {
                    hurt_player(ctx, i, &DamageSource::of("minecraft:on_fire"), 1.0);
                }
                ctx.players[i].combat.remaining_fire_ticks -= 1;
            }
        }
    }
    if player_in_lava(&ctx.players[i]) {
        ctx.players[i].combat.fall_distance *= 0.5;
    }
    // vanilla checkBelowWorld → onBelowWorld (LivingEntity: hurt fellOutOfWorld 4)
    if ctx.players[i].pos.y < (ctx.level.dim.min_y - 64) as f64 {
        hurt_player(ctx, i, &DamageSource::of("minecraft:out_of_world"), 4.0);
    }
    ctx.players[i].combat.first_tick = false;
    // ---- LivingEntity.baseTick (alive part)
    if ctx.players[i].health > 0.0 && !ctx.players[i].is_spectator() {
        if player_in_wall(ctx, i) {
            hurt_player(ctx, i, &DamageSource::of("minecraft:in_wall"), 1.0);
        }
        breathe(ctx, i);
    }
    {
        let st = &mut ctx.players[i].combat.living;
        if st.hurt_time > 0 {
            st.hurt_time -= 1;
        }
        if st.last_hurt_by_player_memory_time > 0 {
            st.last_hurt_by_player_memory_time -= 1;
        } else {
            st.last_hurt_by_player = None;
        }
    }
    if dead {
        tick_death(ctx, i);
    }
    let tc = ctx.players[i].combat.tick_count;
    if let Some((id, _)) = ctx.players[i].combat.living.last_hurt_by_mob {
        let ts = ctx.players[i].combat.living.last_hurt_by_mob_timestamp;
        if !super::is_alive_id(ctx, id) || tc - ts > 100 {
            ctx.players[i].combat.living.set_last_hurt_by_mob(None, tc);
        }
    }
    tick_effects(ctx, i);
    // ---- LivingEntity.tick
    equipment_changes(ctx, i);
    if tc % 20 == 0 {
        let p = &mut ctx.players[i];
        let alive = p.health > 0.0;
        let change = p.combat.living.combat.recheck_status(tc, alive);
        send_combat_change(p, change);
    }
    // ---- aiStep (server player): delta decay, regeneration, flying fall reset
    {
        let p = &mut ctx.players[i];
        let d = p.combat.delta;
        let mut d = crate::physics::vec::scale(d, 0.98);
        if d.x * d.x + d.z * d.z < 9.0E-6 {
            d.x = 0.0;
            d.z = 0.0;
        }
        if d.y.abs() < 0.003 {
            d.y = 0.0;
        }
        p.combat.delta = d;
        if p.abilities.flying {
            p.combat.fall_distance = 0.0;
        }
        let speed = p.combat.living.attributes.value(attr::MOVEMENT_SPEED) as f32;
        p.combat.living.speed = speed;
    }
    super::food::tick_regeneration(ctx, i);
    player_block_effects(ctx, i);
    // ---- Player.tick after super.tick
    let p = &mut ctx.players[i];
    p.combat.attack_strength_ticker += 1;
    p.combat.item_swap_ticker += 1;
    let main = p.held_item().clone();
    if p.combat.last_item_in_main_hand != main {
        if !crate::item::same_item(&p.combat.last_item_in_main_hand, &main) {
            p.combat.attack_strength_ticker = 0;
            p.combat.item_swap_ticker = 0;
        }
        p.combat.last_item_in_main_hand = main;
    }
    let now = ctx.tick;
    p.combat.cooldowns.retain(|(_, _, end)| *end > now);
    // vanilla LivingEntity.tick: stuck arrows fall out one by one
    if p.combat.arrow_count > 0 {
        let c = &mut p.combat;
        if c.living.remove_arrow_time <= 0 {
            c.living.remove_arrow_time = 20 * (30 - c.arrow_count);
        }
        c.living.remove_arrow_time -= 1;
        if c.living.remove_arrow_time <= 0 {
            c.arrow_count -= 1;
        }
    }
    // agent C hook: vanilla updatingUsingItem (food, potions, shields, spyglass, ...); keeps
    // `using_item` elapsed ticks and drops it for shields that left the hand, like before
    crate::item::use_item::tick_using(ctx, i);
    let p = &mut ctx.players[i];
    clamp_health(p);
    refresh_entity_data(p);
}

/// vanilla ServerPlayer.doTick tail: FoodData.tick + SetHealth sync.
pub fn do_tick_end(ctx: &mut Ctx, i: usize) {
    let survival_like = !ctx.players[i].is_spectator();
    if survival_like || ctx.players[i].health > 0.0 {
        super::food::tick(ctx, i);
    }
    send_health_if_changed(&mut ctx.players[i]);
}

/// vanilla doTick's ClientboundSetHealthPacket rule.
pub fn send_health_if_changed(p: &mut Player) {
    let zero = p.saturation == 0.0;
    let c = &mut p.combat;
    if p.health != c.last_sent_health || c.last_sent_food != p.food || zero != c.last_food_saturation_zero {
        c.last_sent_health = p.health;
        c.last_sent_food = p.food;
        c.last_food_saturation_zero = zero;
        p.send(&play::SetHealth { health: p.health, food: p.food, saturation: p.saturation });
    }
}

/// vanilla tickDeath for a player: at 20 the poof event and removal from other clients.
fn tick_death(ctx: &mut Ctx, i: usize) {
    let p = &mut ctx.players[i];
    p.combat.living.death_time += 1;
    if p.combat.living.death_time >= 20 && !p.combat.removed_after_death {
        p.combat.removed_after_death = true;
        let eid = p.entity_id;
        broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 60 });
        // vanilla remove(KILLED): the player entity leaves its trackers (chunks stay: a dead
        // player's dropChunk sends nothing)
        for o in ctx.players.iter_mut() {
            if o.tracking.remove(&eid) {
                o.send(&play::RemoveEntities { ids: vec![eid] });
            }
        }
    }
}

fn tick_effects(ctx: &mut Ctx, i: usize) {
    if ctx.players[i].combat.living.effects.is_empty() {
        return;
    }
    let p = &mut ctx.players[i];
    let tc = p.combat.tick_count;
    let h = p.health;
    let actions = p.combat.living.tick_effects(tc, h, false);
    for a in actions {
        match a {
            EffectAction::Heal(v) => heal(ctx, i, v),
            EffectAction::Hurt(t, v) => {
                hurt_player(ctx, i, &DamageSource::of(t), v);
            }
            EffectAction::Exhaustion(v) => super::food::cause_food_exhaustion(&mut ctx.players[i], v),
            EffectAction::Eat(f, m) => super::food::eat(&mut ctx.players[i], f, m),
            EffectAction::Removed(id) => {
                let p = &ctx.players[i];
                p.send(&packets::RemoveMobEffect { entity_id: p.entity_id, effect: id as i32 });
            }
            EffectAction::Updated(id) => {
                let p = &ctx.players[i];
                if let Some(e) = p.combat.living.effects.get(id) {
                    p.send(&packets::update_mob_effect(p.entity_id, e, false));
                }
            }
        }
    }
    let p = &mut ctx.players[i];
    if p.combat.living.effects.dirty {
        p.entity_data_dirty = true;
    }
    clamp_health(p);
}

/// vanilla collectEquipmentChanges attribute part for a player (SetEquipment is sent by
/// `tick::detect_equipment_updates`).
fn equipment_changes(ctx: &mut Ctx, i: usize) {
    let p = &mut ctx.players[i];
    for slot in Slot::ALL {
        p.combat.living.equipment[slot as usize] = super::equipment::player_item(p, slot);
    }
    let changed = living::collect_equipment_changes(&mut p.combat.living);
    if !changed.is_empty() {
        clamp_health(p);
        if p.combat.living.attributes.to_sync != 0 {
            let pkt = packets::attributes_packet(p.entity_id, p.combat.living.attributes.take_to_sync().into_iter());
            broadcast_and_send(ctx, i, &pkt);
        }
    }
}

/// Flush dirty client-syncable attributes (vanilla sendDirtyEntityData's attribute part).
pub fn sync_attributes(ctx: &mut Ctx, i: usize) {
    let p = &mut ctx.players[i];
    if p.combat.living.attributes.to_sync == 0 {
        return;
    }
    let pkt = packets::attributes_packet(p.entity_id, p.combat.living.attributes.take_to_sync().into_iter());
    broadcast_and_send(ctx, i, &pkt);
}

/// vanilla `LivingEntity.canGlideUsing(stack, slot)`: a `glider` item worn in its equippable
/// slot that will not break with the next damage.
fn can_glide_using(s: &crate::item::ItemStack, slot: &str) -> bool {
    if s.is_empty() || !s.has_component("minecraft:glider") {
        return false;
    }
    let eq_slot = s
        .component("minecraft:equippable")
        .and_then(|t| t.as_compound().and_then(|c| c.get("slot")).and_then(|v| v.as_str().map(str::to_owned)));
    // ItemStack.nextDamageWillBreak: damageable and damage >= max - 1
    let breaks = s.is_damageable_item() && s.damage_value() >= s.max_damage() - 1;
    eq_slot.as_deref() == Some(slot) && !breaks
}

/// The equipment slots (name, storage index) of a player, vanilla `EquipmentSlot.VALUES` order.
fn player_slots(p: &Player) -> [(&'static str, usize); 6] {
    [
        ("mainhand", p.selected_storage_slot()),
        ("offhand", crate::game::player::OFFHAND_SLOT),
        ("feet", 8),
        ("legs", 7),
        ("chest", 6),
        ("head", 5),
    ]
}

/// vanilla `Player.canGlide` (not flying) → `LivingEntity.canGlide`
pub fn player_can_glide(p: &Player) -> bool {
    if p.abilities.flying
        || p.on_ground
        || p.combat.vehicle.is_some()
        || p.combat.living.effects.has(crate::entity::effects::id::LEVITATION)
    {
        return false;
    }
    player_slots(p).iter().any(|(slot, idx)| can_glide_using(&p.inventory[*idx], slot))
}

/// vanilla `Player.tryToStartFallFlying` (`ServerboundPlayerCommandPacket.START_FALL_FLYING`;
/// the client is told to stop when it fails: `stopFallFlying`).
pub fn try_start_fall_flying(p: &mut Player) -> bool {
    let in_liquid = p.combat.living.was_touching_water || player_in_lava(p);
    if !p.combat.fall_flying && player_can_glide(p) && !in_liquid {
        p.combat.fall_flying = true;
        p.entity_data_dirty = true;
        return true;
    }
    false
}

/// vanilla `LivingEntity.updateFallFlying` (+ `fallFlyTicks`): stop when the player cannot
/// glide any more, damage a glider every 20 ticks of flight.
pub fn update_fall_flying(ctx: &mut Ctx, i: usize) {
    let p = &mut ctx.players[i];
    if !p.combat.fall_flying {
        p.combat.fall_fly_ticks = 0;
        return;
    }
    if !player_can_glide(p) {
        p.combat.fall_flying = false;
        p.combat.fall_fly_ticks = 0;
        p.entity_data_dirty = true;
        return;
    }
    let check = p.combat.fall_fly_ticks + 1;
    if check % 10 == 0 && (check / 10) % 2 == 0 {
        let slots: Vec<(&'static str, usize)> =
            player_slots(p).into_iter().filter(|(s, idx)| can_glide_using(&p.inventory[*idx], s)).collect();
        if !slots.is_empty() {
            let pick = slots[p.combat.living.random.next_int_bound(slots.len() as i32) as usize];
            let main = pick.1 == p.selected_storage_slot();
            if pick.0 == "mainhand" || pick.0 == "offhand" {
                super::items::hurt_held_item(ctx, i, main, 1);
            } else {
                super::items::hurt_player_slot(ctx, i, pick.1, 1);
            }
        }
    }
    ctx.players[i].combat.fall_fly_ticks += 1;
}

/// vanilla isInLava for a player
pub fn player_in_lava(p: &Player) -> bool {
    !p.combat.first_tick && p.combat.living.in_lava_raw()
}

/// vanilla updateFluidInteraction for a player (heights and eyes; currents are applied by the
/// client).
fn update_fluids(ctx: &mut Ctx, i: usize) {
    let p = &ctx.players[i];
    let bb = p.bounding_box();
    let eye = (floor(p.pos.x), p.eye_pos().y, floor(p.pos.z));
    let eye_in_water = p.combat.living.fluid.eye_in(living::fluid::Fluid::Water);
    let p = &mut ctx.players[i];
    p.combat.living.was_eye_in_water = eye_in_water;
    p.combat.living.fluid.update(&*ctx.level, &bb, eye, true);
    let in_water = p.combat.living.fluid.in_fluid(living::fluid::Fluid::Water);
    p.combat.living.was_touching_water = in_water;
    if in_water {
        p.combat.fall_distance = 0.0;
    }
}

/// vanilla Entity.isInWall for a player (eye box, width 0.6 * 0.8)
fn player_in_wall(ctx: &Ctx, i: usize) -> bool {
    let p = &ctx.players[i];
    if p.is_spectator() {
        return false;
    }
    let w = (0.6f32 * 0.8) as f64;
    let eye = p.eye_pos();
    let b = crate::physics::Aabb::new(eye.x - w / 2.0, eye.y - 0.5e-6, eye.z - w / 2.0, eye.x + w / 2.0, eye.y + 0.5e-6, eye.z + w / 2.0);
    for x in floor(b.min[0])..=floor(b.max[0]) {
        for y in floor(b.min[1])..=floor(b.max[1]) {
            for z in floor(b.min[2])..=floor(b.max[2]) {
                let pos = BlockPos::new(x, y, z);
                let s = ctx.block_state(pos);
                if s.is_air() || !s.physical().suffocating {
                    continue;
                }
                if crate::block::collision_shape(s, pos, &Default::default()).intersects(&b) {
                    return true;
                }
            }
        }
    }
    false
}

/// vanilla LivingEntity.baseTick air supply / drowning for a player.
fn breathe(ctx: &mut Ctx, i: usize) {
    let p = &ctx.players[i];
    let eye_block = BlockPos::new(floor(p.pos.x), floor(p.eye_pos().y), floor(p.pos.z));
    let eye_in_water = p.combat.living.fluid.eye_in(living::fluid::Fluid::Water);
    let bubble = ctx.block_state(eye_block).block().name() == "minecraft:bubble_column";
    let p = &mut ctx.players[i];
    if eye_in_water && !bubble {
        let can_drown = !(effects::has_water_breathing(&p.combat.living.effects) || p.abilities.invulnerable);
        if can_drown {
            let air = living::decrease_air(&mut p.combat.living, p.combat.air_supply);
            p.combat.air_supply = air;
            if air <= -20 {
                p.combat.air_supply = 0;
                let eid = p.entity_id;
                broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 67 });
                hurt_player(ctx, i, &DamageSource::of("minecraft:drown"), 2.0);
            }
        } else if p.combat.air_supply < living::MAX_AIR && effects::should_effects_refill_air(&p.combat.living.effects) {
            p.combat.air_supply = living::increase_air(p.combat.air_supply);
        }
    } else if p.combat.air_supply < living::MAX_AIR {
        p.combat.air_supply = living::increase_air(p.combat.air_supply);
    }
}

/// vanilla applyEffectsFromBlocks for a player (server side): fluids along the player's box
/// (lava ignites and hurts, water extinguishes) and block `entity_inside`/`step_on` hooks.
fn player_block_effects(ctx: &mut Ctx, i: usize) {
    let p = &ctx.players[i];
    if p.is_spectator() || p.health <= 0.0 {
        return;
    }
    let bb = p.bounding_box().deflate(9.999999747378752E-6);
    let mut lava = false;
    let mut water = false;
    let mut fires: Vec<f32> = Vec::new();
    for x in floor(bb.min[0])..=floor(bb.max[0]) {
        for y in floor(bb.min[1])..=floor(bb.max[1]) {
            for z in floor(bb.min[2])..=floor(bb.max[2]) {
                let pos = BlockPos::new(x, y, z);
                let s = ctx.block_state(pos);
                if s.is_air() {
                    continue;
                }
                if crate::entity::living::travel::inside_shape_intersects(s, pos, &bb) {
                    if let Some(d) = crate::block::behaviours::fire::fire_damage(s) {
                        fires.push(d);
                    }
                    crate::block::behaviour(s.block()).entity_inside(s, ctx, pos, crate::block::EntityRef::Player(i));
                }
                if !s.fluid().is_empty() {
                    let top = y as f64 + living::fluid::height(&*ctx.level, pos, s) as f64;
                    if bb.min[1] < top {
                        match living::fluid::fluid_of(s) {
                            Some(living::fluid::Fluid::Lava) => lava = true,
                            Some(living::fluid::Fluid::Water) => water = true,
                            None => {}
                        }
                    }
                }
            }
        }
    }
    if i >= ctx.players.len() {
        return;
    }
    if ctx.players[i].on_ground {
        let p = &ctx.players[i];
        let below = BlockPos::new(floor(p.pos.x), floor(p.pos.y - 0.2), floor(p.pos.z));
        let s = ctx.block_state(below);
        crate::block::behaviour(s.block()).step_on(ctx, below, s, crate::block::EntityRef::Player(i));
    }
    let was_on_fire = ctx.players[i].combat.remaining_fire_ticks > 0;
    let prev_fire = ctx.players[i].combat.remaining_fire_ticks;
    // BaseFireBlock.entityInside: CLEAR_FREEZE, FIRE_IGNITE, then inFire damage per fire block
    if !fires.is_empty() {
        ctx.players[i].combat.ticks_frozen = 0;
        let r = ctx.players[i].combat.remaining_fire_ticks;
        ctx.players[i].combat.remaining_fire_ticks = crate::block::behaviours::fire::fire_ignite(r, false, true, ctx);
        for d in fires {
            if i >= ctx.players.len() || ctx.players[i].health <= 0.0 {
                break;
            }
            hurt_player(ctx, i, &DamageSource::of("minecraft:in_fire"), d);
        }
        if i >= ctx.players.len() {
            return;
        }
    }
    if lava {
        ctx.players[i].combat.ticks_frozen = 0;
        // vanilla lavaIgnite: igniteForSeconds(15)
        let c = &mut ctx.players[i].combat;
        if c.remaining_fire_ticks < 300 {
            c.remaining_fire_ticks = 300;
        }
        if hurt_player(ctx, i, &DamageSource::of("minecraft:lava"), 4.0) {
            let pitch = 2.0 + ctx.players[i].random.next_float() * 0.4;
            let pos = ctx.players[i].pos;
            ctx.play_sound(None, pos, "minecraft:entity.generic.burn", crate::game::ctx::sound_source::PLAYERS, 0.4, pitch);
        }
    }
    if i >= ctx.players.len() {
        return;
    }
    if water {
        let c = &mut ctx.players[i].combat;
        c.remaining_fire_ticks = c.remaining_fire_ticks.min(0);
    }
    if was_on_fire && ctx.players[i].combat.remaining_fire_ticks <= 0 {
        let pos = ctx.players[i].pos;
        let pitch = 1.6 + (ctx.players[i].random.next_float() - ctx.players[i].random.next_float()) * 0.4;
        ctx.play_sound(None, pos, "minecraft:entity.generic.extinguish_fire", crate::game::ctx::sound_source::PLAYERS, 0.7, pitch);
    }
    // vanilla: !isOnFire() && !wasIgnitedThisTick → setRemainingFireTicks(-getFireImmuneTicks())
    // (Player.getFireImmuneTicks = 20)
    let c = &mut ctx.players[i].combat;
    let ignited = c.remaining_fire_ticks > prev_fire;
    if c.remaining_fire_ticks <= 0 && !ignited {
        c.remaining_fire_ticks = -20;
    }
}

// ---- fall damage ------------------------------------------------------------------------------

/// vanilla Entity.doCheckFallDamage → LivingEntity.checkFallDamage → Entity.checkFallDamage for a
/// player's reported move (`ya` = the client's y delta).
pub fn check_fall_damage(ctx: &mut Ctx, i: usize, ya: f64, on_ground: bool) {
    let p = &ctx.players[i];
    if p.is_spectator() {
        ctx.players[i].combat.fall_distance = 0.0;
        return;
    }
    let pos = player_on_pos(ctx, i, 0.2);
    let state = ctx.block_state(pos);
    if !ctx.players[i].combat.living.in_water() {
        update_fluids(ctx, i);
    }
    let in_water = ctx.players[i].combat.living.in_water();
    if on_ground && ctx.players[i].combat.fall_distance > 0.0 {
        let st = &ctx.players[i].combat.living;
        let power = (floor(ctx.players[i].combat.fall_distance + 1.0E-6 - st.attributes.value(attr::SAFE_FALL_DISTANCE)) as f64).max(0.0);
        if power > 0.0 && !state.is_air() {
            let p = &ctx.players[i];
            let scale = (0.20000000298023224 + power / 15.0).min(2.5);
            let count = (150.0 * scale) as i32;
            super::packets::send_block_particles(ctx, state, p.pos, count, 0.15000000596046448);
        }
    }
    let c = &mut ctx.players[i].combat;
    if !in_water && ya < 0.0 {
        c.fall_distance -= ya as f32 as f64;
    }
    if on_ground {
        if c.fall_distance > 0.0 {
            let fd = c.fall_distance;
            crate::block::behaviour(state.block()).fall_on(ctx, state, pos, crate::block::EntityRef::Player(i), fd);
        }
        if i < ctx.players.len() {
            ctx.players[i].combat.fall_distance = 0.0;
            ctx.players[i].combat.living.last_climbable_pos = None;
        }
    }
}

/// vanilla Player.causeFallDamage → LivingEntity.causeFallDamage for a player.
pub fn cause_fall_damage(ctx: &mut Ctx, i: usize, fall_distance: f64, multiplier: f32, src: &DamageSource) -> bool {
    if ctx.players[i].abilities.may_fly {
        return false;
    }
    let effective = match ctx.players[i].combat.living.impulse_impact_pos {
        Some(pp) => {
            let eff = fall_distance.min(pp.y - ctx.players[i].pos.y);
            let st = &mut ctx.players[i].combat.living;
            if eff <= 0.0 || st.impulse_grace == 0 {
                st.impulse_impact_pos = None;
                if eff <= 0.0 {
                    st.impulse_grace = 0;
                }
            }
            eff
        }
        None => fall_distance,
    };
    let dmg = living::fall_damage(&ctx.players[i].combat.living, kind(), effective, multiplier);
    if dmg > 0 {
        let st = &mut ctx.players[i].combat.living;
        st.impulse_grace = 0;
        st.impulse_impact_pos = None;
        let s = if dmg > 4 { "minecraft:entity.player.big_fall" } else { "minecraft:entity.player.small_fall" };
        play_player_sound(ctx, i, s, 1.0);
        // vanilla playBlockFallSound
        let p = &ctx.players[i];
        let bp = BlockPos::new(floor(p.pos.x), floor(p.pos.y - 0.20000000298023224), floor(p.pos.z));
        let bs = ctx.block_state(bp);
        if !bs.is_air()
            && let Some((sound, vol, pitch)) = crate::entity::living::tick::block_fall_sound(bs)
        {
            let pos = p.pos;
            ctx.play_sound(None, pos, &sound, crate::game::ctx::sound_source::PLAYERS, vol * 0.5, pitch * 0.75);
        }
        hurt_player(ctx, i, src, dmg as f32);
        return true;
    }
    false
}

// ---- respawn ----------------------------------------------------------------------------------

/// vanilla ServerGamePacketListenerImpl.handleClientCommand(PERFORM_RESPAWN)
pub fn handle_client_command(g: &mut Game, i: usize, action: i32) {
    g.players[i].last_action = std::time::Instant::now();
    match action {
        0 => {
            if g.players[i].health <= 0.0 {
                respawn(g, i);
                if g.world.hardcore {
                    let _ = crate::game::commands::set_game_mode(g, i, crate::config::properties::GameMode::Spectator);
                }
            }
        }
        1 => tracing::debug!("unimplemented: statistics request (agent C: stats)"),
        2 => tracing::debug!("unimplemented: game rule values request"),
        _ => {}
    }
}

/// vanilla findRespawnPositionAndUseSpawnBlock: (level, pos, yaw, pitch, missing block)
fn respawn_position(g: &Game, i: usize) -> (usize, Vec3, f32, f32, bool) {
    // vanilla TeleportTransition.missingRespawnBlock → adjustSpawnLocation → PlayerSpawnFinder
    // (QA-3, qa agent: a random safe column within respawn_radius, not the spawn block)
    let default = (0usize, g.find_world_spawn(g.players[i].entity_id as u64), g.world.spawn_yaw, g.world.spawn_pitch);
    let Some(cfg) = g.players[i].combat.respawn.clone() else {
        return (default.0, default.1, default.2, default.3, false);
    };
    let Some(li) = g.level_index(&cfg.dimension) else {
        return (default.0, default.1, default.2, default.3, false);
    };
    let l = &g.levels[li];
    let at = |p: BlockPos| l.get_block(p.x, p.y, p.z).unwrap_or(mc_data::BlockState::AIR);
    let state = at(cfg.pos);
    let name = state.block().name();
    // vanilla Block.isPossibleToRespawnInThis: !solid && !liquid
    let free = |s: mc_data::BlockState| !s.physical().solid && s.fluid().is_empty();
    if name.ends_with("_bed") || name == "minecraft:respawn_anchor" {
        // beds/anchors (agent B's blocks): stand-up search not ported — treat like a forced point
        tracing::debug!("unimplemented: bed/respawn anchor stand-up position; using the block position");
    } else if !cfg.forced {
        return (default.0, default.1, default.2, default.3, true);
    }
    let above = BlockPos::new(cfg.pos.x, cfg.pos.y + 1, cfg.pos.z);
    if free(state) && free(at(above)) {
        return (li, Vec3::new(cfg.pos.x as f64 + 0.5, cfg.pos.y as f64 + 0.1, cfg.pos.z as f64 + 0.5), cfg.yaw, cfg.pitch, false);
    }
    (default.0, default.1, default.2, default.3, true)
}

/// vanilla PlayerList.respawn(player, keepAllPlayerData=false, KILLED) + restoreFrom.
pub fn respawn(g: &mut Game, i: usize) {
    let (to, pos, yaw, pitch, missing) = respawn_position(g, i);
    let keep_inventory = g.world.rules.bool("minecraft:keep_inventory") || g.players[i].is_spectator();
    // vanilla removePlayerImmediately: the old player leaves its level (trackers, chunk view)
    if g.players[i].container_menu.is_some() {
        let li = g.players[i].level;
        let mut ctx = g.ctx(li);
        crate::menu::chest::close_container(&mut ctx, i);
    }
    g.remove_player_from_level(i);
    // vanilla restoreFrom(old, false): a fresh player keeps game mode, attribute base values,
    // respawn config, ender chest, skin parts; inventory/xp only with keepInventory
    {
        let p = &mut g.players[i];
        let old = std::mem::take(&mut p.combat);
        let mut fresh = super::PlayerCombat::new();
        fresh.living.attributes.assign_base_values(&old.living.attributes);
        fresh.respawn = if missing { None } else { old.respawn.clone() };
        fresh.last_death = old.last_death.clone();
        p.combat = fresh;
        p.health = p.combat.living.max_health();
        p.food = 20;
        p.saturation = 5.0;
        if !keep_inventory {
            for s in p.inventory.iter_mut() {
                *s = crate::item::ItemStack::EMPTY;
            }
            p.experience_level = 0;
            p.experience_progress = 0.0;
            p.total_experience = 0;
        }
        p.last_sent_exp = -1;
        p.level = to;
        p.pos = pos;
        p.y_rot = yaw;
        p.x_rot = pitch;
        p.first_good = pos;
        p.last_good = pos;
        p.on_ground = false;
        p.tracked = crate::game::tracking::TrackedState::for_kind(kind());
        p.tracking_dirty = true;
        p.game_mode_state = Default::default();
        p.entity_data_dirty = true;
        p.last_equipment = Vec::new();
        p.client_loaded = false;
    }
    if missing {
        g.players[i].send(&play::GameEvent { event: play::game_event::NO_RESPAWN_BLOCK_AVAILABLE, param: 0.0 });
    }
    let spawn = {
        let p = &g.players[i];
        let mut info = g.spawn_info(p);
        let l = &g.levels[to];
        info.dimension_type = l.dim.id;
        info.dimension = l.name.clone();
        info.sea_level = l.sea_level;
        info.last_death = p.combat.last_death.as_ref().map(|(d, bp)| play::GlobalPos { dimension: d.clone(), pos: *bp });
        info
    };
    let tick = g.tick;
    {
        let p = &mut g.players[i];
        p.send(&play::Respawn { spawn, data_to_keep: 0 });
        p.teleport(tick, pos, yaw, pitch);
    }
    let s = g.world.spawn;
    let p = &g.players[i];
    p.send(&play::SetDefaultSpawnPosition {
        pos: play::GlobalPos { dimension: "minecraft:overworld".into(), pos: BlockPos::new(s.0, s.1, s.2) },
        yaw: g.world.spawn_yaw,
        pitch: g.world.spawn_pitch,
    });
    p.send(&play::ChangeDifficulty { difficulty: g.world.difficulty as i32, locked: g.world.difficulty_locked });
    p.send(&play::SetExperience { progress: p.experience_progress, level: p.experience_level, total: p.total_experience });
    g.send_level_info(i);
    let p = &g.players[i];
    p.send(&play::EntityEvent { entity_id: p.entity_id, event: (24 + p.op_level.clamp(0, 4)) as i8 });
    p.send(&p.abilities.packet());
    g.update_view(i);
    // vanilla initInventoryMenu → sendAllDataToRemote; setHealth → SetHealth
    {
        let ctx = g.ctx(to);
        let mut m =
            std::mem::replace(&mut ctx.players[i].inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
        m.send_all_data_to_remote(&ctx, i);
        ctx.players[i].inventory_menu = m;
    }
    let p = &mut g.players[i];
    p.send(&play::SetHeldSlot { slot: p.selected as i32 });
    send_health_if_changed(p);
    tracing::info!("{} respawned in {}", p.profile.name, g.levels[to].name);
}

// ---- NBT --------------------------------------------------------------------------------------

/// Player NBT keys owned here (vanilla LivingEntity/Player/ServerPlayer save data).
pub fn save_nbt(p: &Player, c: &mut mc_nbt::Compound) {
    use mc_nbt::Tag;
    let st = &p.combat.living;
    // equipment is saved by the inventory code from the inventory slots: keep its key
    let eq = c.get("equipment").cloned();
    living::save_living(st, p.health, p.combat.tick_count, c);
    match eq {
        Some(t) => {
            c.insert("equipment".into(), t);
        }
        None => {
            c.shift_remove("equipment");
        }
    }
    c.insert("foodTickTimer".into(), Tag::Int(p.combat.food_tick_timer));
    c.insert("foodExhaustionLevel".into(), Tag::Float(p.combat.exhaustion));
    c.insert("fall_distance".into(), Tag::Double(p.combat.fall_distance));
    c.insert("Fire".into(), Tag::Short(p.combat.remaining_fire_ticks as i16));
    c.insert("Air".into(), Tag::Short(p.combat.air_supply as i16));
    if p.combat.ticks_frozen > 0 {
        c.insert("TicksFrozen".into(), Tag::Int(p.combat.ticks_frozen));
    } else {
        c.shift_remove("TicksFrozen");
    }
    match &p.combat.respawn {
        Some(r) => {
            let mut rc = mc_nbt::Compound::new();
            rc.insert("dimension".into(), Tag::String(r.dimension.clone()));
            rc.insert("pos".into(), Tag::IntArray(vec![r.pos.x, r.pos.y, r.pos.z]));
            rc.insert("yaw".into(), Tag::Float(r.yaw));
            rc.insert("pitch".into(), Tag::Float(r.pitch));
            if r.forced {
                rc.insert("forced".into(), Tag::Byte(1));
            }
            c.insert("respawn".into(), Tag::Compound(rc));
        }
        None => {
            c.shift_remove("respawn");
        }
    }
    match &p.combat.last_death {
        Some((d, bp)) => {
            let mut lc = mc_nbt::Compound::new();
            lc.insert("dimension".into(), Tag::String(d.clone()));
            lc.insert("pos".into(), Tag::IntArray(vec![bp.x, bp.y, bp.z]));
            c.insert("LastDeathLocation".into(), Tag::Compound(lc));
        }
        None => {
            c.shift_remove("LastDeathLocation");
        }
    }
}

/// Read what [`save_nbt`] writes (called after the inventory code applied its keys).
pub fn load_nbt(p: &mut Player, c: &mc_nbt::Compound) {
    use mc_nbt::Tag;
    let tc = p.combat.tick_count;
    let health = living::load_living(&mut p.combat.living, tc, c);
    // the inventory code owns equipment; the living state mirrors the inventory each tick
    p.combat.living.equipment = Default::default();
    let max = p.combat.living.max_health();
    p.health = health.clamp(0.0, max);
    p.combat.food_tick_timer = c.get("foodTickTimer").and_then(|v| v.as_i32()).unwrap_or(0);
    p.combat.exhaustion = c.get("foodExhaustionLevel").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    p.combat.fall_distance = c.get("fall_distance").and_then(|v| v.as_f64()).unwrap_or(0.0);
    p.combat.remaining_fire_ticks = c.get("Fire").and_then(|v| v.as_i32()).map(|v| v as i16 as i32).unwrap_or(-20);
    p.combat.air_supply = c.get("Air").and_then(|v| v.as_i32()).map(|v| v as i16 as i32).unwrap_or(living::MAX_AIR);
    p.combat.ticks_frozen = c.get("TicksFrozen").and_then(|v| v.as_i32()).unwrap_or(0);
    if let Some(Tag::Compound(r)) = c.get("respawn") {
        let pos = r.get("pos").and_then(|v| v.as_int_array()).filter(|a| a.len() == 3).map(|a| BlockPos::new(a[0], a[1], a[2]));
        if let Some(pos) = pos {
            p.combat.respawn = Some(super::RespawnConfig {
                dimension: r
                    .get("dimension")
                    .and_then(|v| v.as_str())
                    .map(mc_registry::qualified)
                    .unwrap_or_else(|| "minecraft:overworld".into()),
                pos,
                yaw: r.get("yaw").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                pitch: r.get("pitch").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                forced: r.get("forced").and_then(|v| v.as_bool()).unwrap_or(false),
            });
        }
    }
    if let Some(Tag::Compound(l)) = c.get("LastDeathLocation")
        && let (Some(d), Some(pos)) =
            (l.get("dimension").and_then(|v| v.as_str()), l.get("pos").and_then(|v| v.as_int_array()).filter(|a| a.len() == 3))
    {
        p.combat.last_death = Some((mc_registry::qualified(d), BlockPos::new(pos[0], pos[1], pos[2])));
    }
}

/// vanilla `Player` synched data this module adds to the player's entity data (health 9,
/// living flags 8, effect particles 10/11, absorption 17, air 1, shared flags fire/invisible/glowing).
pub fn extra_entity_data(p: &Player) -> Vec<(u8, play::EntityDataValue)> {
    let st: &LivingState = &p.combat.living;
    let mut v = vec![
        (1, play::EntityDataValue::VarInt(p.combat.air_supply)),
        (9, play::EntityDataValue::Float(p.health)),
        (17, play::EntityDataValue::Float(st.absorption)),
        (12, play::EntityDataValue::VarInt(p.combat.arrow_count)),
    ];
    let mut flags = 0i8;
    if p.combat.using_item.is_some() {
        flags |= 1;
        if p.combat.using_item.is_some_and(|(m, _)| !m) {
            flags |= 2;
        }
    }
    // LivingEntity.LIVING_ENTITY_FLAG_SPIN_ATTACK
    if p.combat.auto_spin_attack_ticks > 0 {
        flags |= 4;
    }
    v.push((8, play::EntityDataValue::Byte(flags)));
    if !st.effects.is_empty() {
        let reg: &dyn crate::item::components::Registries = match crate::data::installed() {
            Some(d) => d,
            None => return v,
        };
        if let crate::entity::DataValue::Raw(sid, bytes) = living::effect_particles(&st.effects) {
            v.push((10, crate::entity::DataValue::Raw(sid, bytes).to_network(reg)));
        }
        v.push((11, play::EntityDataValue::Bool(st.effects.all_ambient())));
    }
    v
}

/// The full entity data of a player as trackers see it: `game::entity_data` (pose, skin
/// layers, main hand, sneak/sprint flags) + the living values above, with the shared flags
/// on fire (0), invisible (5) and glowing (6) merged in.
pub fn player_entity_data(p: &Player) -> Vec<(u8, play::EntityDataValue)> {
    let mut v = crate::game::entity_data(p);
    let fire = p.combat.remaining_fire_ticks > 0;
    let invisible = p.combat.living.effects.has(effects::id::INVISIBILITY);
    let glowing = p.combat.living.effects.has(effects::id::GLOWING);
    for (k, val) in v.iter_mut() {
        if *k == 0
            && let play::EntityDataValue::Byte(b) = val
        {
            if fire {
                *b |= 1;
            }
            if invisible {
                *b |= 1 << 5;
            }
            if glowing {
                *b |= 1 << 6;
            }
        }
    }
    if p.health <= 0.0 {
        // vanilla: a dying player's pose (ServerPlayer.die does not set DYING; the client
        // derives the death animation from health)
    }
    v.extend(extra_entity_data(p));
    v
}

/// Mark the player's entity data dirty when the values trackers last saw changed.
pub fn refresh_entity_data(p: &mut Player) {
    let cur = player_entity_data(p);
    if cur.iter().any(|kv| !p.last_sent_data.contains(kv)) {
        p.entity_data_dirty = true;
    }
}

/// The player's shared flags byte (data slot 0) as trackers see it.
pub fn shared_flags_of(p: &Player) -> i8 {
    player_entity_data(p)
        .into_iter()
        .find_map(|(k, v)| match (k, v) {
            (0, play::EntityDataValue::Byte(b)) => Some(b),
            _ => None,
        })
        .unwrap_or(0)
}

/// vanilla LivingEntity.getArmorCoverPercentage (worn humanoid armor pieces / 4)
pub fn armor_cover_percentage(p: &Player) -> f32 {
    use super::items::Slot;
    let worn =
        [Slot::Feet, Slot::Legs, Slot::Chest, Slot::Head].into_iter().filter(|s| !super::equipment::player_item(p, *s).is_empty()).count();
    worn as f32 / 4.0
}

// ---- server-side movement consequences (vanilla handlePlayerPositionChange) ------------------

fn player_collider(ctx: &Ctx, i: usize) -> crate::physics::collide::Collider {
    let p = &ctx.players[i];
    crate::physics::collide::Collider {
        pos: p.pos,
        ctx: crate::physics::collide::CollisionContext { entity_bottom: Some(p.pos.y), descending: p.sneaking, is_player: true },
        border: Some(ctx.level.border),
    }
}

/// vanilla Entity.getOnPos(offset) for a player (supporting-block aware).
pub fn player_on_pos(ctx: &Ctx, i: usize, offset: f32) -> BlockPos {
    let p = &ctx.players[i];
    if let Some(sp) = p.combat.main_supporting_block {
        if offset > 1.0E-5 {
            let below = ctx.block_state(sp);
            let is = |tag: &str| crate::block::behaviours::tag(below, tag);
            if (offset as f64 <= 0.5 && is("minecraft:fences"))
                || is("minecraft:walls")
                || crate::block::registry::is_instance(below.block(), "FenceGateBlock")
            {
                return sp;
            }
            return BlockPos::new(sp.x, floor(p.pos.y - offset as f64), sp.z);
        }
        return sp;
    }
    BlockPos::new(floor(p.pos.x), floor(p.pos.y - offset as f64), floor(p.pos.z))
}

/// vanilla Entity.checkSupportingBlock for a player
pub fn check_supporting_block(ctx: &mut Ctx, i: usize, on_ground: bool, movement: Option<Vec3>) {
    if on_ground {
        let bb = ctx.players[i].bounding_box();
        let test = crate::physics::Aabb::new(bb.min[0], bb.min[1] - 1.0E-6, bb.min[2], bb.max[0], bb.min[1], bb.max[2]);
        let who = player_collider(ctx, i);
        let mut found = crate::physics::collide::find_supporting_block(&*ctx.level, &who, &test);
        let no_blocks = ctx.players[i].combat.on_ground_no_blocks;
        if found.is_some() || no_blocks {
            ctx.players[i].combat.main_supporting_block = found;
        } else if let Some(m) = movement {
            found = crate::physics::collide::find_supporting_block(&*ctx.level, &who, &test.moved(Vec3::new(-m.x, 0.0, -m.z)));
            ctx.players[i].combat.main_supporting_block = found;
        }
        ctx.players[i].combat.on_ground_no_blocks = found.is_none();
        return;
    }
    let c = &mut ctx.players[i].combat;
    c.on_ground_no_blocks = false;
    c.main_supporting_block = None;
}

/// vanilla Entity.doCheckFallDamage(xa, ya, za, onGround) for a player's move.
pub fn do_check_fall_damage(ctx: &mut Ctx, i: usize, d: Vec3, on_ground: bool) {
    let p = &ctx.players[i];
    // vanilla touchingUnloadedChunk
    let bb = p.bounding_box();
    let (x0, x1, z0, z1) = (floor(bb.min[0]) >> 4, floor(bb.max[0]) >> 4, floor(bb.min[2]) >> 4, floor(bb.max[2]) >> 4);
    for cx in x0..=x1 {
        for cz in z0..=z1 {
            if !ctx.level.is_loaded(mc_world::ChunkPos::new(cx, cz)) {
                return;
            }
        }
    }
    check_supporting_block(ctx, i, on_ground, Some(d));
    check_fall_damage(ctx, i, d.y, on_ground);
}

/// vanilla ServerPlayer.jumpFromGround (LivingEntity.jumpFromGround on the server-side delta +
/// jump exhaustion).
pub fn jump_from_ground(ctx: &mut Ctx, i: usize) {
    let p = &ctx.players[i];
    let st = &p.combat.living;
    // vanilla getJumpPower: JUMP_STRENGTH × block jump factor + jump boost
    let here = crate::block::registry::movement(ctx.block_state(BlockPos::new(floor(p.pos.x), floor(p.pos.y), floor(p.pos.z))).block()).2;
    let below = crate::block::registry::movement(ctx.block_state(player_on_pos(ctx, i, 0.500001)).block()).2;
    let factor = if here as f64 == 1.0 { below } else { here };
    let power = (st.attributes.value(attr::JUMP_STRENGTH) as f32) * factor + st.jump_boost_power();
    let sprinting = p.sprinting;
    let y_rot = p.y_rot;
    if power > 1.0E-5 {
        let c = &mut ctx.players[i].combat;
        let m = c.delta;
        c.delta = Vec3::new(m.x, (power as f64).max(m.y), m.z);
        if sprinting {
            let angle = y_rot * 0.017453292;
            c.delta = Vec3::new(
                c.delta.x + (-crate::physics::mth_sin(angle as f64)) as f64 * 0.2,
                c.delta.y,
                c.delta.z + crate::physics::mth_cos(angle as f64) as f64 * 0.2,
            );
        }
    }
    super::food::cause_food_exhaustion(&mut ctx.players[i], if sprinting { 0.2 } else { 0.05 });
}

/// vanilla ServerPlayer.checkMovementStatistics (food exhaustion part; statistics are agent C's)
pub fn check_movement_statistics(ctx: &mut Ctx, i: usize, dx: f64, dy: f64, dz: f64) {
    if dx == 0.0 && dy == 0.0 && dz == 0.0 {
        return;
    }
    let full = ((dx * dx + dy * dy + dz * dz).sqrt() as f32 * 100.0).round() as i32;
    let horizontal = ((dx * dx + dz * dz).sqrt() as f32 * 100.0).round() as i32;
    let p = &ctx.players[i];
    let st = &p.combat.living;
    // swimming / walking under water (separate statistics in vanilla, same exhaustion)
    let amount = if p.combat.swimming || st.fluid.eye_in(living::fluid::Fluid::Water) {
        (full > 0).then_some(0.01f32 * full as f32 * 0.01)
    } else if st.in_water() {
        (horizontal > 0).then_some(0.01f32 * horizontal as f32 * 0.01)
    } else if (!p.is_spectator()
        && crate::entity::living::travel::climbable_at(ctx, BlockPos::new(floor(p.pos.x), floor(p.pos.y), floor(p.pos.z))))
        || !p.on_ground
    {
        // climbing / flying, falling: no exhaustion
        None
    } else if horizontal > 0 && p.sprinting {
        Some(0.1f32 * horizontal as f32 * 0.01)
    } else {
        // walking / crouching: 0.0 × distance
        None
    };
    if let Some(a) = amount {
        super::food::cause_food_exhaustion(&mut ctx.players[i], a);
    }
}

/// vanilla Entity.updateSwimming for a player (Player: never while flying)
pub fn update_swimming(ctx: &mut Ctx, i: usize) {
    let p = &ctx.players[i];
    let st = &p.combat.living;
    let v = if p.abilities.flying {
        false
    } else if p.combat.swimming {
        p.sprinting && st.in_water()
    } else {
        let feet = ctx.block_state(BlockPos::new(floor(p.pos.x), floor(p.pos.y), floor(p.pos.z)));
        p.sprinting && st.is_under_water() && crate::fluid::fluid_state(feet).is_water()
    };
    ctx.players[i].combat.swimming = v;
}

/// vanilla LivingEntity.setSprinting for a player (sprint speed modifier).
pub fn set_sprinting(p: &mut Player, v: bool) {
    p.sprinting = v;
    living::set_sprinting_modifier(&mut p.combat.living, v);
}
