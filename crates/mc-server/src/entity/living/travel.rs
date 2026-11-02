//! vanilla `LivingEntity.travel` (air, water, lava, flying), `jumpFromGround`, `moveRelative`,
//! climbing, and the movement part of `aiStep` for non-player living entities; plus
//! `Entity.applyEffectsFromBlocks` (stepOn, inside-block effects, fire bookkeeping).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Vec3};

use super::LivingState;
use super::fluid::{self, Fluid};
use crate::block::{EntityRef, StateExt, behaviour, registry};
use crate::entity::attributes::attr;
use crate::entity::{EntityBase, EntityLogic, effects, motion};
use crate::game::ctx::Ctx;
use crate::physics::{Aabb, floor, mth_cos, mth_sin, vec};

fn liv(e: &mut EntityBase) -> &mut LivingState {
    e.living.as_deref_mut().expect("living entity")
}
fn livr(e: &EntityBase) -> &LivingState {
    e.living.as_deref().expect("living entity")
}

/// vanilla Entity.getInputVector
pub fn input_vector(input: Vec3, speed: f32, y_rot: f32) -> Vec3 {
    let len = vec::length_sqr(input);
    if len < 1.0E-7 {
        return Vec3::ZERO;
    }
    let m = vec::scale(if len > 1.0 { vec::normalize(input) } else { input }, speed as f64);
    let s = mth_sin((y_rot * 0.017453292f32) as f64);
    let c = mth_cos((y_rot * 0.017453292f32) as f64);
    Vec3::new(m.x * c as f64 - m.z * s as f64, m.y, m.z * c as f64 + m.x * s as f64)
}

/// vanilla moveRelative
pub fn move_relative(e: &mut EntityBase, speed: f32, input: Vec3) {
    let d = input_vector(input, speed, e.y_rot);
    e.delta = vec::add(e.delta, d);
}

/// vanilla isInLiquid
pub fn in_liquid(e: &EntityBase) -> bool {
    e.in_water() || super::tick::in_lava(e)
}

/// vanilla getFluidJumpThreshold
pub fn fluid_jump_threshold(e: &EntityBase) -> f64 {
    if (e.eye_height() as f64) < 0.4 { 0.0 } else { 0.4 }
}

/// vanilla onClimbable (non-spectator living entities)
pub fn on_climbable(e: &mut EntityBase, ctx: &Ctx) -> bool {
    if let Some(c) = e.climbing_override {
        liv(e).on_climbable = c;
        return c;
    }
    let p = e.block_position();
    let r = climbable_at(ctx, p);
    let st = liv(e);
    st.on_climbable = r;
    if r {
        st.last_climbable_pos = Some(p);
    }
    r
}

/// vanilla LivingEntity.onClimbable's block test at `p` (climbable tag, or an open trapdoor
/// above a ladder with the same facing).
pub fn climbable_at(ctx: &Ctx, p: BlockPos) -> bool {
    let s = ctx.block_state(p);
    if crate::block::tags::state_has(s, "minecraft:climbable") {
        return true;
    }
    if registry::is_instance(s.block(), "TrapDoorBlock") && s.bool_prop("open") {
        let below = ctx.block_state(BlockPos::new(p.x, p.y - 1, p.z));
        if below.block().name() == "minecraft:ladder" && below.get("facing") == s.get("facing") {
            return true;
        }
    }
    false
}

/// vanilla isFree(xa, ya, za)
pub fn is_free(e: &EntityBase, ctx: &Ctx, d: Vec3) -> bool {
    let b = e.bb().moved(d);
    motion::no_collision(e, ctx, &b) && !fluid::contains_any_liquid(&*ctx.level, &b)
}

/// vanilla getBlockJumpFactor
fn block_jump_factor(e: &EntityBase, ctx: &Ctx) -> f32 {
    let here = registry::movement(ctx.block_state(e.block_position()).block()).2;
    let below = registry::movement(ctx.block_state(motion::on_pos(e, &*ctx.level, 0.500001)).block()).2;
    if here as f64 == 1.0 { below } else { here }
}

/// vanilla getJumpPower(1)
pub fn jump_power(e: &EntityBase, ctx: &Ctx) -> f32 {
    let st = livr(e);
    (st.attributes.value(attr::JUMP_STRENGTH) as f32) * block_jump_factor(e, ctx) + st.jump_boost_power()
}

