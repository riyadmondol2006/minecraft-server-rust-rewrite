//! vanilla `DismountHelper`, `EntityType.isBlockDangerous` and the bed stand-up search
//! (`AbstractBedBlock.findStandUpPosition`), shared by sleeping mobs and vehicles.
//!
//! OWNERSHIP: agent A2.

use mc_data::{BlockState, EntityKind};
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::game::ctx::Ctx;
use crate::physics::collide::{CollisionContext, block_collisions};
use crate::physics::{Aabb, Axis};

/// vanilla `EntityType.isBlockDangerous(state)` (immunity tags, fire immunity, burning blocks,
/// wither rose / sweet berries / cactus / powder snow).
pub fn is_block_dangerous(kind: EntityKind, s: BlockState) -> bool {
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    let immune_tag = match name {
        "minecraft:fox" => Some("minecraft:fox_immune_to"),
        "minecraft:polar_bear" => Some("minecraft:polar_bear_immune_to"),
        "minecraft:snow_golem" => Some("minecraft:snow_golem_immune_to"),
        "minecraft:stray" => Some("minecraft:stray_immune_to"),
        "minecraft:wither" => Some("minecraft:wither_immune_to"),
        "minecraft:wither_skeleton" => Some("minecraft:wither_skeleton_immune_to"),
        _ => None,
    };
    if immune_tag.is_some_and(|t| crate::block::tags::state_has(s, t)) {
        return false;
    }
    let b = s.block().name();
    (!kind.properties().fire_immune && is_burning_block(s))
        || matches!(b, "minecraft:wither_rose" | "minecraft:sweet_berry_bush" | "minecraft:cactus" | "minecraft:powder_snow")
}

/// vanilla `NodeEvaluator.isBurningBlock`
pub fn is_burning_block(s: BlockState) -> bool {
    let b = s.block().name();
    crate::block::tags::state_has(s, "minecraft:fire")
        || b == "minecraft:lava"
        || b == "minecraft:magma_block"
        || (crate::block::tags::state_has(s, "minecraft:campfires") && s.get("lit") == Some("true"))
        || b == "minecraft:lava_cauldron"
}

/// Local (block-relative) top of a block's collision shape, or `None` if empty.
fn shape_max_y(ctx: &Ctx, pos: BlockPos, climbable_empty: bool) -> Option<f64> {
    let s = ctx.block_state(pos);
    if climbable_empty
        && (crate::block::tags::state_has(s, "minecraft:climbable")
            || (crate::block::registry::is_instance(s.block(), "TrapDoorBlock") && s.get("open") == Some("true")))
    {
        return None;
    }
    let shape = crate::block::collision_shape(s, pos, &CollisionContext::default());
    if shape.is_empty() {
        return None;
    }
    shape.bounds().map(|b| b.max(Axis::Y) - pos.y as f64)
}

/// vanilla `CollisionGetter.getBlockFloorHeight(nonClimbableShape(pos), () -> nonClimbableShape(below))`
pub fn block_floor_height(ctx: &Ctx, pos: BlockPos) -> f64 {
    if let Some(m) = shape_max_y(ctx, pos, true) {
        return m;
    }
    match shape_max_y(ctx, BlockPos::new(pos.x, pos.y - 1, pos.z), true) {
        Some(b) if b >= 1.0 => b - 1.0,
        _ => f64::NEG_INFINITY,
    }
}

/// vanilla `isBlockFloorValid`
pub fn is_block_floor_valid(h: f64) -> bool {
    !h.is_infinite() && h < 1.0
}

/// No block collides with `b` and it lies inside the world border (vanilla `canDismountTo`).
pub fn box_free(ctx: &Ctx, b: &Aabb) -> bool {
    let mut free = true;
    block_collisions(&*ctx.level, b, &CollisionContext::default(), |_, _| {
        free = false;
        false
    });
    if !free {
        return false;
    }
    border_contains(ctx, b)
}

/// vanilla `WorldBorder.isWithinBounds(AABB)`: both corners inside (max shrunk by 1.0E-5F)
pub fn border_contains(ctx: &Ctx, b: &Aabb) -> bool {
    let border = ctx.level.border_box();
    let inside = |x: f64, z: f64| x >= border.min_x && x < border.max_x && z >= border.min_z && z < border.max_z;
    let eps = 1.0E-5f32 as f64;
    inside(b.min[0], b.min[2]) && inside(b.max[0] - eps, b.max[2] - eps)
}

