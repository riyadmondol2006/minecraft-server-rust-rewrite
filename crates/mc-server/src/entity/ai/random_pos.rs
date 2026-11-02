//! vanilla `RandomPos`, `DefaultRandomPos`, `LandRandomPos`, `GoalUtils`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::types::{BlockPos, Vec3};

use super::Mob;
use super::nav::navigation::Navigation;
use crate::entity::EntityBase;
use crate::game::ctx::Ctx;
use crate::physics::{floor, mth_atan2};

/// Position weight (vanilla `getWalkTargetValue`).
pub type Weight<'a> = &'a dyn Fn(&Ctx, BlockPos) -> f64;

/// vanilla RandomPos.generateRandomDirection
pub fn random_direction(e: &mut EntityBase, h: i32, v: i32) -> BlockPos {
    let r = &mut e.liv().random;
    let x = r.next_int_bound(2 * h + 1) - h;
    let y = r.next_int_bound(2 * v + 1) - v;
    let z = r.next_int_bound(2 * h + 1) - h;
    BlockPos::new(x, y, z)
}

/// vanilla RandomPos.generateRandomDirectionWithinRadians
#[allow(clippy::too_many_arguments)]
pub fn random_direction_within_radians(
    e: &mut EntityBase,
    min_h: f64,
    max_h: f64,
    v: i32,
    flying_height: i32,
    x_dir: f64,
    z_dir: f64,
    max_rad: f64,
) -> Option<BlockPos> {
    let r = &mut e.liv().random;
    let center = mth_atan2(z_dir, x_dir) - 1.5707963705062866;
    let y_rad = center + ((2.0 * r.next_float() - 1.0) as f64) * max_rad;
    // Mth.lerp(sqrt(nextDouble), min, max) * SQRT_OF_TWO (float constant widened)
    let t = r.next_double().sqrt();
    let dist = (min_h + t * (max_h - min_h)) * (std::f32::consts::SQRT_2 as f64);
    let xt = -dist * y_rad.sin();
    let zt = dist * y_rad.cos();
    if xt.abs() > max_h || zt.abs() > max_h {
        return None;
    }
    let yt = (r.next_int_bound(2 * v + 1) - v) + flying_height;
    Some(BlockPos::new(floor(xt), yt, floor(zt)))
}

/// vanilla RandomPos.generateRandomPosTowardDirection
pub fn random_pos_toward_direction(e: &mut EntityBase, m: &Mob, xz_dist: f64, dir: BlockPos) -> BlockPos {
    let mut xt = dir.x as f64;
    let mut zt = dir.z as f64;
    if let Some((center, _)) = m.home
        && xz_dist > 1.0
    {
        let (px, pz) = (e.pos.x, e.pos.z);
        let r = &mut e.liv().random;
        if px > center.x as f64 {
            xt -= r.next_double() * xz_dist / 2.0;
        } else {
            xt += r.next_double() * xz_dist / 2.0;
        }
        zt = if pz > center.z as f64 { zt - r.next_double() * xz_dist / 2.0 } else { zt + r.next_double() * xz_dist / 2.0 };
    }
    BlockPos::new(floor(xt + e.pos.x), floor(dir.y as f64 + e.pos.y), floor(zt + e.pos.z))
}

/// vanilla RandomPos.moveUpOutOfSolid
pub fn move_up_out_of_solid(pos: BlockPos, max_y: i32, solid: impl Fn(BlockPos) -> bool) -> BlockPos {
    if !solid(pos) {
        return pos;
    }
    let mut p = BlockPos::new(pos.x, pos.y + 1, pos.z);
    while p.y <= max_y && solid(p) {
        p.y += 1;
    }
    p
}

/// vanilla RandomPos.moveUpToAboveSolid
pub fn move_up_to_above_solid(pos: BlockPos, above: i32, max_y: i32, solid: impl Fn(BlockPos) -> bool) -> BlockPos {
    if !solid(pos) {
        return pos;
    }
    let mut p = BlockPos::new(pos.x, pos.y + 1, pos.z);
    while p.y <= max_y && solid(p) {
        p.y += 1;
    }
    let first = p.y;
    while p.y <= max_y && p.y - first < above {
        p.y += 1;
        if solid(p) {
            p.y -= 1;
            break;
        }
    }
    p
}

