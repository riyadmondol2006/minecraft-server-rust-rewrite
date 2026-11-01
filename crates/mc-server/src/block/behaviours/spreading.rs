//! vanilla `SnowyBlock` (podzol, grass, mycelium: `snowy` from the block above) and
//! `SpreadingSnowyBlock` (grass/mycelium random tick: die under opaque cover, spread to dirt).
//!
//! Light: mcrs has no light engine in the tick yet — brightness uses the simplified vertical
//! sky light (`Level::approx_sky_light`), no block light and `skyDarken = 0` (26.3 computes it
//! from environment attributes). Grass therefore spreads in sky-lit spots at any time of day and
//! never next to torches only. Replace with the real light engine (`mc-light`) when integrated.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use super::super::{BlockBehaviour, PlaceContext, StateExt, block};
use super::tag;
use crate::game::ctx::Ctx;

pub struct Snowy;
pub static SNOWY: Snowy = Snowy;
pub struct Spreading;
pub static SPREADING: Spreading = Spreading;

/// vanilla `SnowyBlock.isSnowySetting`
fn is_snowy_setting(above: BlockState) -> bool {
    tag(above, "minecraft:snow")
}

fn snowy_update_shape(state: BlockState, dir: Direction, neighbor: BlockState) -> BlockState {
    if dir == Direction::Up { state.with_bool("snowy", is_snowy_setting(neighbor)) } else { state }
}

fn snowy_placement(ctx: &Ctx, place: &PlaceContext, b: mc_data::Block) -> Option<BlockState> {
    let p = place.clicked_pos();
    let above = ctx.block_state(BlockPos::new(p.x, p.y + 1, p.z));
    Some(b.default_state().with_bool("snowy", is_snowy_setting(above)))
}

impl BlockBehaviour for Snowy {
    fn class_name(&self) -> &'static str {
        "SnowyBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: mc_data::Block) -> Option<BlockState> {
        snowy_placement(ctx, place, b)
    }
    fn update_shape(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        snowy_update_shape(state, dir, n)
    }
}

/// vanilla `SpreadingSnowyBlock.canStayAlive`
fn can_stay_alive(state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
    let above = ctx.block_state(BlockPos::new(pos.x, pos.y + 1, pos.z));
    if above.is(block("minecraft:snow")) && above.int_prop("layers") == Some(1) {
        return true;
    }
    if above.fluid().amount == 8 {
        return false;
    }
    super::super::shapes::light_dampening_into(state, above, Direction::Up) < 15
}

/// vanilla `SpreadingSnowyBlock.canPropagate`
fn can_propagate(state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
    let above = ctx.block_state(BlockPos::new(pos.x, pos.y + 1, pos.z));
    can_stay_alive(state, ctx, pos) && !above.fluid().kind.ends_with("water")
}

/// vanilla `getMaxLocalRawBrightness` under the simplified light model (see module docs).
fn raw_brightness(ctx: &Ctx, pos: BlockPos) -> i32 {
    if pos.x < -30_000_000 || pos.z < -30_000_000 || pos.x >= 30_000_000 || pos.z >= 30_000_000 {
        return 15;
    }
    ctx.level.approx_sky_light(pos)
}

impl BlockBehaviour for Spreading {
    fn class_name(&self) -> &'static str {
        "SpreadingSnowyBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: mc_data::Block) -> Option<BlockState> {
        snowy_placement(ctx, place, b)
    }
    fn update_shape(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        snowy_update_shape(state, dir, n)
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        // both vanilla subclasses (grass, mycelium) use minecraft:dirt as base block
        let base = block("minecraft:dirt");
        if !can_stay_alive(state, ctx, pos) {
            ctx.set_block_and_update(pos, base.default_state());
            return;
        }
        if raw_brightness(ctx, BlockPos::new(pos.x, pos.y + 1, pos.z)) >= 9 {
            let default = state.block().default_state();
            for _ in 0..4 {
                let r = &mut ctx.level.random;
                let dx = r.next_int_bound(3) - 1;
                let dy = r.next_int_bound(5) - 3;
                let dz = r.next_int_bound(3) - 1;
                let test = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
                if ctx.block_state(test).is(base) && can_propagate(default, ctx, test) {
                    let above = ctx.block_state(BlockPos::new(test.x, test.y + 1, test.z));
                    ctx.set_block_and_update(test, default.with_bool("snowy", is_snowy_setting(above)));
                }
            }
        }
    }
}
