//! vanilla `ServerGamePacketListenerImpl.handleAttack/handleInteract`, `Player.attack`
//! (attack strength, criticals, sprint knockback, sweeping), `causeExtraKnockback`,
//! `blockedByItem` (shield knock-back on the attacker), `Mob.doHurtTarget`.
//!
//! OWNERSHIP: agent A (combat).

use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::Vec3;

use super::items::{self, Slot};
use super::{Target, player};
use crate::entity::attributes::attr;
use crate::entity::damage::{Actor, DamageSource};
use crate::game::Game;
use crate::game::ctx::{Ctx, sound_source};
use crate::physics::{Aabb, mth_cos, mth_sin};

/// vanilla AABB.distanceToSqr(point)
pub fn aabb_distance_sqr(b: &Aabb, p: Vec3) -> f64 {
    let dx = (b.min[0] - p.x).max(p.x - b.max[0]).max(0.0);
    let dy = (b.min[1] - p.y).max(p.y - b.max[1]).max(0.0);
    let dz = (b.min[2] - p.z).max(p.z - b.max[2]).max(0.0);
    dx * dx + dy * dy + dz * dz
}

/// vanilla Player.entityInteractionRange (attribute; creative +2 via the transient modifier)
pub fn entity_interaction_range(p: &crate::game::player::Player) -> f64 {
    p.combat.living.attributes.value(attr::ENTITY_INTERACTION_RANGE)
}

fn within_range(p: &crate::game::player::Player, b: &Aabb, buffer: f64) -> bool {
    let max = entity_interaction_range(p) + buffer;
    aabb_distance_sqr(b, p.eye_pos()) < max * max
}

/// Bounding box + kind of a target by entity id.
fn target_info(ctx: &Ctx, id: i32) -> Option<(Target, Aabb, mc_data::EntityKind, bool)> {
    match super::target_of_id(ctx, id)? {
        Target::Player(j) => Some((Target::Player(j), ctx.players[j].bounding_box(), crate::entity::types::kind("minecraft:player"), true)),
        Target::Entity(h) => {
            let e = ctx.level.entities.get(h)?;
            Some((Target::Entity(h), e.base.bb(), e.base.kind, e.logic.is_attackable()))
        }
    }
}

/// vanilla handleAttack
pub fn handle_attack(g: &mut Game, i: usize, entity_id: i32) {
    if !g.players[i].client_loaded || g.players[i].is_spectator() {
        return;
    }
    g.players[i].last_action = std::time::Instant::now();
    let li = g.players[i].level;
    let mut kick = false;
    {
        let mut ctx = g.ctx(li);
        let Some((target, bb, kind, _)) = target_info(&ctx, entity_id) else { return };
        let border = ctx.level.border_box();
        let c = bb.bottom_center();
        if !border.is_within_bounds(c.x, c.z, 0.0) {
            return;
        }
        let p = &ctx.players[i];
        if !within_range(p, &bb, 3.0) || items::component(p.held_item(), "minecraft:piercing_weapon").is_some() {
            return;
        }
        let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
        let is_self = matches!(target, Target::Player(j) if j == i);
        if name == "minecraft:item" || name == "minecraft:experience_orb" || is_self {
            kick = true;
        } else {
            if cannot_attack_with_item(&ctx.players[i], 5) {
                return;
            }
            attack(&mut ctx, i, target);
        }
    }
    if kick {
        tracing::warn!("Player {} tried to attack an invalid entity", g.players[i].profile.name);
        crate::game::handlers::kick(g, i, Component::translatable("multiplayer.disconnect.invalid_entity_attacked", vec![]));
        return;
    }
    g.apply_deferred();
}

