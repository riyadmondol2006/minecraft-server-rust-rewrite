//! vanilla `LivingEntity.baseTick` / `tick` / `aiStep` for non-player living entities, plus
//! the living `checkFallDamage`/`causeFallDamage` and the [`Pending`] block-hook work.
//!
//! Players are not simulated here (their movement is client-authoritative); their living tick
//! is `crate::combat::player::living_tick`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Vec3};

use super::fluid::{self, Fluid};
use super::{EffectAction, LivingState};
use crate::block::{EntityRef, behaviour};
use crate::entity::attributes::attr;
use crate::entity::damage::DamageSource;
use crate::entity::data::{DataValue, base};
use crate::entity::{EntityBase, EntityLogic, Pending, effects, motion};
use crate::game::ctx::Ctx;
use crate::physics::{Aabb, floor};

fn liv(e: &mut EntityBase) -> &mut LivingState {
    e.living.as_deref_mut().expect("living entity")
}

/// Apply work block hooks queued on the entity (vanilla does it inside the hook call).
pub fn apply_pending(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    let mut guard = 0;
    while !e.pending.is_empty() && guard < 64 {
        guard += 1;
        let p = e.pending.remove(0);
        match p {
            Pending::Hurt(src, amount) => {
                logic.hurt(e, ctx, &src, amount);
            }
            Pending::Fall { distance, multiplier, source } => {
                cause_fall_damage(e, logic, ctx, distance, multiplier, &source);
            }
            Pending::LavaHurt => lava_hurt(e, logic, ctx),
            Pending::HopperInside(pos) => crate::block_entity::hopper::entity_inside(ctx, pos, e, logic),
        }
    }
    e.pending.clear();
}

/// vanilla Entity.lavaHurt
pub fn lava_hurt(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    if e.kind.properties().fire_immune {
        return;
    }
    let src = DamageSource::of("minecraft:lava");
    if logic.hurt(e, ctx, &src, 4.0) && !e.data.bool(base::SILENT) {
        let pitch = 2.0 + liv_random_float(e) * 0.4;
        let source = crate::entity::living::hurt::sound_source(e.kind);
        ctx.play_sound(None, e.pos, "minecraft:entity.generic.burn", source, 0.4, pitch);
    }
}

fn liv_random_float(e: &mut EntityBase) -> f32 {
    match e.living.as_deref_mut() {
        Some(l) => l.random.next_float(),
        None => 0.0,
    }
}

/// vanilla LivingEntity.causeFallDamage (+ the subclass part after `super.causeFallDamage`)
pub fn cause_fall_damage(
    e: &mut EntityBase,
    logic: &mut dyn EntityLogic,
    ctx: &mut Ctx,
    fall_distance: f64,
    multiplier: f32,
    source: &DamageSource,
) -> bool {
    if e.living.is_none() {
        return false;
    }
    let damaged = living_cause_fall_damage(e, logic, ctx, fall_distance, multiplier, source);
    logic.after_cause_fall_damage(e, fall_distance);
    damaged
}

fn living_cause_fall_damage(
    e: &mut EntityBase,
    logic: &mut dyn EntityLogic,
    ctx: &mut Ctx,
    fall_distance: f64,
    multiplier: f32,
    source: &DamageSource,
) -> bool {
    let effective = {
        let st = liv(e);
        match st.impulse_impact_pos {
            Some(p) => {
                let eff = fall_distance.min(p.y - e.pos.y);
                let st = liv(e);
                if eff <= 0.0 {
                    st.impulse_grace = 0;
                    st.impulse_impact_pos = None;
                } else if st.impulse_grace == 0 {
                    st.impulse_impact_pos = None;
                }
                eff
            }
            None => fall_distance,
        }
    };
    let kind = e.kind;
    let dmg = super::fall_damage(liv(e), kind, effective, multiplier);
    if dmg > 0 {
        let st = liv(e);
        st.impulse_grace = 0;
        st.impulse_impact_pos = None;
        let (small, big) = crate::entity::living::hurt::fall_sounds(kind);
        let sound = if dmg > 4 { big } else { small };
        play_entity_sound(e, ctx, sound, 1.0, 1.0);
        play_block_fall_sound(e, ctx);
        logic.hurt(e, ctx, source, dmg as f32);
        return true;
    }
    false
}