/// vanilla jumpFromGround
pub fn jump_from_ground(e: &mut EntityBase, ctx: &Ctx, sprinting: bool) {
    let p = jump_power(e, ctx);
    if p <= 1.0E-5 {
        return;
    }
    let m = e.delta;
    e.delta = Vec3::new(m.x, (p as f64).max(m.y), m.z);
    if sprinting {
        let angle = e.y_rot * 0.017453292;
        e.delta = vec::add(e.delta, Vec3::new(-mth_sin(angle as f64) as f64 * 0.2, 0.0, mth_cos(angle as f64) as f64 * 0.2));
    }
    e.needs_sync = true;
}

/// vanilla getFrictionInfluencedSpeed
fn friction_influenced_speed(e: &EntityBase, block_friction: f32) -> f32 {
    let st = livr(e);
    if !e.on_ground {
        // vanilla getFlyingSpeed (no player controller): 0.02
        return 0.02;
    }
    if block_friction as f64 > 0.6 { st.speed * (0.21600002f32 / (block_friction * block_friction * block_friction)) } else { st.speed }
}

/// vanilla handleOnClimbable
fn handle_on_climbable(e: &mut EntityBase, ctx: &Ctx, delta: Vec3) -> Vec3 {
    if !on_climbable(e, ctx) {
        return delta;
    }
    motion::reset_fall_distance(e);
    let xd = delta.x.clamp(-0.15000000596046448, 0.15000000596046448);
    let zd = delta.z.clamp(-0.15000000596046448, 0.15000000596046448);
    let yd = delta.y.max(-0.15000000596046448);
    Vec3::new(xd, yd, zd)
}

/// vanilla handleRelativeFrictionAndCalculateMovement
fn relative_friction_movement(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, input: Vec3, friction: f32) -> Vec3 {
    let speed = friction_influenced_speed(e, friction);
    move_relative(e, speed, input);
    let d = e.delta;
    e.delta = handle_on_climbable(e, ctx, d);
    let d = e.delta;
    motion::move_self(e, logic, ctx, d, 0.500001);
    let mut m = e.delta;
    let jumping = livr(e).jumping;
    if (e.horizontal_collision || jumping) && on_climbable(e, ctx) {
        m = Vec3::new(m.x, super::CLIMBING_VERTICAL_SPEED, m.z);
    }
    m
}

/// vanilla getFluidFallingAdjustedMovement
fn fluid_falling_adjusted(base_gravity: f64, falling: bool, sprinting: bool, m: Vec3) -> Vec3 {
    if base_gravity != 0.0 && !sprinting {
        let yd = if falling && (m.y - 0.005).abs() >= 0.003 && (m.y - base_gravity / 16.0).abs() < 0.003 {
            -0.003
        } else {
            m.y - base_gravity / 16.0
        };
        return Vec3::new(m.x, yd, m.z);
    }
    m
}

/// vanilla jumpOutOfFluid
fn jump_out_of_fluid(e: &mut EntityBase, ctx: &Ctx, old_y: f64) {
    let m = e.delta;
    if e.horizontal_collision && is_free(e, ctx, Vec3::new(m.x, m.y + 0.6000000238418579 - e.pos.y + old_y, m.z)) {
        e.delta = Vec3::new(m.x, 0.30000001192092896, m.z);
    }
}

/// vanilla LivingEntity.travel (no fall flying; ridden travel is the vehicle's).
pub fn travel(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, input: Vec3, sprinting: bool) {
    let here = ctx.block_state(e.block_position());
    let stand_on_fluid = false; // vanilla canStandOnFluid (striders: agent A follow-up)
    if in_liquid(e) && logic.is_affected_by_fluids() && !stand_on_fluid {
        let _ = here;
        travel_in_fluid(e, logic, ctx, input, sprinting);
    } else {
        travel_in_air(e, logic, ctx, input);
    }
}