/// vanilla handleInteract
pub fn handle_interact(g: &mut Game, i: usize, entity_id: i32, main_hand: bool, sneaking: bool) {
    if !g.players[i].client_loaded {
        return;
    }
    g.players[i].last_action = std::time::Instant::now();
    if g.players[i].sneaking != sneaking {
        g.players[i].sneaking = sneaking;
        g.players[i].entity_data_dirty = true;
    }
    let li = g.players[i].level;
    {
        let mut ctx = g.ctx(li);
        let Some((target, bb, _, _)) = target_info(&ctx, entity_id) else { return };
        if !within_range(&ctx.players[i], &bb, 3.0) {
            return;
        }
        if ctx.players[i].is_spectator() {
            return;
        }
        let Target::Entity(h) = target else { return };
        let Some(mut e) = ctx.level.entities.take(h) else { return };
        // vanilla Player.interactOn: the entity first, then the held item's interactLivingEntity
        let before = crate::item::use_on::held(&ctx, i, main_hand);
        let mut r = e.logic.interact(&mut e.base, &mut ctx, i, main_hand);
        if r.consumes_action() {
            if ctx.players[i].has_infinite_materials() {
                restore_creative_count(&mut ctx, i, main_hand, &before);
            }
        } else if !before.is_empty() && e.base.living.is_some() {
            let crate::entity::Entity { base, logic } = &mut *e;
            r = crate::item::entity_interact::interact_living_entity(&mut ctx, i, main_hand, base, logic.as_mut());
            if r.consumes_action() && ctx.players[i].has_infinite_materials() {
                restore_creative_count(&mut ctx, i, main_hand, &before);
            }
        }
        let removed = e.base.removed.is_some();
        ctx.level.entities.put_back(h, e);
        if removed {
            ctx.remove_entity(h);
        }
        if r.consumes_action() {
            crate::game::gamemode::swing(&mut ctx, i, main_hand, r == crate::block::InteractionResult::SuccessServer);
            let p = &mut ctx.players[i];
            p.combat.attack_strength_ticker = 0;
        }
    }
    g.apply_deferred();
}

/// vanilla `Player.interactOn`: players with infinite materials keep the count of the stack.
fn restore_creative_count(ctx: &mut crate::game::ctx::Ctx, i: usize, main_hand: bool, before: &crate::item::ItemStack) {
    let slot = crate::item::use_on::hand_slot(ctx, i, main_hand);
    let p = &mut ctx.players[i];
    let it = &mut p.inventory[slot];
    if it.item == before.item && it.count < before.count {
        it.count = before.count;
    } else if it.is_empty() {
        *it = before.clone();
    }
    crate::game::inventory::send_slot(p, slot);
}

/// vanilla Player.getCurrentItemAttackStrengthDelay
pub fn attack_strength_delay(p: &crate::game::player::Player) -> f32 {
    ((1.0 / p.combat.living.attributes.value(attr::ATTACK_SPEED)) * 20.0) as f32
}

/// vanilla Player.getAttackStrengthScale(a)
pub fn attack_strength_scale(p: &crate::game::player::Player, a: f32) -> f32 {
    ((p.combat.attack_strength_ticker as f32 + a) / attack_strength_delay(p)).clamp(0.0, 1.0)
}

/// vanilla cannotAttackWithItem(item, tolerance)
fn cannot_attack_with_item(p: &crate::game::player::Player, tolerance: i32) -> bool {
    let required = items::minimum_attack_charge(p.held_item());
    let optimistic = (p.combat.attack_strength_ticker + tolerance) as f32 / attack_strength_delay(p);
    required > 0.0 && optimistic < required
}