/// vanilla Entity.playSound(sound, volume, pitch) (not when silent)
pub fn play_entity_sound(e: &EntityBase, ctx: &mut Ctx, sound: &str, volume: f32, pitch: f32) {
    if e.data.bool(base::SILENT) {
        return;
    }
    let src = crate::entity::living::hurt::sound_source(e.kind);
    ctx.play_sound(None, e.pos, sound, src, volume, pitch);
}

/// vanilla LivingEntity.playBlockFallSound (SoundType fall sound of the block below)
pub fn play_block_fall_sound(e: &EntityBase, ctx: &mut Ctx) {
    if e.data.bool(base::SILENT) {
        return;
    }
    let p = BlockPos::new(floor(e.pos.x), floor(e.pos.y - 0.20000000298023224), floor(e.pos.z));
    let state = ctx.block_state(p);
    if state.is_air() {
        return;
    }
    if let Some((sound, vol, pitch)) = block_fall_sound(state) {
        play_entity_sound(e, ctx, &sound, vol * 0.5, pitch * 0.75);
    }
}

/// The SoundType fall sound of a block (derived from its place sound: vanilla SoundTypes name
/// their events `block.<type>.{break,step,place,hit,fall}`).
pub fn block_fall_sound(state: BlockState) -> Option<(String, f32, f32)> {
    let &(place, vol, pitch) = crate::block::classes::BLOCK_PLACE_SOUND.get(state.block().0 as usize)?;
    let fall = place.strip_suffix(".place").map(|p| format!("{p}.fall"))?;
    mc_data::registries::SOUND_EVENT.id_of(&fall)?;
    Some((fall, vol, pitch))
}

/// vanilla LivingEntity.checkFallDamage → Entity.checkFallDamage (fallOn) for a living entity.
pub fn living_check_fall_damage(
    e: &mut EntityBase,
    logic: &mut dyn EntityLogic,
    ctx: &mut Ctx,
    ya: f64,
    on_state: BlockState,
    pos: BlockPos,
) {
    if !e.in_water() {
        update_fluid_interaction(e, logic, ctx);
    }
    let on_ground = e.on_ground;
    if on_ground && e.fall_distance > 0.0 {
        let st = liv(e);
        let power = st.attributes.value(attr::SAFE_FALL_DISTANCE);
        let power = (floor(e.fall_distance + 1.0E-6 - power) as f64).max(0.0);
        if power > 0.0 && !on_state.is_air() {
            let (mut x, y, mut z) = (e.pos.x, e.pos.y, e.pos.z);
            let bp = e.block_position();
            if pos.x != bp.x || pos.z != bp.z {
                let xd = x - pos.x as f64 - 0.5;
                let zd = z - pos.z as f64 - 0.5;
                let m = xd.abs().max(zd.abs());
                x = pos.x as f64 + 0.5 + xd / m * 0.5;
                z = pos.z as f64 + 0.5 + zd / m * 0.5;
            }
            let scale = (0.20000000298023224 + power / 15.0).min(2.5);
            let count = (150.0 * scale) as i32;
            crate::combat::packets::send_block_particles(ctx, on_state, Vec3::new(x, y, z), count, 0.15000000596046448);
        }
    }
    // vanilla Entity.checkFallDamage
    if !e.in_water() && ya < 0.0 {
        e.fall_distance -= ya as f32 as f64;
    }
    if e.on_ground {
        if e.fall_distance > 0.0 {
            let fd = e.fall_distance;
            behaviour(on_state.block()).fall_on(ctx, on_state, pos, EntityRef::Entity(e), fd);
            apply_pending(e, logic, ctx);
        }
        motion::reset_fall_distance(e);
        if let Some(st) = e.living.as_deref_mut() {
            st.last_climbable_pos = None;
        }
    }
}