/// vanilla travelInAir
fn travel_in_air(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, input: Vec3) {
    let below = motion::on_pos(e, &*ctx.level, 0.500001);
    let block_friction = if e.on_ground {
        let f = registry::movement(ctx.block_state(below).block()).0;
        motion::modified_friction(f, livr(e).attributes.value(attr::FRICTION_MODIFIER) as f32)
    } else {
        1.0
    };
    let m = relative_friction_movement(e, logic, ctx, input, block_friction);
    let mut my = m.y;
    if let Some(amp) = livr(e).effects.amplifier(effects::id::LEVITATION) {
        my += (0.05 * (amp + 1) as f64 - m.y) * 0.2;
    } else {
        my -= motion::effective_gravity(e, logic);
    }
    if livr(e).discard_friction {
        e.delta = Vec3::new(m.x, my, m.z);
        return;
    }
    let drag_mod = livr(e).attributes.value(attr::AIR_DRAG_MODIFIER) as f32;
    let air_drag = motion::modified_friction(0.91, drag_mod);
    let friction = block_friction * air_drag;
    let vertical = if logic.omnidirectional_air_mover() { air_drag } else { motion::modified_friction(0.98, drag_mod) };
    e.delta = Vec3::new(m.x * friction as f64, my * vertical as f64, m.z * friction as f64);
}

/// vanilla travelInFluid
fn travel_in_fluid(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, input: Vec3, sprinting: bool) {
    let falling = e.delta.y <= 0.0;
    let old_y = e.pos.y;
    let g = motion::effective_gravity(e, logic);
    if e.in_water() {
        // vanilla travelInWater
        let mut slow = if sprinting { 0.9f32 } else { 0.8 };
        let mut speed = 0.02f32;
        let mut ww = livr(e).attributes.value(attr::WATER_MOVEMENT_EFFICIENCY) as f32;
        if !e.on_ground {
            ww *= 0.5;
        }
        if ww > 0.0 {
            slow += (0.54600006 - slow) * ww;
            speed = 0.02 + (livr(e).speed - 0.02) * ww;
        }
        if livr(e).effects.has(effects::id::DOLPHINS_GRACE) {
            slow = 0.96;
        }
        move_relative(e, speed, input);
        let d = e.delta;
        motion::move_self(e, logic, ctx, d, 0.500001);
        let mut m = e.delta;
        if e.horizontal_collision && on_climbable(e, ctx) {
            m = Vec3::new(m.x, super::CLIMBING_VERTICAL_SPEED, m.z);
        }
        let m = Vec3::new(m.x * slow as f64, m.y * 0.800000011920929, m.z * slow as f64);
        e.delta = fluid_falling_adjusted(g, falling, sprinting, m);
        jump_out_of_fluid(e, ctx, old_y);
    } else {
        // vanilla travelInLava
        move_relative(e, 0.02, input);
        let d = e.delta;
        motion::move_self(e, logic, ctx, d, 0.500001);
        if livr(e).fluid.height(Fluid::Lava) <= fluid_jump_threshold(e) {
            let d = e.delta;
            e.delta = Vec3::new(d.x * 0.5, d.y * 0.800000011920929, d.z * 0.5);
            let d = e.delta;
            e.delta = fluid_falling_adjusted(g, falling, sprinting, d);
        } else {
            e.delta = vec::scale(e.delta, 0.5);
        }
        if g != 0.0 {
            e.delta = vec::add(e.delta, Vec3::new(0.0, -g / 4.0, 0.0));
        }
        jump_out_of_fluid(e, ctx, old_y);
    }
}

/// vanilla travelFlying(input, speed) (flying mobs: blazes, ghasts, bats, allays…)
pub fn travel_flying(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, input: Vec3, water: f32, lava: f32, air: f32) {
    let (speed, drag) = if e.in_water() {
        (water, 0.800000011920929)
    } else if super::tick::in_lava(e) {
        (lava, 0.5)
    } else {
        (air, 0.9100000262260437)
    };
    move_relative(e, speed, input);
    let d = e.delta;
    motion::move_self(e, logic, ctx, d, 0.500001);
    e.delta = vec::scale(e.delta, drag);
}

/// The jump part of vanilla LivingEntity.aiStep.
pub fn ai_step_jump(e: &mut EntityBase, ctx: &Ctx, logic: &dyn EntityLogic, sprinting: bool) {
    let jumping = livr(e).jumping;
    if jumping && logic.is_affected_by_fluids() {
        let lava = super::tick::in_lava(e);
        let h = if lava { livr(e).fluid.height(Fluid::Lava) } else { livr(e).fluid.height(Fluid::Water) };
        let in_water_h = e.in_water() && h > 0.0;
        let thr = fluid_jump_threshold(e);
        // jumpInLiquid(WATER) / jumpInLiquid(LAVA): the same +0.04 impulse
        if in_water_h && (!e.on_ground || h > thr) {
            e.delta = vec::add(e.delta, Vec3::new(0.0, 0.03999999910593033, 0.0));
        } else if lava && (!e.on_ground || livr(e).fluid.height(Fluid::Lava) > thr) {
            // jumpInLiquid(LAVA) (MagmaCube overrides it)
            if !logic.custom_jump_in_lava(e) {
                e.delta = vec::add(e.delta, Vec3::new(0.0, 0.03999999910593033, 0.0));
            }
        } else if (e.on_ground || (in_water_h && h <= thr)) && livr(e).no_jump_delay == 0 {
            if !logic.custom_jump_from_ground(e, ctx) {
                jump_from_ground(e, ctx, sprinting);
            }
            liv(e).no_jump_delay = 10;
        }
    } else {
        liv(e).no_jump_delay = 0;
    }
}