/// vanilla Player.attack(entity)
pub fn attack(ctx: &mut Ctx, i: usize, target: Target) {
    // vanilla cannotAttack: isAttackable / skipAttackInteraction
    if let Target::Entity(h) = target
        && ctx.level.entities.get(h).is_none_or(|e| !e.logic.is_attackable())
    {
        return;
    }
    // attribute values must reflect the held item: refresh equipment modifiers now
    for slot in Slot::ALL {
        let s = super::equipment::player_item(&ctx.players[i], slot);
        ctx.players[i].combat.living.equipment[slot as usize] = s;
    }
    crate::entity::living::collect_equipment_changes(&mut ctx.players[i].combat.living);
    let p = &ctx.players[i];
    let base_damage = p.combat.living.attributes.value(attr::ATTACK_DAMAGE) as f32;
    let weapon = p.held_item().clone();
    let src = DamageSource::by("minecraft:player_attack", super::actor_of_player(p));
    let scale = attack_strength_scale(p, 0.5);
    let magic_boost = scale * (super::enchant::modify_damage(&weapon, base_damage) - base_damage);
    // vanilla baseDamageScaleFactor
    let base_damage = base_damage * (0.2 + scale * scale * 0.8);
    // vanilla onAttack → resetOnlyAttackStrengthTicker
    ctx.players[i].combat.attack_strength_ticker = 0;
    if !(base_damage > 0.0 || magic_boost > 0.0) {
        return;
    }
    let full = scale > 0.9;
    let p = &ctx.players[i];
    let knockback_attack = p.sprinting && full;
    if knockback_attack {
        play_attack_sound(ctx, i, "minecraft:entity.player.attack.knockback");
    }
    // vanilla getAttackDamageBonus (mace): agent C's item behaviour; 0 here
    let mut damage = base_damage;
    let target_living = match target {
        Target::Player(_) => true,
        Target::Entity(h) => ctx.level.entities.get(h).is_some_and(|e| e.base.living.is_some()),
    };
    let p = &ctx.players[i];
    // vanilla canCriticalAttack
    let crit = full
        && p.combat.fall_distance > 0.0
        && !p.on_ground
        && !p.combat.living.in_water()
        && !p.combat.living.effects.has(crate::entity::effects::id::BLINDNESS)
        && target_living
        && !p.sprinting
        && !on_climbable(ctx, i);
    if crit {
        damage *= 1.5;
    }
    let total = damage + magic_boost;
    // vanilla isSweepAttack: full strength, no crit/knockback, on ground, slow, sword
    let p = &ctx.players[i];
    let sweep = full
        && !crit
        && !knockback_attack
        && p.on_ground
        && {
            let known = p.combat.known_movement;
            let max = p.combat.living.speed as f64 * 2.5;
            known.x * known.x + known.z * known.z < max * max
        }
        && items::has_tag(p.held_item(), "minecraft:swords");
    let old_health = match target {
        Target::Player(j) => ctx.players[j].health,
        Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.health()).unwrap_or(0.0),
    };
    let old_movement = match target {
        Target::Player(j) => ctx.players[j].combat.delta,
        Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.delta).unwrap_or(Vec3::ZERO),
    };
    let was_hurt = super::hurt(ctx, target, &src, total);
    if was_hurt {
        let kb =
            super::enchant::modify_knockback(&weapon, (ctx.players[i].combat.living.attributes.value(attr::ATTACK_KNOCKBACK) as f32) / 2.0);
        cause_extra_knockback(ctx, i, target, kb + if knockback_attack { 0.5 } else { 0.0 }, old_movement);
        if sweep {
            do_sweep_attack(ctx, i, target, damage, &src, scale);
        }
        if crit {
            play_attack_sound(ctx, i, "minecraft:entity.player.attack.crit");
            // vanilla crit(entity): ClientboundAnimatePacket CRITICAL_HIT (4) to trackers and self
            animate(ctx, i, target, 4);
        }
        if !crit && !sweep {
            play_attack_sound(ctx, i, if full { "minecraft:entity.player.attack.strong" } else { "minecraft:entity.player.attack.weak" });
        }
        if magic_boost > 0.0 {
            animate(ctx, i, target, 5);
        }
        let tid = target_id(ctx, target);
        let tc = ctx.players[i].combat.tick_count;
        ctx.players[i].combat.living.set_last_hurt_mob(tid, tc);
        // vanilla itemAttackInteraction: weapon durability (Weapon.itemDamagePerAttack)
        if target_living && let Some((per_attack, _)) = items::weapon(&weapon) {
            let infinite = ctx.players[i].has_infinite_materials();
            let idx = ctx.players[i].selected_storage_slot();
            let p = &mut ctx.players[i];
            let mut stack = std::mem::take(&mut p.inventory[idx]);
            let mut rng = std::mem::replace(&mut p.random, mc_worldgen::random::LegacyRandom::new(0));
            let broke = super::equipment::hurt_and_break(&mut stack, per_attack, infinite, &mut rng);
            p.random = rng;
            p.inventory[idx] = stack;
            if broke {
                let eid = p.entity_id;
                player::broadcast_and_send(ctx, i, &play::EntityEvent { entity_id: eid, event: 47 });
            }
            crate::game::inventory::send_slot(&mut ctx.players[i], idx);
        }
        super::enchant::post_attack_effects(&weapon);
        // vanilla damageStatsAndHearts: DAMAGE_INDICATOR particles
        let new_health = match target {
            Target::Player(j) => ctx.players.get(j).map(|p| p.health).unwrap_or(0.0),
            Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.health()).unwrap_or(0.0),
        };
        let actual = old_health - new_health;
        if target_living && actual > 2.0 {
            let count = (actual as f64 * 0.5) as i32;
            if let Some(tp) = super::target_pos(ctx, target) {
                let h = match target {
                    Target::Player(j) => ctx.players[j].height() as f64,
                    Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.dims()[1] as f64).unwrap_or(1.0),
                };
                super::packets::send_particles(
                    ctx,
                    super::packets::simple_particle("minecraft:damage_indicator"),
                    Vec3::new(tp.x, tp.y + h * 0.5, tp.z),
                    count,
                    [0.1, 0.0, 0.1],
                    0.2,
                );
            }
        }
        super::food::cause_food_exhaustion(&mut ctx.players[i], 0.1);
    } else {
        play_attack_sound(ctx, i, "minecraft:entity.player.attack.nodamage");
    }
}