/// vanilla Entity.updateFluidInteraction for a living entity.
pub fn update_fluid_interaction(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) -> bool {
    let bb = e.bb();
    let eye = (floor(e.pos.x), e.eye_y(), floor(e.pos.z));
    let pushed = logic.is_pushed_by_fluid(e);
    let first_tick = e.first_tick;
    let nether = ctx.level.name == "minecraft:the_nether";
    let delta = e.delta;
    let st = liv(e);
    let any = st.fluid.update(&*ctx.level, &bb, eye, !pushed);
    let in_water = st.fluid.in_fluid(Fluid::Water);
    let in_lava = st.fluid.in_fluid(Fluid::Lava);
    let was = st.was_touching_water;
    st.was_touching_water = in_water;
    let mut d = delta;
    if pushed {
        if in_water {
            d = st.fluid.apply_current(Fluid::Water, d, fluid::WATER_FLOW_SCALE, false);
        }
        if in_lava {
            let scale = if nether { fluid::LAVA_FAST_FLOW_SCALE } else { fluid::LAVA_SLOW_FLOW_SCALE };
            d = st.fluid.apply_current(Fluid::Lava, d, scale, false);
        }
    }
    e.delta = d;
    if in_water {
        motion::reset_fall_distance(e);
        if !was && !first_tick {
            // vanilla doWaterSplashEffect (no controlling passenger: volume modifier 0.2);
            // splash and high-speed splash are both GENERIC_SPLASH for mobs
            let m = e.delta;
            let speed = (((m.x * m.x * 0.2 + m.y * m.y + m.z * m.z * 0.2).sqrt() as f32) * 0.2).min(1.0);
            let pitch = 1.0 + (liv_random_float(e) - liv_random_float(e)) * 0.4;
            play_entity_sound(e, ctx, "minecraft:entity.generic.splash", speed, pitch);
        }
    }
    any
}

/// vanilla isInLava
pub fn in_lava(e: &EntityBase) -> bool {
    !e.first_tick && e.living.as_deref().is_some_and(|l| l.in_lava_raw())
}

/// vanilla Entity.isInWall
pub fn is_in_wall(e: &EntityBase, ctx: &Ctx) -> bool {
    if e.no_physics {
        return false;
    }
    let w = (e.dims()[0] * 0.8) as f64;
    let eye = e.eye_pos();
    let b = Aabb::new(eye.x - w / 2.0, eye.y - 1.0E-6 / 2.0, eye.z - w / 2.0, eye.x + w / 2.0, eye.y + 1.0E-6 / 2.0, eye.z + w / 2.0);
    for x in floor(b.min[0])..=floor(b.max[0]) {
        for y in floor(b.min[1])..=floor(b.max[1]) {
            for z in floor(b.min[2])..=floor(b.max[2]) {
                let p = BlockPos::new(x, y, z);
                let s = ctx.block_state(p);
                if s.is_air() || !s.physical().suffocating {
                    continue;
                }
                let shape = crate::block::collision_shape(s, p, &Default::default());
                if shape.intersects(&b) {
                    return true;
                }
            }
        }
    }
    false
}