/// The pre-AI part of vanilla LivingEntity.aiStep (jump delay, tiny-movement zeroing,
/// applyInput).
pub fn ai_step_pre(e: &mut EntityBase) {
    let st = liv(e);
    if st.no_jump_delay > 0 {
        st.no_jump_delay -= 1;
    }
    let m = e.delta;
    let mut d = m;
    if m.x.abs() < 0.003 {
        d.x = 0.0;
    }
    if m.z.abs() < 0.003 {
        d.z = 0.0;
    }
    if m.y.abs() < 0.003 {
        d.y = 0.0;
    }
    e.delta = d;
    let st = liv(e);
    st.xxa *= 0.98;
    st.zza *= 0.98;
}

/// The post-AI part of vanilla LivingEntity.aiStep: jump, travel, block effects, freezing,
/// entity pushing. `effective_ai` = vanilla isEffectiveAi (false for `NoAI` mobs, which never
/// travel: `canSimulateMovement() && isEffectiveAi()` guards `travel(input)` — verified in the
/// 26.3 bytecode, the decompiled source drops the second condition).
pub fn ai_step_post(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, sprinting: bool, effective_ai: bool) {
    ai_step_jump(e, ctx, logic, sprinting);
    let input = {
        let st = livr(e);
        Vec3::new(st.xxa as f64, st.yya as f64, st.zza as f64)
    };
    let st = livr(e);
    if st.effects.has(effects::id::SLOW_FALLING) || st.effects.has(effects::id::LEVITATION) {
        motion::reset_fall_distance(e);
    }
    if effective_ai {
        travel(e, logic, ctx, input, sprinting);
    }
    apply_effects_from_blocks(e, logic, ctx);
    super::tick::apply_pending(e, logic, ctx);
    // vanilla freezing: ticksFrozen decay (powder snow FREEZE is applied by the block hook)
    let frozen = e.data.int(crate::entity::data::base::TICKS_FROZEN);
    if !e.in_powder_snow || !can_freeze(e) {
        e.data.set(crate::entity::data::base::TICKS_FROZEN, crate::entity::DataValue::Int((frozen - 2).max(0)));
    }
    update_frost_modifier(e, ctx);
    if e.tick_count % 40 == 0 && is_fully_frozen(e) && can_freeze(e) {
        logic.hurt(e, ctx, &crate::entity::damage::DamageSource::of("minecraft:freeze"), 1.0);
    }
    push_entities(e, logic, ctx);
    // vanilla: isSensitiveToWater() && isInWaterOrRain() → drown damage
    if logic.is_sensitive_to_water() && (e.in_water() || is_in_rain(e, ctx)) {
        logic.hurt(e, ctx, &crate::entity::damage::DamageSource::of("minecraft:drown"), 1.0);
    }
}

/// vanilla getTicksRequiredToFreeze (140)
pub const TICKS_TO_FREEZE: i32 = 140;

fn can_freeze(e: &EntityBase) -> bool {
    // vanilla LivingEntity.canFreeze: not spectator, not FREEZE_IMMUNE_ENTITY_TYPES, and no
    // armor item in FREEZE_IMMUNE_WEARABLES (leather armor) — armor check via item tags
    if super::entity_has_tag(e.kind, "minecraft:freeze_immune_entity_types") {
        return false;
    }
    let st = livr(e);
    !crate::combat::items::Slot::ALL
        .iter()
        .filter(|s| s.is_armor())
        .any(|s| crate::combat::items::has_tag(st.item(*s), "minecraft:freeze_immune_wearables"))
}

