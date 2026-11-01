//! vanilla `BaseTorchBlock`, `TorchBlock`/`WallTorchBlock` (placement + survival) and
//! `RedstoneTorchBlock`/`RedstoneWallTorchBlock` (inversion, burnout after 8 toggles in 60
//! game ticks).
//!
//! OWNERSHIP: agent B.

use std::cell::RefCell;
use std::collections::HashMap;

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::ids as B;
use crate::block::props;
use crate::block::shapes::{DirExt, is_face_sturdy, is_face_sturdy_center};
use crate::block::{BlockBehaviour, Orientation, PlaceContext, PosExt};
use crate::game::ctx::Ctx;

/// vanilla `LevelEvent.REDSTONE_TORCH_BURNOUT`
pub const LEVEL_EVENT_REDSTONE_TORCH_BURNOUT: i32 = 1502;

/// vanilla `RedstoneTorchBlock.Toggle`
#[derive(Clone, Copy, Debug)]
struct Toggle {
    pos: BlockPos,
    when: i64,
}

thread_local! {
    /// vanilla `RedstoneTorchBlock.RECENT_TOGGLES` (per level). Keyed by level index; entries
    /// from the future (another world on the same thread) are discarded.
    static RECENT_TOGGLES: RefCell<HashMap<usize, Vec<Toggle>>> = RefCell::new(HashMap::new());
}

fn with_toggles<R>(ctx: &Ctx, f: impl FnOnce(&mut Vec<Toggle>) -> R) -> R {
    let now = ctx.game_time();
    RECENT_TOGGLES.with(|m| {
        let mut m = m.borrow_mut();
        let v = m.entry(ctx.li).or_default();
        v.retain(|t| t.when <= now);
        f(v)
    })
}

/// vanilla `RedstoneTorchBlock.isToggledTooFrequently`
fn is_toggled_too_frequently(ctx: &Ctx, pos: BlockPos, add: bool) -> bool {
    let now = ctx.game_time();
    with_toggles(ctx, |v| {
        if add {
            v.push(Toggle { pos, when: now });
        }
        let mut count = 0;
        for t in v.iter() {
            if t.pos == pos {
                count += 1;
                if count >= 8 {
                    return true;
                }
            }
        }
        false
    })
}

/// vanilla `BaseTorchBlock.canSurvive` (`canSupportCenter(below, UP)`)
fn standing_can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    let below = pos.below();
    is_face_sturdy_center(ctx.block_state(below), below, Direction::Up)
}

/// vanilla `WallTorchBlock.canSurvive(level, pos, facing)`
pub fn wall_can_survive(ctx: &Ctx, pos: BlockPos, facing: Direction) -> bool {
    let rel = pos.relative(facing.opposite());
    is_face_sturdy(ctx.block_state(rel), rel, facing)
}

#[inline]
fn facing(s: BlockState) -> Direction {
    props::FACING.dir(s).unwrap_or(Direction::North)
}

/// vanilla `WallTorchBlock.getStateForPlacement`
fn wall_state_for_placement(ctx: &Ctx, place: &PlaceContext, base: BlockState) -> Option<BlockState> {
    let pos = place.clicked_pos();
    for d in place.nearest_looking_directions() {
        if d.is_horizontal() {
            let s = props::FACING.with_dir(base, d.opposite());
            if wall_can_survive(ctx, pos, d.opposite()) {
                return Some(s);
            }
        }
    }
    None
}

/// vanilla `TorchBlock` (and every `BaseTorchBlock` without overrides)
pub struct Torch;
pub static TORCH: Torch = Torch;
/// vanilla `WallTorchBlock`
pub struct WallTorch;
pub static WALL_TORCH: WallTorch = WallTorch;
/// vanilla `RedstoneTorchBlock`
pub struct RedstoneTorch;
pub static REDSTONE_TORCH: RedstoneTorch = RedstoneTorch;
/// vanilla `RedstoneWallTorchBlock`
pub struct RedstoneWallTorch;
pub static REDSTONE_WALL_TORCH: RedstoneWallTorch = RedstoneWallTorch;

impl BlockBehaviour for Torch {
    fn class_name(&self) -> &'static str {
        "TorchBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        standing_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir == Direction::Down && !standing_can_survive(ctx, pos) { BlockState::AIR } else { state }
    }
}

