//! vanilla `LivingEntity` sleeping for mobs (villagers): `startSleeping`, `stopSleeping`,
//! `isSleeping`, `checkBedExists` (the bed's `occupied` property, pose, sleeping position).
//!
//! OWNERSHIP: agent A2.

use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::data::base;
use crate::entity::{DataValue, EntityBase};
use crate::game::ctx::Ctx;

/// vanilla Pose ordinals
pub const POSE_STANDING: i32 = 0;
pub const POSE_SLEEPING: i32 = 2;

/// vanilla getSleepingPos
pub fn sleeping_pos(e: &EntityBase) -> Option<BlockPos> {
    match e.data.get(super::data::SLEEPING_POS) {
        Some(DataValue::OptBlockPos(p)) => *p,
        _ => None,
    }
}

/// vanilla isSleeping
pub fn is_sleeping(e: &EntityBase) -> bool {
    sleeping_pos(e).is_some()
}

fn is_bed(s: mc_data::BlockState) -> bool {
    crate::block::registry::is_instance(s.block(), "AbstractBedBlock")
}

/// vanilla AbstractBedBlock.getSleepHeight: the top of the bed's shape (`None` if empty)
fn sleep_height(ctx: &Ctx, pos: BlockPos) -> Option<f64> {
    let s = ctx.block_state(pos);
    if !is_bed(s) {
        return None;
    }
    let shape = crate::block::shapes::outline_shape(s, pos);
    if shape.is_empty() {
        return None;
    }
    shape.bounds().map(|b| b.max(crate::physics::Axis::Y) - pos.y as f64)
}

/// vanilla checkBedExists
pub fn check_bed_exists(e: &EntityBase, ctx: &Ctx) -> bool {
    sleeping_pos(e).is_some_and(|p| sleep_height(ctx, p).is_some())
}

/// vanilla LivingEntity.startSleeping(bedPos) (mobs). Returns false if there is no bed.
pub fn start_sleeping(e: &mut EntityBase, ctx: &mut Ctx, bed: BlockPos) -> bool {
    let Some(h) = sleep_height(ctx, bed) else { return false };
    if e.vehicle.is_some() {
        crate::entity::riding::stop_riding_entity(e, ctx);
    }
    // vanilla setPosToBed: (x + 0.5, y + sleepHeight + 0.125, z + 0.5)
    e.pos = Vec3::new(bed.x as f64 + 0.5, bed.y as f64 + h + 0.125, bed.z as f64 + 0.5);
    let s = ctx.block_state(bed);
    if let Some(ns) = s.with("occupied", "true") {
        ctx.set_block_and_update(bed, ns);
    }
    e.data.set(base::POSE, DataValue::Pose(POSE_SLEEPING));
    e.data.set(super::data::SLEEPING_POS, DataValue::OptBlockPos(Some(bed)));
    e.delta = Vec3::ZERO;
    e.needs_sync = true;
    true
}

/// vanilla LivingEntity.stopSleeping (mobs; villagers add LAST_WOKEN themselves).
pub fn stop_sleeping(e: &mut EntityBase, ctx: &mut Ctx) {
    if let Some(bed) = sleeping_pos(e)
        && ctx.is_loaded(bed)
    {
        let s = ctx.block_state(bed);
        if is_bed(s) {
            let facing = crate::entity::dismount::facing_of(s);
            if let Some(ns) = s.with("occupied", "false") {
                ctx.set_block_and_update(bed, ns);
            }
            // vanilla onStopSleeping: bed rules that destroy on leave (not for vanilla beds in
            // the overworld; the dimension bed rule is not modelled)
            let stand = crate::entity::dismount::find_stand_up_position(ctx, e.kind, bed, facing, e.y_rot).unwrap_or(Vec3::new(
                bed.x as f64 + 0.5,
                bed.y as f64 + 1.0 + 0.1,
                bed.z as f64 + 0.5,
            ));
            let look = crate::physics::vec::normalize(crate::physics::vec::sub(
                Vec3::new(bed.x as f64 + 0.5, bed.y as f64, bed.z as f64 + 0.5),
                stand,
            ));
            let yaw = wrap_degrees_d(crate::physics::mth_atan2(look.z, look.x) * 57.2957763671875 - 90.0) as f32;
            e.pos = stand;
            e.y_rot = yaw;
            e.x_rot = 0.0;
        }
    }
    e.data.set(base::POSE, DataValue::Pose(POSE_STANDING));
    e.data.set(super::data::SLEEPING_POS, DataValue::OptBlockPos(None));
}

/// vanilla Mth.wrapDegrees(double)
fn wrap_degrees_d(v: f64) -> f64 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}
