//! vanilla `SpawnUtil.trySpawnMob` and its spawn-position strategies (iron golems summoned by
//! villagers, wardens, …).
//!
//! OWNERSHIP: agent A2.

use mc_data::{BlockState, EntityKind};
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::Handle;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::game::ctx::Ctx;

/// vanilla `SpawnUtil.Strategy`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    LegacyIronGolem,
    OnTopOfCollider,
    OnTopOfColliderNoLeaves,
}

fn can_spawn_on(_ctx: &Ctx, strategy: Strategy, pos: BlockPos, s: BlockState, above: BlockPos, a: BlockState) -> bool {
    match strategy {
        Strategy::LegacyIronGolem => {
            let n = s.block().name();
            let cls = |c: &str| crate::block::registry::is_instance(s.block(), c);
            if matches!(
                n,
                "minecraft:cobweb"
                    | "minecraft:cactus"
                    | "minecraft:glass_pane"
                    | "minecraft:conduit"
                    | "minecraft:ice"
                    | "minecraft:tnt"
                    | "minecraft:glowstone"
                    | "minecraft:beacon"
                    | "minecraft:sea_lantern"
                    | "minecraft:frosted_ice"
                    | "minecraft:tinted_glass"
                    | "minecraft:glass"
            ) || cls("StainedGlassPaneBlock")
                || cls("StainedGlassBlock")
                || cls("LeavesBlock")
            {
                return false;
            }
            (a.physical().air || crate::block::registry::is_instance(a.block(), "LiquidBlock"))
                && (s.physical().solid || n == "minecraft:powder_snow")
        }
        Strategy::OnTopOfCollider | Strategy::OnTopOfColliderNoLeaves => {
            if strategy == Strategy::OnTopOfColliderNoLeaves && crate::block::tags::state_has(s, "minecraft:leaves") {
                return false;
            }
            let above_empty = crate::block::collision_shape(a, above, &Default::default()).is_empty();
            above_empty
                && crate::block::shapes::is_face_full(
                    &crate::block::collision_shape(s, pos, &Default::default()),
                    mc_protocol::types::Direction::Up,
                )
        }
    }
}

/// vanilla moveToPossibleSpawnPosition: scan down from `pos.y` (= start + rangeY)
fn move_to_possible(ctx: &Ctx, range_y: i32, pos: &mut BlockPos, strategy: Strategy) -> bool {
    let mut above = *pos;
    let mut above_state = ctx.block_state(above);
    for _ in (-range_y..=range_y).rev() {
        pos.y -= 1;
        above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let cur = ctx.block_state(*pos);
        if can_spawn_on(ctx, strategy, *pos, cur, above, above_state) {
            pos.y += 1;
            return true;
        }
        above_state = cur;
    }
    false
}

/// vanilla `SpawnUtil.trySpawnMob(type, reason, level, start, attempts, rangeXZ, rangeY,
/// strategy, checkCollisions)`
#[allow(clippy::too_many_arguments)]
pub fn try_spawn_mob(
    ctx: &mut Ctx,
    kind: EntityKind,
    reason: SpawnReason,
    start: BlockPos,
    attempts: i32,
    range_xz: i32,
    range_y: i32,
    strategy: Strategy,
    check_collisions: bool,
) -> Option<Handle> {
    for _ in 0..attempts {
        let dx = ctx.level.random.next_int_bound(range_xz * 2 + 1) - range_xz;
        let dz = ctx.level.random.next_int_bound(range_xz * 2 + 1) - range_xz;
        let mut p = BlockPos::new(start.x + dx, start.y + range_y, start.z + dz);
        let border = ctx.level.border_box();
        if !border.is_within_bounds(p.x as f64, p.z as f64, 0.0) || !move_to_possible(ctx, range_y, &mut p, strategy) {
            continue;
        }
        let at = Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5);
        if check_collisions {
            let [w, h, _] = kind.dimensions();
            let bb = crate::physics::Aabb::for_entity(at, w, h);
            if !crate::entity::dismount::box_free(ctx, &bb) {
                continue;
            }
        }
        // vanilla EntityType.create(level, null, pos, reason, false, false)
        let mut m = crate::entity::mobs::new_mob(ctx, kind, at)?;
        let yaw = crate::physics::wrap_degrees(ctx.level.random.next_float() * 360.0);
        crate::entity::mobs::snap_to(&mut m.base, at, yaw, 0.0);
        m.logic.finalize_spawn(&mut m.base, ctx, reason, &mut GroupData::default());
        let bb = m.base.bb();
        if m.logic.check_spawn_rules(&m.base, ctx, p) && m.logic.check_spawn_obstruction(&m.base, ctx, &bb) {
            let id = m.base.id;
            let h = ctx.add_fresh_entity(m)?;
            crate::entity::mobs::play_ambient_sound(ctx, h);
            let _ = id;
            return Some(h);
        }
    }
    None
}