fn is_fully_frozen(e: &EntityBase) -> bool {
    e.data.int(crate::entity::data::base::TICKS_FROZEN) >= TICKS_TO_FREEZE
}

/// vanilla removeFrost + tryAddFrost
fn update_frost_modifier(e: &mut EntityBase, ctx: &Ctx) {
    let frozen = e.data.int(crate::entity::data::base::TICKS_FROZEN);
    let on_air = ctx.block_state(motion::on_pos_legacy(e, &*ctx.level)).is_air();
    let st = liv(e);
    if st.attributes.has_modifier(attr::MOVEMENT_SPEED, super::POWDER_SNOW_MODIFIER_ID) {
        st.attributes.remove_modifier(attr::MOVEMENT_SPEED, super::POWDER_SNOW_MODIFIER_ID);
    }
    if !on_air && frozen > 0 && st.attributes.instance_mut(attr::MOVEMENT_SPEED).is_some() {
        // vanilla getPercentFrozen = min(ticksFrozen, required) / required
        let pct = frozen.min(TICKS_TO_FREEZE) as f32 / TICKS_TO_FREEZE as f32;
        let amount = (-0.05f32 * pct) as f64;
        st.attributes.add_transient(
            attr::MOVEMENT_SPEED,
            crate::entity::attributes::Modifier::new(super::POWDER_SNOW_MODIFIER_ID, amount, crate::entity::attributes::Op::AddValue),
        );
    }
}

/// vanilla Entity.applyEffectsFromBlocks (server): stepOn, inside-block effects along the
/// tick's movement, rain extinguishing, fire bookkeeping.
pub fn apply_effects_from_blocks(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    if e.removed.is_some() || e.no_physics {
        return;
    }
    if e.on_ground {
        let p = motion::on_pos_legacy(e, &*ctx.level);
        let s = ctx.block_state(p);
        behaviour(s.block()).step_on(ctx, p, s, EntityRef::Entity(e));
        super::tick::apply_pending(e, logic, ctx);
    }
    // vanilla isOnFire (server): !fireImmune && remainingFireTicks > 0; isFreezing: ticksFrozen > 0
    let fire_immune = e.kind.properties().fire_immune;
    let on_fire = |e: &EntityBase| !fire_immune && e.remaining_fire_ticks > 0;
    let was_on_fire = on_fire(e);
    let freezing = |e: &EntityBase| e.data.int(crate::entity::data::base::TICKS_FROZEN) > 0;
    let was_freezing = freezing(e);
    let prev_fire = e.remaining_fire_ticks;
    check_inside_blocks(e, logic, ctx, e.old_pos, e.pos);
    if is_in_rain(e, ctx) {
        e.remaining_fire_ticks = e.remaining_fire_ticks.min(0);
    }
    if (was_on_fire && !on_fire(e)) || (was_freezing && !freezing(e)) {
        // vanilla playEntityOnFireExtinguishedSound
        let r = e.living.as_deref_mut().map(|l| (l.random.next_float(), l.random.next_float())).unwrap_or((0.0, 0.0));
        let src = super::hurt::sound_source(e.kind);
        ctx.play_sound(None, e.pos, "minecraft:entity.generic.extinguish_fire", src, 0.7, 1.6 + (r.0 - r.1) * 0.4);
    }
    let ignited = e.remaining_fire_ticks > prev_fire;
    if !on_fire(e) && !ignited {
        // vanilla setRemainingFireTicks(-getFireImmuneTicks()): Entity.getFireImmuneTicks is 0
        // (only players override it, with 20)
        e.remaining_fire_ticks = 0;
    }
}

/// vanilla isInRain (rain at the block position or at the box top)
pub fn is_in_rain(e: &EntityBase, ctx: &Ctx) -> bool {
    if !ctx.level.is_raining() {
        return false;
    }
    let p = e.block_position();
    let top = BlockPos::new(p.x, floor(e.bb().max[1]), p.z);
    ctx.is_raining_at(p) || ctx.is_raining_at(top)
}