impl BlockBehaviour for WallTorch {
    fn class_name(&self) -> &'static str {
        "WallTorchBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        wall_state_for_placement(ctx, place, block.default_state())
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        wall_can_survive(ctx, pos, facing(state))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir.opposite() == facing(state) && !wall_can_survive(ctx, pos, facing(state)) { BlockState::AIR } else { state }
    }
}

/// vanilla `RedstoneTorchBlock.hasNeighborSignal` / `RedstoneWallTorchBlock.hasNeighborSignal`
fn torch_has_neighbor_signal(ctx: &Ctx, pos: BlockPos, state: BlockState) -> bool {
    if state.block() == B::REDSTONE_WALL_TORCH {
        let opp = facing(state).opposite();
        ctx.has_signal(pos.relative(opp), opp)
    } else {
        ctx.has_signal(pos.below(), Direction::Down)
    }
}

/// vanilla `RedstoneTorchBlock.notifyNeighbors` (orientation from `randomOrientation`)
fn notify_neighbors(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let o = if state.block() == B::REDSTONE_WALL_TORCH {
        crate::block::neighbor::initial_orientation(ctx, Some(facing(state).opposite()), Some(Direction::Up))
    } else {
        crate::block::neighbor::initial_orientation(ctx, None, Some(Direction::Up))
    };
    let block = state.block();
    for d in Direction::ALL {
        ctx.update_neighbors_at_except_from_facing(pos.relative(d), block, None, o.map(|o| o.with_front(d)));
    }
}

fn torch_tick(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let neighbor_signal = torch_has_neighbor_signal(ctx, pos, state);
    let now = ctx.game_time();
    with_toggles(ctx, |v| {
        while !v.is_empty() && now - v[0].when > 60 {
            v.remove(0);
        }
    });
    if props::LIT.bool(state) {
        if neighbor_signal {
            ctx.set_block_and_update(pos, props::LIT.with_bool(state, false));
            if is_toggled_too_frequently(ctx, pos, true) {
                ctx.level_event(None, LEVEL_EVENT_REDSTONE_TORCH_BURNOUT, pos, 0);
                let b = ctx.block_state(pos).block();
                ctx.schedule_tick(pos, b, 160);
            }
        }
    } else if !neighbor_signal && !is_toggled_too_frequently(ctx, pos, false) {
        ctx.set_block_and_update(pos, props::LIT.with_bool(state, true));
    }
}

fn torch_neighbor_changed(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let block = state.block();
    if props::LIT.bool(state) == torch_has_neighbor_signal(ctx, pos, state) && !ctx.level.block_ticks.will_tick_this_tick(pos, block) {
        ctx.schedule_tick(pos, block, 2);
    }
}

#[inline]
fn torch_own_signal(state: BlockState) -> i32 {
    if props::LIT.bool(state) { 15 } else { 0 }
}

impl BlockBehaviour for RedstoneTorch {
    fn class_name(&self) -> &'static str {
        "RedstoneTorchBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        standing_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir == Direction::Down && !standing_can_survive(ctx, pos) { BlockState::AIR } else { state }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        notify_neighbors(ctx, pos, state);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston {
            notify_neighbors(ctx, pos, state);
        }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        torch_tick(ctx, pos, state);
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        torch_neighbor_changed(ctx, pos, state);
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        torch_own_signal(state)
    }
    fn signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if dir != Direction::Up { torch_own_signal(state) } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if dir == Direction::Down { self.signal(state, ctx, pos, dir) } else { 0 }
    }
}

impl BlockBehaviour for RedstoneWallTorch {
    fn class_name(&self) -> &'static str {
        "RedstoneWallTorchBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        // vanilla: Blocks.WALL_TORCH.getStateForPlacement → this block's default with its facing
        let wall = wall_state_for_placement(ctx, place, B::WALL_TORCH.default_state())?;
        Some(props::FACING.with_dir(block.default_state(), facing(wall)))
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        wall_can_survive(ctx, pos, facing(state))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir.opposite() == facing(state) && !wall_can_survive(ctx, pos, facing(state)) { BlockState::AIR } else { state }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        notify_neighbors(ctx, pos, state);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston {
            notify_neighbors(ctx, pos, state);
        }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        torch_tick(ctx, pos, state);
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        torch_neighbor_changed(ctx, pos, state);
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        torch_own_signal(state)
    }
    fn signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if facing(state) != dir { torch_own_signal(state) } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if dir == Direction::Down { self.signal(state, ctx, pos, dir) } else { 0 }
    }
}