/// vanilla LivingEntity.baseTick (+ Entity.baseTick) on the server.
pub fn living_base_tick(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    // vanilla LivingEntity.baseTick: swingState.tick()
    liv(e).swing_state.tick();
    // ---- Entity.baseTick
    if e.boarding_cooldown > 0 {
        e.boarding_cooldown -= 1;
    }
    // vanilla handlePortal (processPortalCooldown + the portal process)
    crate::entity::portal::handle_entity_portal(ctx, e);
    e.was_in_powder_snow = e.in_powder_snow;
    e.in_powder_snow = false;
    let eye_in_water = liv(e).fluid.eye_in(Fluid::Water);
    liv(e).was_eye_in_water = eye_in_water;
    update_fluid_interaction(e, logic, ctx);
    if e.remaining_fire_ticks > 0 {
        if e.kind.properties().fire_immune {
            e.remaining_fire_ticks = e.remaining_fire_ticks.min(0);
        } else {
            if e.remaining_fire_ticks % 20 == 0 && !in_lava(e) {
                logic.hurt(e, ctx, &DamageSource::of("minecraft:on_fire"), 1.0);
            }
            e.remaining_fire_ticks -= 1;
        }
    }
    if in_lava(e) {
        e.fall_distance *= 0.5;
    }
    // vanilla checkBelowWorld → LivingEntity.onBelowWorld: hurt(fellOutOfWorld, 4)
    if e.pos.y < (ctx.level.dim.min_y - 64) as f64 {
        logic.hurt(e, ctx, &DamageSource::of("minecraft:out_of_world"), 4.0);
    }
    let on_fire = e.remaining_fire_ticks > 0;
    crate::entity::set_shared_flag(e, 0, on_fire);
    e.first_tick = false;
    // ---- LivingEntity.baseTick
    if e.is_alive_living() {
        if is_in_wall(e, ctx) {
            logic.hurt(e, ctx, &DamageSource::of("minecraft:in_wall"), 1.0);
        }
        let eye_block = BlockPos::new(floor(e.pos.x), floor(e.eye_y()), floor(e.pos.z));
        let kind = e.kind;
        if liv(e).fluid.eye_in(Fluid::Water) && ctx.block_state(eye_block).block().name() != "minecraft:bubble_column" {
            let can_drown =
                !(super::entity_has_tag(kind, "minecraft:can_breathe_under_water") || effects::has_water_breathing(&liv(e).effects));
            if can_drown {
                let air = e.data.int(base::AIR_SUPPLY);
                let air = super::decrease_air(liv(e), air);
                e.data.set(base::AIR_SUPPLY, DataValue::Int(air));
                if air <= -20 {
                    e.data.set(base::AIR_SUPPLY, DataValue::Int(0));
                    crate::combat::packets::broadcast_entity_event(e, 67);
                    logic.hurt(e, ctx, &DamageSource::of("minecraft:drown"), 2.0);
                }
            } else {
                let air = e.data.int(base::AIR_SUPPLY);
                if air < super::MAX_AIR && effects::should_effects_refill_air(&liv(e).effects) {
                    e.data.set(base::AIR_SUPPLY, DataValue::Int(super::increase_air(air)));
                }
            }
        } else {
            let air = e.data.int(base::AIR_SUPPLY);
            if air < super::MAX_AIR {
                e.data.set(base::AIR_SUPPLY, DataValue::Int(super::increase_air(air)));
            }
        }
        let bp = e.block_position();
        let st = liv(e);
        if st.last_pos != Some(bp) {
            // vanilla onChangedBlock → enchantment location effects (agent C)
            st.last_pos = Some(bp);
        }
    }
    let tick_count = e.tick_count;
    {
        let st = liv(e);
        if st.hurt_time > 0 {
            st.hurt_time -= 1;
        }
        if st.damage_cooldown_time > 0 {
            st.damage_cooldown_time -= 1;
        }
    }
    if e.is_dead_or_dying() {
        tick_death(e, ctx);
    }
    {
        let st = liv(e);
        if st.last_hurt_by_player_memory_time > 0 {
            st.last_hurt_by_player_memory_time -= 1;
        } else {
            st.last_hurt_by_player = None;
        }
    }
    // lastHurtMob / lastHurtByMob liveness
    let (hurt_mob, by_mob) = {
        let st = liv(e);
        (st.last_hurt_mob, st.last_hurt_by_mob)
    };
    if let Some(id) = hurt_mob
        && !crate::combat::is_alive_id(ctx, id)
    {
        liv(e).last_hurt_mob = None;
    }
    if let Some((id, _)) = by_mob {
        let ts = liv(e).last_hurt_by_mob_timestamp;
        if !crate::combat::is_alive_id(ctx, id) || tick_count - ts > 100 {
            liv(e).set_last_hurt_by_mob(None, tick_count);
        }
    }
    tick_effects(e, logic, ctx);
    let head = e.y_head_rot;
    let st = liv(e);
    st.y_head_rot_o = head;
    st.y_body_rot_o = st.y_body_rot;
}

