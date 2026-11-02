//! vanilla `FarmlandBlock`: moisture from water within 4 blocks / rain, drying out and turning
//! back to dirt, turning to dirt under solid blocks (scheduled tick), trampling (`fallOn`).
//!
//! Not implemented: `Block.pushEntitiesUp` when farmland turns into dirt (entities standing in
//! the top 1/16 are not lifted; logged once).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::tags::keys;
use super::super::{BlockBehaviour, EntityRef, PlaceContext, PosExt, flags, ids as B, props};
use crate::game::ctx::Ctx;

pub struct Farmland;
pub static FARMLAND: Farmland = Farmland;

/// `FarmlandBlock.baseBlock` (dirt for farmland)
fn base_block(_b: Block) -> Block {
    B::DIRT
}

/// vanilla `FarmlandBlock.shouldMaintainFarmland`
fn should_maintain(ctx: &Ctx, pos: BlockPos) -> bool {
    keys::MAINTAINS_FARMLAND.state(ctx.block_state(pos.above()))
}

/// vanilla `FarmlandBlock.canSurvive`
fn can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    !ctx.block_state(pos.above()).physical().solid || should_maintain(ctx, pos)
}

/// vanilla `FarmlandBlock.isNearWater`: any water fluid in `[pos - (4,0,4), pos + (4,1,4)]`
fn is_near_water(ctx: &Ctx, pos: BlockPos) -> bool {
    for x in -4..=4 {
        for y in 0..=1 {
            for z in -4..=4 {
                if ctx.fluid_state(pos.offset(x, y, z)).is_water() {
                    return true;
                }
            }
        }
    }
    false
}

/// vanilla `FarmlandBlock.turnToBaseBlock`
pub fn turn_to_base_block(ctx: &mut Ctx, state: BlockState, pos: BlockPos, source: Option<super::super::game_event::EventSource>) {
    let new = base_block(state.block()).default_state();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::warn!("unimplemented: Block.pushEntitiesUp when farmland turns into dirt"));
    ctx.set_block_and_update(pos, new);
    ctx.game_event(super::super::game_event::BLOCK_CHANGE, pos, source);
}

impl BlockBehaviour for Farmland {
    fn class_name(&self) -> &'static str {
        "FarmlandBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        if !can_survive(ctx, place.clicked_pos()) {
            return Some(base_block(b).default_state());
        }
        Some(b.default_state())
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if dir == Direction::Up && !can_survive(ctx, pos) {
            ctx.schedule_tick(pos, state.block(), 1);
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !can_survive(ctx, pos) {
            turn_to_base_block(ctx, state, pos, None);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let moisture = props::MOISTURE.int(state);
        if is_near_water(ctx, pos) || ctx.is_raining_at(pos.above()) {
            if moisture < 7 {
                ctx.set_block(pos, props::MOISTURE.with_int(state, 7), flags::UPDATE_CLIENTS);
            }
        } else if moisture > 0 {
            ctx.set_block(pos, props::MOISTURE.with_int(state, moisture - 1), flags::UPDATE_CLIENTS);
        } else if !should_maintain(ctx, pos) {
            turn_to_base_block(ctx, state, pos, None);
        }
    }
    fn fall_on(&self, ctx: &mut Ctx, state: BlockState, pos: BlockPos, entity: EntityRef<'_>, fall_distance: f64) {
        // vanilla: random.nextFloat() < fallDistance - 0.5 && entity instanceof LivingEntity
        let roll = (ctx.level.random.next_float() as f64) < fall_distance - 0.5;
        let (living, trample, size, source) = match &entity {
            EntityRef::Player(i) => {
                let (w, h) = (0.6f32, ctx.players[*i].height());
                let protected = crate::game::gamemode::under_spawn_protection(ctx, *i, pos);
                (true, !protected, w * w * h, Some(super::super::game_event::EventSource::Player(*i)))
            }
            EntityRef::Entity(e) => {
                let [w, h, _] = e.dims();
                (e.living.is_some(), ctx.rule_bool("minecraft:mob_griefing"), w * w * h, None)
            }
        };
        if roll && living && trample && size > 0.512f32 {
            turn_to_base_block(ctx, state, pos, source);
        }
        // super.fallOn: fall damage
        crate::entity::living::cause_fall_damage_ref(ctx, entity, fall_distance, 1.0);
    }
}
