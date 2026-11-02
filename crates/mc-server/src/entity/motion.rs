//! vanilla `Entity.move(MoverType.SELF, delta)` and the helpers it uses (supporting block,
//! fall distance, restitution, block speed factor, `moveTowardsClosestSpace`, fluid height).
//!
//! Not modelled yet (agent A): stuck-speed multipliers (cobweb/berries/powder snow), movement
//! emission (step sounds, `stepOn`), fluid pushing, `onClimbable`, the fall-damage clip through
//! FALL_DAMAGE_RESETTING blocks for moves ≥ 1 block (approximated by a block-grid traversal).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use super::{EntityBase, EntityLogic};
use crate::block::{EntityRef, behaviour, registry};
use crate::game::ctx::Ctx;
use crate::physics::collide::{self, BlockView, Collider, CollisionContext};
use crate::physics::{Aabb, floor, mth_equal, vec};

pub fn collider_for(e: &EntityBase, ctx: &Ctx) -> Collider {
    Collider {
        pos: e.pos,
        ctx: CollisionContext { entity_bottom: Some(e.bb().min[1]), descending: false, is_player: false },
        border: Some(ctx.level.border_box()),
    }
}

/// vanilla getOnPos(offset) with the main supporting block.
pub fn on_pos(e: &EntityBase, view: &dyn BlockView, offset: f32) -> BlockPos {
    if let Some(p) = e.main_supporting_block {
        if offset > 1.0E-5 {
            let below = view.block(p);
            // vanilla: (offset <= 0.5 && FENCES) || WALLS || FenceGateBlock
            let is = |tag: &str| crate::block::behaviours::tag(below, tag);
            if (offset as f64 <= 0.5 && is("minecraft:fences"))
                || is("minecraft:walls")
                || registry::is_instance(below.block(), "FenceGateBlock")
            {
                return p;
            }
            return BlockPos::new(p.x, floor(e.pos.y - offset as f64), p.z);
        }
        return p;
    }
    BlockPos::new(floor(e.pos.x), floor(e.pos.y - offset as f64), floor(e.pos.z))
}

/// vanilla getOnPosLegacy
pub fn on_pos_legacy(e: &EntityBase, view: &dyn BlockView) -> BlockPos {
    on_pos(e, view, 0.2)
}

/// vanilla checkSupportingBlock (via setOnGroundWithMovement)
fn check_supporting_block(e: &mut EntityBase, ctx: &Ctx, on_ground: bool, movement: Option<Vec3>) {
    if on_ground {
        let bb = e.bb();
        let test = Aabb::new(bb.min[0], bb.min[1] - 1.0E-6, bb.min[2], bb.max[0], bb.min[1], bb.max[2]);
        let who = collider_for(e, ctx);
        let mut found = collide::find_supporting_block(&*ctx.level, &who, &test);
        if found.is_some() || e.on_ground_no_blocks {
            e.main_supporting_block = found;
        } else if let Some(m) = movement {
            found = collide::find_supporting_block(&*ctx.level, &who, &test.moved(Vec3::new(-m.x, 0.0, -m.z)));
            e.main_supporting_block = found;
        }
        e.on_ground_no_blocks = found.is_none();
        return;
    }
    e.on_ground_no_blocks = false;
    e.main_supporting_block = None;
}

/// vanilla setOnGroundWithMovement
pub fn set_on_ground_with_movement(e: &mut EntityBase, ctx: &Ctx, on_ground: bool, horizontal: bool, movement: Vec3) {
    e.on_ground = on_ground;
    e.horizontal_collision = horizontal;
    check_supporting_block(e, ctx, on_ground, Some(movement));
}

