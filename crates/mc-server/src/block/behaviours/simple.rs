//! Small vanilla block classes: `RedStoneOreBlock` (lit by touch, unlit on random ticks),
//! `SpongeBlock` / `WetSpongeBlock` (water absorption, drying in the Nether), `CarpetBlock`,
//! `LadderBlock`, `LanternBlock` (attachment survival, waterlogging).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::tags::TagKey;
use super::super::{
    BlockBehaviour, BlockHit, EntityRef, InteractionResult, PlaceContext, PosExt, flags, ids as B, props, registry, shapes,
};
use crate::fluid::FluidKind;
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;

/// vanilla `Block.canSupportCenter(level, pos, direction)`
pub fn can_support_center(ctx: &Ctx, pos: BlockPos, dir: Direction) -> bool {
    static UNSTABLE_BOTTOM_CENTER: TagKey = TagKey::new("minecraft:unstable_bottom_center");
    let s = ctx.block_state(pos);
    if dir == Direction::Down && UNSTABLE_BOTTOM_CENTER.state(s) {
        return false;
    }
    shapes::is_face_sturdy_center(s, pos, dir)
}

fn schedule_water(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if props::WATERLOGGED.bool(state) {
        ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
    }
}

/// `replacedFluidState.is(Fluids.WATER)`: a water source at the position
fn water_source_at(ctx: &Ctx, pos: BlockPos) -> bool {
    ctx.fluid_state(pos).kind == FluidKind::Water
}

// ---- redstone ore -----------------------------------------------------------------------------

pub struct RedstoneOre;
pub static REDSTONE_ORE: RedstoneOre = RedstoneOre;

/// `RedStoneOreBlock.interact`
fn ore_interact(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    if !props::LIT.bool(state) {
        ctx.set_block_and_update(pos, props::LIT.with_bool(state, true));
    }
}

impl BlockBehaviour for RedstoneOre {
    fn class_name(&self) -> &'static str {
        "RedStoneOreBlock"
    }
    fn attack(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _player: usize) {
        ore_interact(ctx, state, pos);
    }
    fn step_on(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, entity: EntityRef<'_>) {
        // !entity.isSteppingCarefully() (players sneaking; mobs never step carefully)
        let careful = match entity {
            EntityRef::Player(i) => ctx.players[i].sneaking,
            EntityRef::Entity(_) => false,
        };
        if !careful {
            ore_interact(ctx, state, pos);
        }
    }
    fn use_item_on(
        &self,
        item: &ItemStack,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        player: usize,
        main_hand: bool,
        hit: &BlockHit,
    ) -> InteractionResult {
        ore_interact(ctx, state, pos);
        if super::super::place::item_block(item).is_some()
            && PlaceContext::new(ctx, Some(player), main_hand, item.clone(), *hit).can_place(ctx)
        {
            return InteractionResult::Pass;
        }
        InteractionResult::Success
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::LIT.bool(state) {
            ctx.set_block_and_update(pos, props::LIT.with_bool(state, false));
        }
    }
}

// ---- sponges ----------------------------------------------------------------------------------

pub struct Sponge;
pub static SPONGE: Sponge = Sponge;
pub struct WetSponge;
pub static WET_SPONGE: WetSponge = WetSponge;

/// vanilla `SpongeBlock.removeWaterBreadthFirstSearch` (`BlockPos.breadthFirstTraversal(start,
/// 6, 65, ...)`): `true` when more than the start node was accepted
fn remove_water_bfs(ctx: &mut Ctx, start: BlockPos) -> bool {
    use std::collections::{HashSet, VecDeque};
    let mut nodes: VecDeque<(BlockPos, i32)> = VecDeque::new();
    let mut visited: HashSet<BlockPos> = HashSet::new();
    nodes.push_back((start, 0));
    let mut count = 0;
    while let Some((p, depth)) = nodes.pop_front() {
        if !visited.insert(p) {
            continue;
        }
        let accept = if p == start {
            true
        } else {
            let state = ctx.block_state(p);
            if !ctx.fluid_state(p).is_water() {
                false
            } else if crate::fluid::container::is_bucket_pickup(state.block())
                && crate::fluid::container::pickup_block(ctx, p, state).is_some()
            {
                true
            } else if registry::is_instance(state.block(), "LiquidBlock") {
                ctx.set_block_and_update(p, BlockState::AIR);
                true
            } else if [B::KELP, B::KELP_PLANT, B::SEAGRASS, B::TALL_SEAGRASS].contains(&state.block()) {
                super::drop_resources(ctx, state, p, &ItemStack::EMPTY);
                ctx.set_block_and_update(p, BlockState::AIR);
                true
            } else {
                false
            }
        };
        if !accept {
            continue;
        }
        count += 1;
        if count >= 65 {
            return count > 1;
        }
        if depth < 6 {
            for d in Direction::ALL {
                nodes.push_back((p.relative(d), depth + 1));
            }
        }
    }
    count > 1
}