fn on_climbable(ctx: &Ctx, i: usize) -> bool {
    let p = &ctx.players[i];
    let s = ctx.block_state(mc_protocol::types::BlockPos::new(
        crate::physics::floor(p.pos.x),
        crate::physics::floor(p.pos.y),
        crate::physics::floor(p.pos.z),
    ));
    crate::block::tags::state_has(s, "minecraft:climbable")
}

fn target_id(ctx: &Ctx, t: Target) -> Option<i32> {
    match t {
        Target::Player(j) => ctx.players.get(j).map(|p| p.entity_id),
        Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.id),
    }
}

/// vanilla ClientboundAnimatePacket from the target (crit 4 / magic crit 5): broadcastAndSend
fn animate(ctx: &Ctx, i: usize, t: Target, action: u8) {
    let Some(id) = target_id(ctx, t) else { return };
    let pkt = play::Animate { id, action };
    match t {
        Target::Player(j) => player::broadcast_and_send(ctx, j, &pkt),
        Target::Entity(h) => {
            if let Some(e) = ctx.level.entities.get(h) {
                e.base.tracked.broadcast(&pkt);
            }
            let _ = i;
        }
    }
}

fn play_attack_sound(ctx: &mut Ctx, i: usize, sound: &str) {
    let pos = ctx.players[i].pos;
    ctx.play_sound(None, pos, sound, sound_source::PLAYERS, 1.0, 1.0);
}