/// Does the entity's box overlap water (vanilla `isInWater`, from the fluid height scan)?
pub fn fluid_height(e: &EntityBase, ctx: &Ctx, water: bool) -> f64 {
    // vanilla updateFluidHeightAndDoFluidPushing: blocks overlapping bb.deflate(0.001)
    let bb = e.bb().deflate(0.001);
    let (x0, x1) = (floor(bb.min[0]), floor(bb.max[0]).max(floor(bb.min[0])) + 1);
    let (y0, y1) = (floor(bb.min[1]), floor(bb.max[1]) + 1);
    let (z0, z1) = (floor(bb.min[2]), floor(bb.max[2]) + 1);
    let mut max: f64 = 0.0;
    for x in x0..x1 {
        for y in y0..y1 {
            for z in z0..z1 {
                let s = ctx.block_state(BlockPos::new(x, y, z));
                let f = s.fluid();
                let is = if water { f.kind.ends_with("water") } else { f.kind.ends_with("lava") };
                if !is {
                    continue;
                }
                let h = y as f64 + fluid_own_height(ctx, BlockPos::new(x, y, z), s) as f64;
                if h >= bb.min[1] {
                    max = max.max(h - bb.min[1]);
                }
            }
        }
    }
    max
}

/// vanilla FluidState.getHeight: 1 if the same fluid is above, else amount / 9.
fn fluid_own_height(ctx: &Ctx, pos: BlockPos, s: BlockState) -> f32 {
    let f = s.fluid();
    let above = ctx.block_state(BlockPos::new(pos.x, pos.y + 1, pos.z)).fluid();
    if !above.is_empty() && above.kind.trim_start_matches("minecraft:flowing_") == f.kind.trim_start_matches("minecraft:flowing_") {
        1.0
    } else {
        f.amount as f32 / 9.0
    }
}

/// vanilla getBlockSpeedFactor (+ LivingEntity: lerp by MOVEMENT_EFFICIENCY)
fn block_speed_factor(e: &EntityBase, ctx: &Ctx, below_offset: f32) -> f32 {
    let here = ctx.block_state(e.block_position());
    let f = registry::movement(here.block()).1;
    let n = here.block().name();
    let base = if n == "minecraft:water" || n == "minecraft:bubble_column" {
        f
    } else if f as f64 == 1.0 {
        registry::movement(ctx.block_state(on_pos(e, &*ctx.level, below_offset)).block()).1
    } else {
        f
    };
    match e.living.as_deref() {
        // vanilla Mth.lerp(float delta, float a, float b) = a + delta * (b - a)
        Some(st) => {
            let eff = st.attributes.value(crate::entity::attributes::attr::MOVEMENT_EFFICIENCY) as f32;
            base + eff * (1.0 - base)
        }
        None => base,
    }
}

/// vanilla maxUpStep for an entity (LivingEntity: STEP_HEIGHT attribute).
pub fn max_up_step(e: &EntityBase, logic: &dyn EntityLogic) -> f32 {
    match e.living.as_deref() {
        Some(st) => st.attributes.value(crate::entity::attributes::attr::STEP_HEIGHT) as f32,
        None => logic.max_up_step(),
    }
}

/// vanilla getEffectiveGravity
pub fn effective_gravity(e: &EntityBase, logic: &dyn EntityLogic) -> f64 {
    if e.is_no_gravity() {
        return 0.0;
    }
    match e.living.as_deref() {
        Some(st) => st.effective_gravity(e.delta.y),
        None => logic.default_gravity(),
    }
}

/// vanilla computeModifiedFriction
pub fn modified_friction(friction: f32, modifier: f32) -> f32 {
    (1.0 - (1.0 - friction) * modifier).clamp(0.0, 1.0)
}

/// vanilla getAirDrag (LivingEntity: AIR_DRAG_MODIFIER-adjusted)
pub fn air_drag(e: &EntityBase, logic: &dyn EntityLogic) -> f32 {
    match e.living.as_deref() {
        Some(st) => {
            let m = st.attributes.value(crate::entity::attributes::attr::AIR_DRAG_MODIFIER) as f32;
            modified_friction(if logic.omnidirectional_air_mover() { 0.91 } else { 0.98 }, m)
        }
        None => logic.air_drag(),
    }
}