/// vanilla RandomPos.generateRandomPos (10 attempts, best weight)
pub fn generate(ctx: &Ctx, weight: Weight, mut supplier: impl FnMut() -> Option<BlockPos>) -> Option<Vec3> {
    let mut best = f64::NEG_INFINITY;
    let mut best_pos = None;
    for _ in 0..10 {
        if let Some(p) = supplier() {
            let v = weight(ctx, p);
            if v > best {
                best = v;
                best_pos = Some(p);
            }
        }
    }
    best_pos.map(|p| Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5))
}

// ---- GoalUtils --------------------------------------------------------------------------------

/// vanilla GoalUtils.mobRestricted
pub fn mob_restricted(e: &EntityBase, m: &Mob, h: f64) -> bool {
    match m.home {
        None => false,
        Some((c, r)) => {
            let (dx, dy, dz) = (c.x as f64 + 0.5 - e.pos.x, c.y as f64 + 0.5 - e.pos.y, c.z as f64 + 0.5 - e.pos.z);
            let d = r as f64 + h + 1.0;
            dx * dx + dy * dy + dz * dz < d * d
        }
    }
}

pub fn is_outside_limits(ctx: &Ctx, pos: BlockPos) -> bool {
    !ctx.inside_build_height(pos.y)
}

pub fn is_restricted(restrict: bool, m: &Mob, pos: BlockPos) -> bool {
    restrict && !m.is_within_home(pos)
}

pub fn is_not_stable(ctx: &Ctx, pos: BlockPos) -> bool {
    !Navigation::is_stable_destination(ctx, pos)
}

pub fn is_water(ctx: &Ctx, pos: BlockPos) -> bool {
    crate::fluid::fluid_state(ctx.block_state(pos)).is_water()
}

pub fn has_malus(ctx: &Ctx, m: &Mob, pos: BlockPos) -> bool {
    let t = super::nav::walk::path_type_static(&*ctx.level, ctx.level.dim.min_y, pos.x, pos.y, pos.z);
    m.malus.get(t) != 0.0
}

pub fn is_solid(ctx: &Ctx, pos: BlockPos) -> bool {
    ctx.block_state(pos).physical().solid
}

// ---- DefaultRandomPos -------------------------------------------------------------------------

fn default_toward(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: i32, restrict: bool, dir: BlockPos) -> Option<BlockPos> {
    let pos = random_pos_toward_direction(e, m, h as f64, dir);
    if is_outside_limits(ctx, pos) || is_restricted(restrict, m, pos) || is_not_stable(ctx, pos) || has_malus(ctx, m, pos) {
        return None;
    }
    Some(pos)
}

/// vanilla DefaultRandomPos.getPos
pub fn default_pos(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: i32, v: i32, weight: Weight) -> Option<Vec3> {
    let restrict = mob_restricted(e, m, h as f64);
    generate(ctx, weight, || {
        let dir = random_direction(e, h, v);
        default_toward(e, m, ctx, h, restrict, dir)
    })
}

/// vanilla DefaultRandomPos.getPosTowards
#[allow(clippy::too_many_arguments)] // vanilla's parameters + the split-out mob state
pub fn default_pos_towards(
    e: &mut EntityBase,
    m: &Mob,
    ctx: &Ctx,
    h: i32,
    v: i32,
    towards: Vec3,
    max_rad: f64,
    weight: Weight,
) -> Option<Vec3> {
    let (dx, dz) = (towards.x - e.pos.x, towards.z - e.pos.z);
    let restrict = mob_restricted(e, m, h as f64);
    generate(ctx, weight, || {
        let dir = random_direction_within_radians(e, 0.0, h as f64, v, 0, dx, dz, max_rad)?;
        default_toward(e, m, ctx, h, restrict, dir)
    })
}

/// vanilla DefaultRandomPos.getPosAway
pub fn default_pos_away(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: i32, v: i32, avoid: Vec3, weight: Weight) -> Option<Vec3> {
    let (dx, dz) = (e.pos.x - avoid.x, e.pos.z - avoid.z);
    let restrict = mob_restricted(e, m, h as f64);
    generate(ctx, weight, || {
        let dir = random_direction_within_radians(e, 0.0, h as f64, v, 0, dx, dz, 1.5707963705062866)?;
        default_toward(e, m, ctx, h, restrict, dir)
    })
}

// ---- LandRandomPos ----------------------------------------------------------------------------