/// vanilla `DismountHelper.findSafeDismountLocation(type, level, pos, checkDangerous)`
pub fn find_safe_dismount_location(ctx: &Ctx, kind: EntityKind, pos: BlockPos, check_dangerous: bool) -> Option<Vec3> {
    if check_dangerous && is_block_dangerous(kind, ctx.block_state(pos)) {
        return None;
    }
    let floor = block_floor_height(ctx, pos);
    if !is_block_floor_valid(floor) {
        return None;
    }
    if check_dangerous && floor <= 0.0 && is_block_dangerous(kind, ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z))) {
        return None;
    }
    let p = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + floor, pos.z as f64 + 0.5);
    let [w, h, _] = kind.dimensions();
    let bb = Aabb::for_entity(p, w, h);
    if !box_free(ctx, &bb) {
        return None;
    }
    if kind == crate::entity::types::kind("minecraft:player") {
        let inv = |q: BlockPos| crate::block::tags::state_has(ctx.block_state(q), "minecraft:invalid_spawn_inside");
        if inv(pos) || inv(BlockPos::new(pos.x, pos.y + 1, pos.z)) {
            return None;
        }
    }
    Some(p)
}

fn step(d: Direction) -> (i32, i32) {
    match d {
        Direction::North => (0, -1),
        Direction::South => (0, 1),
        Direction::West => (-1, 0),
        Direction::East => (1, 0),
        _ => (0, 0),
    }
}

/// vanilla `Direction.getClockWise` (horizontal)
pub fn clockwise(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        Direction::West => Direction::North,
        o => o,
    }
}

fn opposite(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::South,
        Direction::South => Direction::North,
        Direction::East => Direction::West,
        Direction::West => Direction::East,
        Direction::Up => Direction::Down,
        Direction::Down => Direction::Up,
    }
}

/// vanilla `DismountHelper.offsetsForDirection(forward)`
pub fn offsets_for_direction(forward: Direction) -> [(i32, i32); 8] {
    let r = step(clockwise(forward));
    let l = step(opposite(clockwise(forward)));
    let b = step(opposite(forward));
    let f = step(forward);
    [r, l, (b.0 + r.0, b.1 + r.1), (b.0 + l.0, b.1 + l.1), (f.0 + r.0, f.1 + r.1), (f.0 + l.0, f.1 + l.1), b, f]
}

/// vanilla `Direction.isFacingAngle(yaw)`: the angle between yaw and this direction < 90°.
fn is_facing_angle(d: Direction, yaw: f32) -> bool {
    let rad = yaw * (std::f32::consts::PI / 180.0);
    let dx = -crate::physics::mth_sin(rad as f64);
    let dz = crate::physics::mth_cos(rad as f64);
    let (sx, sz) = step(d);
    sx as f32 * dx + sz as f32 * dz > 0.0
}

fn parse_dir(s: Option<&str>) -> Direction {
    match s {
        Some("north") => Direction::North,
        Some("south") => Direction::South,
        Some("west") => Direction::West,
        Some("east") => Direction::East,
        Some("up") => Direction::Up,
        _ => Direction::Down,
    }
}

/// The `facing` property of a block state as a `Direction`.
pub fn facing_of(s: BlockState) -> Direction {
    parse_dir(s.get("facing"))
}

/// vanilla `AbstractBedBlock.findStandUpPosition(type, level, pos, forward, yaw)`
pub fn find_stand_up_position(ctx: &Ctx, kind: EntityKind, pos: BlockPos, forward: Direction, yaw: f32) -> Option<Vec3> {
    let right = clockwise(forward);
    let side = if is_facing_angle(right, yaw) { opposite(right) } else { right };
    let (s, f) = (step(side), step(forward));
    let surround = [
        (s.0, s.1),
        (s.0 - f.0, s.1 - f.1),
        (s.0 - f.0 * 2, s.1 - f.1 * 2),
        (-f.0 * 2, -f.1 * 2),
        (-s.0 - f.0 * 2, -s.1 - f.1 * 2),
        (-s.0 - f.0, -s.1 - f.1),
        (-s.0, -s.1),
        (-s.0 + f.0, -s.1 + f.1),
        (f.0, f.1),
        (s.0 + f.0, s.1 + f.1),
    ];
    let above = [(0, 0), (-f.0, -f.1)];
    let at = |base: BlockPos, offs: &[(i32, i32)], dangerous: bool| {
        offs.iter().find_map(|(dx, dz)| find_safe_dismount_location(ctx, kind, BlockPos::new(base.x + dx, base.y, base.z + dz), dangerous))
    };
    let bunk = crate::block::registry::is_instance(ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)).block(), "AbstractBedBlock");
    if bunk {
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        return at(pos, &surround, true)
            .or_else(|| at(below, &surround, true))
            .or_else(|| at(pos, &above, true))
            .or_else(|| at(pos, &surround, false))
            .or_else(|| at(below, &surround, false))
            .or_else(|| at(pos, &above, false));
    }
    let all: Vec<(i32, i32)> = surround.iter().chain(above.iter()).copied().collect();
    at(pos, &all, true).or_else(|| at(pos, &all, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_for_north() {
        // forward north: right = east (1,0), left = west, back = south (0,1)
        let o = offsets_for_direction(Direction::North);
        assert_eq!(o, [(1, 0), (-1, 0), (1, 1), (-1, 1), (1, -1), (-1, -1), (0, 1), (0, -1)]);
    }
}