/// vanilla Entity.move(MoverType.SELF, delta) for a non-player entity (living or not).
/// Block hooks (`fall_on`) that hurt the entity queue [`crate::entity::Pending`] work, which is
/// applied here right after the hook returns.
pub fn move_self(e: &mut EntityBase, logic: &mut dyn EntityLogic, ctx: &mut Ctx, delta: Vec3, below_offset: f32) {
    if e.no_physics {
        e.pos = vec::add(e.pos, delta);
        e.horizontal_collision = false;
        e.vertical_collision = false;
        e.vertical_collision_below = false;
        e.minor_horizontal_collision = false;
        return;
    }
    let mut delta = delta;
    if vec::length_sqr(e.stuck_speed_multiplier) > 1.0E-7 {
        let m = e.stuck_speed_multiplier;
        delta = Vec3::new(delta.x * m.x, delta.y * m.y, delta.z * m.z);
        e.stuck_speed_multiplier = Vec3::ZERO;
        e.delta = Vec3::ZERO;
    }
    let who = collider_for(e, ctx);
    let step = max_up_step(e, logic);
    let movement = collide::collide(&*ctx.level, &who, &e.bb(), delta, step, e.on_ground, &[]);
    let len = vec::length_sqr(movement);
    if len > 1.0E-7 || vec::length_sqr(delta) - len < 1.0E-7 {
        if e.fall_distance != 0.0 && len >= 1.0 && fall_resetting_on_path(ctx, e.pos, movement) {
            reset_fall_distance(e);
        }
        e.pos = vec::add(e.pos, movement);
    }
    let x_collision = !mth_equal(delta.x, movement.x);
    let z_collision = !mth_equal(delta.z, movement.z);
    e.horizontal_collision = x_collision || z_collision;
    // server-side simulation is authoritative for these entities (isLocalInstanceAuthoritative)
    e.vertical_collision = delta.y != movement.y;
    e.vertical_collision_below = e.vertical_collision && delta.y < 0.0;
    let below = e.vertical_collision_below;
    let horizontal = e.horizontal_collision;
    set_on_ground_with_movement(e, ctx, below, horizontal, movement);
    e.minor_horizontal_collision = false;
    let effect_pos = on_pos_legacy(e, &*ctx.level);
    let effect_state = ctx.block_state(effect_pos);
    if e.living.is_some() {
        crate::entity::living::tick::living_check_fall_damage(e, logic, ctx, movement.y, effect_state, effect_pos);
    } else {
        check_fall_damage(e, ctx, movement.y, effect_state, effect_pos);
    }
    if e.removed.is_some() {
        return;
    }
    if (delta.y.abs() > 0.0 && e.vertical_collision) || e.horizontal_collision {
        restitute_after_collisions(e, logic, ctx, effect_state, x_collision, z_collision, movement);
    }
    let f = block_speed_factor(e, ctx, below_offset) as f64;
    e.delta = Vec3::new(e.delta.x * f, e.delta.y, e.delta.z * f);
}

/// vanilla resetFallDistance
pub fn reset_fall_distance(e: &mut EntityBase) {
    e.fall_distance = 0.0;
}

/// vanilla checkFallDamage (non-living entities: fallOn hook, then reset)
fn check_fall_damage(e: &mut EntityBase, ctx: &mut Ctx, ya: f64, on_state: BlockState, pos: BlockPos) {
    let in_water = fluid_height(e, ctx, true) > 0.0;
    if !in_water && ya < 0.0 {
        e.fall_distance -= ya as f32 as f64;
    }
    if e.on_ground {
        if e.fall_distance > 0.0 {
            let fd = e.fall_distance;
            // vanilla: onState.getBlock().fallOn(level, state, pos, entity, fallDistance)
            behaviour(on_state.block()).fall_on(ctx, on_state, pos, EntityRef::Entity(e), fd);
            // non-living entities: Entity.causeFallDamage only propagates to passengers
            e.pending.clear();
        }
        e.fall_distance = 0.0;
    }
}