/// vanilla LandRandomPos.generateRandomPosTowardDirection
fn land_toward(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: f64, restrict: bool, dir: BlockPos) -> Option<BlockPos> {
    let pos = random_pos_toward_direction(e, m, h, dir);
    if is_outside_limits(ctx, pos) || is_restricted(restrict, m, pos) || is_not_stable(ctx, pos) {
        return None;
    }
    Some(pos)
}

/// vanilla LandRandomPos.movePosUpOutOfSolid
pub fn move_pos_up_out_of_solid(ctx: &Ctx, m: &Mob, pos: BlockPos) -> Option<BlockPos> {
    let p = move_up_out_of_solid(pos, ctx.level.max_y(), |b| is_solid(ctx, b));
    if is_water(ctx, p) || has_malus(ctx, m, p) {
        return None;
    }
    Some(p)
}

/// vanilla LandRandomPos.getPos
pub fn land_pos(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: i32, v: i32, weight: Weight) -> Option<Vec3> {
    let restrict = mob_restricted(e, m, h as f64);
    generate(ctx, weight, || {
        let dir = random_direction(e, h, v);
        let pos = land_toward(e, m, ctx, h as f64, restrict, dir)?;
        move_pos_up_out_of_solid(ctx, m, pos)
    })
}

#[allow(clippy::too_many_arguments)] // vanilla's parameters + the split-out mob state
fn land_in_direction(
    e: &mut EntityBase,
    m: &Mob,
    ctx: &Ctx,
    min_h: f64,
    max_h: f64,
    v: i32,
    dir: (f64, f64),
    restrict: bool,
    weight: Weight,
) -> Option<Vec3> {
    generate(ctx, weight, || {
        let d = random_direction_within_radians(e, min_h, max_h, v, 0, dir.0, dir.1, 1.5707963705062866)?;
        let pos = land_toward(e, m, ctx, max_h, restrict, d)?;
        move_pos_up_out_of_solid(ctx, m, pos)
    })
}

/// vanilla LandRandomPos.getPosTowards
pub fn land_pos_towards(e: &mut EntityBase, m: &Mob, ctx: &Ctx, h: i32, v: i32, towards: Vec3, weight: Weight) -> Option<Vec3> {
    let dir = (towards.x - e.pos.x, towards.z - e.pos.z);
    let restrict = mob_restricted(e, m, h as f64);
    land_in_direction(e, m, ctx, 0.0, h as f64, v, dir, restrict, weight)
}

/// vanilla LandRandomPos.getPosAway(mob, min, max, v, avoid)
#[allow(clippy::too_many_arguments)] // vanilla's parameters + the split-out mob state
pub fn land_pos_away(e: &mut EntityBase, m: &Mob, ctx: &Ctx, min_h: f64, max_h: f64, v: i32, avoid: Vec3, weight: Weight) -> Option<Vec3> {
    let mut dir = (e.pos.x - avoid.x, e.pos.y - avoid.y, e.pos.z - avoid.z);
    if (dir.0 * dir.0 + dir.1 * dir.1 + dir.2 * dir.2).sqrt() == 0.0 {
        let r = &mut e.liv().random;
        let a = r.next_double() - 0.5;
        let b = r.next_double() - 0.5;
        dir = (a, 0.0, b);
    }
    let restrict = mob_restricted(e, m, max_h);
    land_in_direction(e, m, ctx, min_h, max_h, v, (dir.0, dir.2), restrict, weight)
}

/// vanilla PathfinderMob.getWalkTargetValue default (0) — mobs pass their own weight.
pub fn zero_weight(_: &Ctx, _: BlockPos) -> f64 {
    0.0
}

/// vanilla Monster.getWalkTargetValue: `-getPathfindingCostFromLightLevels(pos)`
pub fn monster_weight(ctx: &Ctx, pos: BlockPos) -> f64 {
    -((super::sensing::light_magic_at(ctx, pos) - 0.5) as f64)
}

/// vanilla Animal.getWalkTargetValue: 10 above grass blocks, else the light cost.
pub fn animal_weight(ctx: &Ctx, pos: BlockPos) -> f64 {
    let below = ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z));
    if below.block() == crate::block::ids::GRASS_BLOCK { 10.0 } else { (super::sensing::light_magic_at(ctx, pos) - 0.5) as f64 }
}