/// vanilla `SpongeBlock.tryAbsorbWater`
fn try_absorb_water(ctx: &mut Ctx, pos: BlockPos) {
    if remove_water_bfs(ctx, pos) {
        ctx.set_block(pos, B::WET_SPONGE.default_state(), flags::UPDATE_CLIENTS);
        ctx.play_block_sound(None, pos, "minecraft:block.sponge.absorb", sound_source::BLOCKS, 1.0, 1.0);
    }
}

impl BlockBehaviour for Sponge {
    fn class_name(&self) -> &'static str {
        "SpongeBlock"
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() == state.block() {
            return;
        }
        try_absorb_water(ctx, pos);
    }
    fn neighbor_changed(
        &self,
        _state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<super::super::Orientation>,
        _moved: bool,
    ) {
        try_absorb_water(ctx, pos);
    }
}

impl BlockBehaviour for WetSponge {
    fn class_name(&self) -> &'static str {
        "WetSpongeBlock"
    }
    fn on_place(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        if crate::fluid::water_evaporates(ctx) {
            ctx.set_block_and_update(pos, B::SPONGE.default_state());
            ctx.level_event(None, 2009, pos, 0);
            let pitch = (1.0 + ctx.level.random.next_float() * 0.2) * 0.7;
            ctx.play_block_sound(None, pos, "minecraft:block.wet_sponge.dries", sound_source::BLOCKS, 1.0, pitch);
        }
    }
}

// ---- carpets, ladders, lanterns -------------------------------------------------------------------

pub struct Carpet;
pub static CARPET: Carpet = Carpet;
pub struct Ladder;
pub static LADDER: Ladder = Ladder;
pub struct Lantern;
pub static LANTERN: Lantern = Lantern;

impl BlockBehaviour for Carpet {
    fn class_name(&self) -> &'static str {
        "CarpetBlock"
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        !ctx.block_state(pos.below()).is_air()
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if ctx.block_state(pos.below()).is_air() { BlockState::AIR } else { state }
    }
}

fn ladder_can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let Some(facing) = props::FACING.dir(state) else { return false };
    let ap = pos.relative(facing.opposite());
    shapes::is_face_sturdy(ctx.block_state(ap), ap, facing)
}

impl BlockBehaviour for Ladder {
    fn class_name(&self) -> &'static str {
        "LadderBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        if !place.replacing_clicked_on_block() {
            let behind = ctx.block_state(place.clicked_pos().relative(place.clicked_face().opposite()));
            if behind.block() == b && props::FACING.dir(behind) == Some(place.clicked_face()) {
                return None;
            }
        }
        let pos = place.clicked_pos();
        let mut s = b.default_state();
        for d in place.nearest_looking_directions() {
            if matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            s = props::FACING.with_dir(s, d.opposite());
            if ladder_can_survive(ctx, s, pos) {
                return Some(props::WATERLOGGED.with_bool(s, water_source_at(ctx, pos)));
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        ladder_can_survive(ctx, state, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if Some(dir.opposite()) == props::FACING.dir(state) && !ladder_can_survive(ctx, state, pos) {
            return BlockState::AIR;
        }
        schedule_water(ctx, state, pos);
        state
    }
}

/// `LanternBlock.getConnectedDirection(state).getOpposite()`: down for standing, up for hanging
fn lantern_attach_dir(state: BlockState) -> Direction {
    if props::HANGING.bool(state) { Direction::Up } else { Direction::Down }
}

fn lantern_can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let d = lantern_attach_dir(state);
    can_support_center(ctx, pos.relative(d), d.opposite())
}

impl BlockBehaviour for Lantern {
    fn class_name(&self) -> &'static str {
        "LanternBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        for d in place.nearest_looking_directions() {
            if !matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            let s = props::HANGING.with_bool(b.default_state(), d == Direction::Up);
            if lantern_can_survive(ctx, s, pos) {
                return Some(props::WATERLOGGED.with_bool(s, water_source_at(ctx, pos)));
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        lantern_can_survive(ctx, state, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        schedule_water(ctx, state, pos);
        if lantern_attach_dir(state) == dir && !lantern_can_survive(ctx, state, pos) {
            return BlockState::AIR;
        }
        state
    }
}