/// vanilla restituteMovementAfterCollisions (block bounciness, e.g. slime blocks)
fn restitute_after_collisions(
    e: &mut EntityBase,
    logic: &dyn EntityLogic,
    ctx: &Ctx,
    effect: BlockState,
    xc: bool,
    zc: bool,
    movement: Vec3,
) {
    let gravity = effective_gravity(e, logic);
    let living = e.living.is_some();
    // vanilla isSuppressingBounce (shift key: never for these entities) / getEntityBounciness
    let mut restitution = match e.living.as_deref() {
        Some(st) => st.attributes.value(crate::entity::attributes::attr::BOUNCINESS),
        None => 0.0,
    };
    let cur = e.delta;
    let mut after = cur;
    if xc {
        after = Vec3::new(-cur.x * restitution, after.y, after.z);
    }
    if zc {
        after = Vec3::new(after.x, after.y, -cur.z * restitution);
    }
    let mut bounced = restitution > 0.0 && (xc || zc);
    if e.vertical_collision {
        if e.vertical_collision_below {
            let suppress = crate::block::behaviours::tag(effect, "minecraft:suppresses_bounce");
            // vanilla getBlockBounciness: float restitution, * 0.8f for non-living entities
            let mut bb = registry::movement(effect.block()).3;
            if !living {
                bb *= 0.8f32;
            }
            restitution = if -cur.y <= gravity || suppress { 0.0 } else { restitution.max(bb as f64) };
        }
        let (comp, drag) = if restitution > 0.0 {
            let portion = movement.y / cur.y;
            bounced = true;
            (portion * gravity, lerp(portion, 1.0, air_drag(e, logic) as f64))
        } else {
            (0.0, 1.0)
        };
        after = Vec3::new(after.x, (comp - cur.y) * drag * restitution, after.z);
    }
    if bounced {
        // vanilla bounceOn (block hook, agent B) + gameEvent BOUNCE
        e.sync_position = true;
        let _ = (ctx, behaviour(effect.block()).class_name());
    }
    e.delta = after;
}

fn lerp(a: f64, b: f64, c: f64) -> f64 {
    b + a * (c - b)
}

/// Blocks crossed by the segment pos → pos + movement (vanilla clip with
/// ClipContext.Block.FALLDAMAGE_RESETTING / Fluid.WATER, approximated by traversed blocks).
fn fall_resetting_on_path(ctx: &Ctx, from: Vec3, movement: Vec3) -> bool {
    let len = vec::length_sqr(movement).sqrt().min(8.0);
    let to = vec::add(from, vec::scale(vec::normalize(movement), len));
    let steps = (len * 4.0).ceil() as i32 + 1;
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let p = Vec3::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t, from.z + (to.z - from.z) * t);
        let s = ctx.block_state(BlockPos::new(floor(p.x), floor(p.y), floor(p.z)));
        if crate::block::behaviours::tag(s, "minecraft:fall_damage_resetting") || s.fluid().kind.ends_with("water") {
            return true;
        }
    }
    false
}

/// vanilla moveTowardsClosestSpace (entity stuck inside a block)
pub fn move_towards_closest_space(e: &mut EntityBase, ctx: &Ctx, x: f64, y: f64, z: f64, random: &mut mc_worldgen::random::LegacyRandom) {
    let pos = BlockPos::new(floor(x), floor(y), floor(z));
    let d = [x - pos.x as f64, y - pos.y as f64, z - pos.z as f64];
    let mut closest_dir = Direction::Up;
    let mut closest = f64::MAX;
    for dir in [Direction::North, Direction::South, Direction::West, Direction::East, Direction::Up] {
        let n = pos.relative(dir);
        let s = ctx.block_state(n);
        if !crate::physics::shape::default_collision(s, n.x, n.y, n.z).is_full_block {
            let (axis, positive) = match dir {
                Direction::North => (2, false),
                Direction::South => (2, true),
                Direction::West => (0, false),
                Direction::East => (0, true),
                _ => (1, true),
            };
            let oriented = if positive { 1.0 - d[axis] } else { d[axis] };
            if oriented < closest {
                closest = oriented;
                closest_dir = dir;
            }
        }
    }
    let speed = random.next_float() * 0.2 + 0.1;
    let (dx, dy, dz) = closest_dir.offset();
    let scaled = vec::scale(e.delta, 0.75);
    e.delta = match closest_dir {
        Direction::West | Direction::East => Vec3::new((dx as f32 * speed) as f64, scaled.y, scaled.z),
        Direction::Up | Direction::Down => Vec3::new(scaled.x, (dy as f32 * speed) as f64, scaled.z),
        _ => Vec3::new(scaled.x, scaled.y, (dz as f32 * speed) as f64),
    };
}

/// vanilla `level.noCollision(entity, box)` for an entity.
pub fn no_collision(e: &EntityBase, ctx: &Ctx, b: &Aabb) -> bool {
    collide::no_collision(&*ctx.level, &collider_for(e, ctx), b, &[])
}