/// vanilla `BlockState.getEntityInsideCollisionShape` tested against an entity box: the full
/// block by default; cauldrons use their filled shapes, the end portal and tripwire their
/// outline (powder snow's collision-or-full-block shape is taken as the full block).
pub fn inside_shape_intersects(s: mc_data::BlockState, p: BlockPos, bb: &Aabb) -> bool {
    let cell = |x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64| {
        Aabb::new(p.x as f64 + x0, p.y as f64 + y0, p.z as f64 + z0, p.x as f64 + x1, p.y as f64 + y1, p.z as f64 + z1)
    };
    match s.block().name() {
        "minecraft:end_portal" | "minecraft:tripwire" => crate::block::shapes::outline_shape(s, p).intersects(bb),
        name @ ("minecraft:lava_cauldron" | "minecraft:water_cauldron" | "minecraft:powder_snow_cauldron") => {
            // AbstractCauldronBlock.SHAPE ∪ Block.column(12, 4, top): lava 15, layered 6 + 3 * level
            let top = if name == "minecraft:lava_cauldron" { 15.0 } else { 6.0 + 3.0 * crate::block::props::LEVEL.int(s) as f64 };
            crate::block::shapes::outline_shape(s, p).intersects(bb)
                || cell(2.0 / 16.0, 4.0 / 16.0, 2.0 / 16.0, 14.0 / 16.0, top / 16.0, 14.0 / 16.0).intersects(bb)
        }
        _ => cell(0.0, 0.0, 0.0, 1.0, 1.0, 1.0).intersects(bb),
    }
}

/// vanilla Entity.checkInsideBlocks (approximation: blocks overlapping the box swept from
/// `from` to `to`, each visited once, x/y/z order; vanilla walks them along the path).
pub fn check_inside_blocks(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, from: Vec3, to: Vec3) {
    let [w, h, _] = e.dims();
    let target = Aabb::for_entity(to, w, h).deflate(9.999999747378752E-6);
    let start = Aabb::for_entity(from, w, h).deflate(9.999999747378752E-6);
    let swept = Aabb::new(
        start.min[0].min(target.min[0]),
        start.min[1].min(target.min[1]),
        start.min[2].min(target.min[2]),
        start.max[0].max(target.max[0]),
        start.max[1].max(target.max[1]),
        start.max[2].max(target.max[2]),
    );
    let mut lava = false;
    let mut water = false;
    let mut fires: Vec<f32> = Vec::new();
    let mut visited = 0;
    'outer: for x in floor(swept.min[0])..=floor(swept.max[0]) {
        for y in floor(swept.min[1])..=floor(swept.max[1]) {
            for z in floor(swept.min[2])..=floor(swept.max[2]) {
                visited += 1;
                if visited > 4096 || !e.is_alive_living() {
                    break 'outer;
                }
                let p = BlockPos::new(x, y, z);
                let s = ctx.block_state(p);
                if s.is_air() {
                    continue;
                }
                if inside_shape_intersects(s, p, &swept) {
                    if let Some(d) = crate::block::behaviours::fire::fire_damage(s) {
                        fires.push(d);
                    }
                    behaviour(s.block()).entity_inside(s, ctx, p, EntityRef::Entity(e));
                    super::tick::apply_pending(e, logic, ctx);
                }
                let f = s.fluid();
                if !f.is_empty() {
                    let top = y as f64 + fluid::height(&*ctx.level, p, s) as f64;
                    if swept.min[1] < top {
                        match fluid::fluid_of(s) {
                            Some(Fluid::Lava) => lava = true,
                            Some(Fluid::Water) => water = true,
                            None => {}
                        }
                    }
                }
            }
        }
    }
    // vanilla StepBasedCollector order: CLEAR_FREEZE, FIRE_IGNITE (+ inFire damage),
    // LAVA_IGNITE (+ lavaHurt), EXTINGUISH
    if !fires.is_empty() && e.removed.is_none() {
        e.data.set(crate::entity::data::base::TICKS_FROZEN, crate::entity::DataValue::Int(0));
        let in_fire = crate::entity::damage::DamageSource::of("minecraft:in_fire");
        // ItemEntity.fireImmune: the stack resists fire damage
        let item_immune = logic
            .as_any()
            .downcast_ref::<crate::entity::types::item::ItemEntity>()
            .is_some_and(|it| !crate::combat::equipment::can_be_hurt_by(&it.item, &in_fire));
        let immune = e.kind.properties().fire_immune || item_immune;
        e.remaining_fire_ticks = crate::block::behaviours::fire::fire_ignite(e.remaining_fire_ticks, immune, false, ctx);
        for d in fires {
            if e.removed.is_some() {
                break;
            }
            logic.hurt(e, ctx, &in_fire, d);
        }
    }
    if lava && e.removed.is_none() {
        e.data.set(crate::entity::data::base::TICKS_FROZEN, crate::entity::DataValue::Int(0));
        if !e.kind.properties().fire_immune && e.remaining_fire_ticks < 15 * 20 {
            e.remaining_fire_ticks = 15 * 20;
        }
        super::tick::lava_hurt(e, logic, ctx);
    }
    if water {
        e.remaining_fire_ticks = e.remaining_fire_ticks.min(0);
    }
}