/// vanilla tickDeath: after 20 ticks the poof event and removal.
pub fn tick_death(e: &mut EntityBase, _ctx: &mut Ctx) {
    let st = liv(e);
    st.death_time += 1;
    if st.death_time >= 20 && e.removed.is_none() {
        crate::combat::packets::broadcast_entity_event(e, 60);
        e.removed = Some(crate::entity::RemovalReason::Killed);
    }
}

/// vanilla tickEffects for a mob (+ the effect side effects).
pub fn tick_effects(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    if liv(e).effects.is_empty() {
        return;
    }
    let tick_count = e.tick_count;
    let health = e.health();
    let inverted = super::entity_has_tag(e.kind, "minecraft:inverted_healing_and_harm");
    let actions = liv(e).tick_effects(tick_count, health, inverted);
    for a in actions {
        match a {
            EffectAction::Heal(v) => heal(e, v),
            EffectAction::Hurt(t, v) => {
                logic.hurt(e, ctx, &DamageSource::of(t), v);
            }
            EffectAction::Exhaustion(_) | EffectAction::Eat(..) => {}
            EffectAction::Removed(id) => crate::combat::packets::effect_removed_for_passengers(ctx, e, id),
            EffectAction::Updated(id) => crate::combat::packets::effect_updated_for_passengers(ctx, e, id),
        }
    }
    clamp_health_after_attributes(e);
}

/// vanilla onAttributeUpdated(MAX_HEALTH) clamp for a mob.
pub fn clamp_health_after_attributes(e: &mut EntityBase) {
    if e.living.as_deref_mut().is_some_and(|l| l.take_health_clamp()) {
        let max = liv(e).max_health();
        if e.health() > max {
            e.set_health(max);
        }
    }
}

/// vanilla LivingEntity.heal
pub fn heal(e: &mut EntityBase, amount: f32) {
    let h = e.health();
    if h > 0.0 {
        e.set_health(h + amount);
    }
}

/// vanilla LivingEntity.tick's post-aiStep body rotation (tickHeadTurn).
pub fn update_body_rotation(e: &mut EntityBase, swinging: bool) {
    let xd = e.pos.x - e.old_pos.x;
    let zd = e.pos.z - e.old_pos.z;
    let side = (xd * xd + zd * zd) as f32;
    let y_rot = e.y_rot;
    let st = liv(e);
    let mut target = st.y_body_rot;
    if side > 0.0025000002 {
        let walk = (crate::physics::mth_atan2(zd, xd) as f32) * 57.295776 - 90.0;
        let diff = (crate::physics::wrap_degrees(y_rot) - walk).abs();
        target = if 95.0 < diff && diff < 265.0 { walk - 180.0 } else { walk };
    }
    if swinging {
        target = y_rot;
    }
    // vanilla tickHeadTurn
    let st = liv(e);
    let d = crate::physics::wrap_degrees(target - st.y_body_rot);
    st.y_body_rot += d * 0.3;
    let head_diff = crate::physics::wrap_degrees(y_rot - st.y_body_rot);
    let max = 50.0f32;
    if head_diff.abs() > max {
        st.y_body_rot += head_diff - head_diff.signum() * max;
    }
}