/// vanilla Player.causeExtraKnockback
fn cause_extra_knockback(ctx: &mut Ctx, i: usize, target: Target, amount: f32, old_movement: Vec3) {
    let yr = ctx.players[i].y_rot * 0.017453292;
    let (s, c) = (mth_sin(yr as f64), mth_cos(yr as f64));
    if amount > 0.0 {
        match target {
            Target::Player(j) => player::knockback(ctx, j, amount as f64, s as f64, -c as f64),
            Target::Entity(h) => {
                if let Some(mut e) = ctx.level.entities.take(h) {
                    if e.base.living.is_some() {
                        crate::entity::living::hurt::apply_knockback(&mut e.base, amount as f64, s as f64, -c as f64);
                    } else {
                        // vanilla entity.push(-sin * kb, 0.1, cos * kb)
                        e.base.delta = crate::physics::vec::add(e.base.delta, Vec3::new((-s * amount) as f64, 0.1, (c * amount) as f64));
                        e.base.needs_sync = true;
                    }
                    ctx.level.entities.put_back(h, e);
                }
            }
        }
        let p = &mut ctx.players[i];
        p.combat.delta = Vec3::new(p.combat.delta.x * 0.6, p.combat.delta.y, p.combat.delta.z * 0.6);
        if p.sprinting {
            p.sprinting = false;
            p.entity_data_dirty = true;
            crate::entity::living::set_sprinting_modifier(&mut p.combat.living, false);
        }
    }
    // vanilla: a ServerPlayer target with syncVelocity gets the motion now, then its delta is
    // restored (the client applies it)
    if let Target::Player(j) = target
        && ctx.players[j].combat.sync_velocity
    {
        let p = &ctx.players[j];
        p.send(&play::SetEntityMotion { id: p.entity_id, movement: p.combat.delta });
        let p = &mut ctx.players[j];
        p.combat.sync_velocity = false;
        p.combat.delta = old_movement;
    }
}

/// vanilla Player.doSweepAttack
fn do_sweep_attack(ctx: &mut Ctx, i: usize, target: Target, base_damage: f32, src: &DamageSource, scale: f32) {
    play_attack_sound(ctx, i, "minecraft:entity.player.attack.sweep");
    let Some(tb) = (match target {
        Target::Player(j) => Some(ctx.players[j].bounding_box()),
        Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.bb()),
    }) else {
        return;
    };
    let sweep = 1.0 + ctx.players[i].combat.living.attributes.value(attr::SWEEPING_DAMAGE_RATIO) as f32 * base_damage;
    let area = tb.inflate(1.0, 0.25, 1.0);
    let me = ctx.players[i].pos;
    let tid = target_id(ctx, target);
    let mut nearby: Vec<Target> = Vec::new();
    ctx.level.entities.query(&area, |h, e| {
        if e.base.living.is_some() && Some(e.base.id) != tid && e.base.kind.properties().category != "misc"
            || (e.base.living.is_some() && Some(e.base.id) != tid)
        {
            let d = crate::physics::vec::distance_to_sqr(me, e.base.pos);
            if d < 9.0 {
                nearby.push(Target::Entity(h));
            }
        }
        true
    });
    for j in ctx.level_players().collect::<Vec<_>>() {
        if j != i
            && Some(ctx.players[j].entity_id) != tid
            && ctx.players[j].bounding_box().intersects(&area)
            && crate::physics::vec::distance_to_sqr(me, ctx.players[j].pos) < 9.0
        {
            nearby.push(Target::Player(j));
        }
    }
    let yr = ctx.players[i].y_rot * 0.017453292;
    let (s, c) = (mth_sin(yr as f64), mth_cos(yr as f64));
    for t in nearby {
        let dmg = super::enchant::modify_damage(&ctx.players[i].held_item().clone(), sweep) * scale;
        if super::hurt(ctx, t, src, dmg) {
            match t {
                Target::Player(j) => player::knockback(ctx, j, 0.4000000059604645, s as f64, -c as f64),
                Target::Entity(h) => {
                    if let Some(mut e) = ctx.level.entities.take(h) {
                        crate::entity::living::hurt::apply_knockback(&mut e.base, 0.4000000059604645, s as f64, -c as f64);
                        ctx.level.entities.put_back(h, e);
                    }
                }
            }
        }
    }
    let p = &ctx.players[i];
    let (dx, dz) = (-s as f64, c as f64);
    let pos = Vec3::new(p.pos.x + dx, p.pos.y + p.height() as f64 * 0.5, p.pos.z + dz);
    super::packets::send_particles(ctx, super::packets::simple_particle("minecraft:sweep_attack"), pos, 0, [dx, 0.0, dz], 0.0);
}