/// vanilla LivingEntity.pushEntities (+ cramming damage)
pub fn push_entities(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx) {
    let bb = e.bb();
    let me = e.id;
    let mut list: Vec<crate::entity::Handle> = Vec::new();
    ctx.level.entities.query(&bb, |h, o| {
        if o.base.id != me && o.logic.is_pushable(&o.base) {
            list.push(h);
        }
        true
    });
    let players: Vec<usize> = ctx
        .level_players()
        .filter(|&i| {
            let p = &ctx.players[i];
            !p.is_spectator() && p.health > 0.0 && p.bounding_box().intersects(&bb)
        })
        .collect();
    let total = list.len() + players.len();
    if total == 0 {
        return;
    }
    let max_cramming = ctx.rule_int("minecraft:max_entity_cramming");
    if max_cramming > 0 && total as i32 > max_cramming - 1 && liv(e).random.next_int_bound(4) == 0 {
        let count = list.iter().filter(|h| ctx.level.entities.get(**h).is_some_and(|o| o.base.vehicle.is_none())).count() + players.len();
        if count as i32 > max_cramming - 1 {
            logic.hurt(e, ctx, &crate::entity::damage::DamageSource::of("minecraft:cramming"), 6.0);
        }
    }
    for h in list {
        // vanilla doPush(entity): subclass part (IronGolem targeting) then entity.push(this)
        let Some((oid, okind)) = ctx.level.entities.get(h).map(|o| (o.base.id, o.base.kind)) else { continue };
        logic.on_push(e, ctx, oid, okind);
        let Some(mut o) = ctx.level.entities.take(h) else { continue };
        push_pair(e, &mut o.base);
        // vanilla entity.push(this) subclass part (cube mobs hurt a pushing iron golem)
        o.logic.pushed_by(&mut o.base, ctx, e, logic);
        ctx.level.entities.put_back(h, o);
    }
    for i in players {
        // vanilla Entity.push(entity): the player is pushed by the server only through
        // `hurtMarked`; mcrs moves the mob away (player impulses are client-side)
        let ppos = ctx.players[i].pos;
        push_from(e, ppos);
    }
}

/// vanilla Entity.push(Entity) for two non-passenger entities (noPhysics ignored).
pub fn push_pair(a: &mut EntityBase, b: &mut EntityBase) {
    if a.no_physics || b.no_physics || a.vehicle.is_some() || b.vehicle.is_some() {
        return;
    }
    let mut xa = b.pos.x - a.pos.x;
    let mut za = b.pos.z - a.pos.z;
    let mut dd = xa.abs().max(za.abs());
    if dd >= 0.009999999776482582 {
        dd = dd.sqrt();
        xa /= dd;
        za /= dd;
        let mut pow = 1.0 / dd;
        if pow > 1.0 {
            pow = 1.0;
        }
        xa *= pow;
        za *= pow;
        xa *= 0.05000000074505806;
        za *= 0.05000000074505806;
        a.delta = vec::add(a.delta, Vec3::new(-xa, 0.0, -za));
        a.needs_sync = true;
        b.delta = vec::add(b.delta, Vec3::new(xa, 0.0, za));
        b.needs_sync = true;
    }
}

fn push_from(a: &mut EntityBase, other: Vec3) {
    let mut xa = other.x - a.pos.x;
    let mut za = other.z - a.pos.z;
    let mut dd = xa.abs().max(za.abs());
    if dd >= 0.009999999776482582 {
        dd = dd.sqrt();
        xa /= dd;
        za /= dd;
        let pow = (1.0 / dd).min(1.0);
        xa *= pow * 0.05000000074505806;
        za *= pow * 0.05000000074505806;
        a.delta = vec::add(a.delta, Vec3::new(-xa, 0.0, -za));
        a.needs_sync = true;
    }
}

/// A state helper for callers (`FluidState` of a block).
pub fn fluid_at(ctx: &Ctx, p: BlockPos) -> BlockState {
    ctx.block_state(p)
}