/// vanilla LivingEntity.blockedByItem: the shield bearer `defender` knocks the attacker back
/// (when not fully blocked); an attacking axe disables the shield.
pub fn blocked_by_item(ctx: &mut Ctx, attacker: &Actor, defender: usize, _src: &DamageSource, damage: f32, fully: bool) {
    let dpos = ctx.players[defender].pos;
    if !fully {
        match super::target_of_id(ctx, attacker.id) {
            Some(Target::Player(j)) => {
                let a = ctx.players[j].pos;
                player::knockback(ctx, j, 0.5, a.x - dpos.x, a.z - dpos.z);
                ctx.players[j].combat.sync_velocity = true;
            }
            Some(Target::Entity(h)) => {
                if let Some(mut e) = ctx.level.entities.take(h) {
                    let a = e.base.pos;
                    crate::entity::living::hurt::apply_knockback(&mut e.base, 0.5, a.x - dpos.x, a.z - dpos.z);
                    ctx.level.entities.put_back(h, e);
                }
            }
            None => {}
        }
    }
    let _ = damage;
    // vanilla Player.blockUsingItem → attacker.getSecondsToDisableBlocking() (Weapon component)
    let seconds = match super::target_of_id(ctx, attacker.id) {
        Some(Target::Player(j)) => items::weapon(ctx.players[j].held_item()).map(|w| w.1).unwrap_or(0.0),
        Some(Target::Entity(h)) => ctx
            .level
            .entities
            .get(h)
            .and_then(|e| e.base.living.as_deref().and_then(|l| items::weapon(l.main_hand()).map(|w| w.1)))
            .unwrap_or(0.0),
        None => 0.0,
    };
    if seconds > 0.0 {
        player::disable_blocking(ctx, defender, seconds);
    }
}

/// vanilla Mob.doHurtTarget(level, target): the mob `e` (taken out for its tick) attacks.
/// Returns whether the target was hurt.
pub fn mob_do_hurt_target(ctx: &mut Ctx, e: &mut crate::entity::EntityBase, target: Target) -> bool {
    let Some(st) = e.living.as_deref() else { return false };
    let mut damage = st.attributes.value(attr::ATTACK_DAMAGE) as f32;
    let weapon = st.main_hand().clone();
    let src = DamageSource::by("minecraft:mob_attack", super::actor_of_entity(e));
    damage = super::enchant::modify_damage(&weapon, damage);
    let old_movement = match target {
        Target::Player(j) => ctx.players[j].combat.delta,
        Target::Entity(h) => ctx.level.entities.get(h).map(|x| x.base.delta).unwrap_or(Vec3::ZERO),
    };
    let hurt = super::hurt(ctx, target, &src, damage);
    if hurt {
        // vanilla causeExtraKnockback(target, getKnockback(target, source), oldMovement, …)
        let kb = super::enchant::modify_knockback(&weapon, crate::entity::living::hurt::knockback_strength(e));
        if kb > 0.0 {
            let yr = e.y_rot * 0.017453292;
            let (s, c) = (mth_sin(yr as f64), mth_cos(yr as f64));
            match target {
                Target::Player(j) => {
                    player::knockback(ctx, j, kb as f64, s as f64, -c as f64);
                }
                Target::Entity(h) => {
                    if let Some(mut t) = ctx.level.entities.take(h) {
                        crate::entity::living::hurt::apply_knockback(&mut t.base, kb as f64, s as f64, -c as f64);
                        ctx.level.entities.put_back(h, t);
                    }
                }
            }
            e.delta = Vec3::new(e.delta.x * 0.6, e.delta.y, e.delta.z * 0.6);
        }
        let _ = old_movement;
        super::enchant::post_attack_effects(&weapon);
        let tid = target_id(ctx, target);
        let tc = e.tick_count;
        if let Some(st) = e.living.as_deref_mut() {
            st.set_last_hurt_mob(tid, tc);
        }
    }
    hurt
}
