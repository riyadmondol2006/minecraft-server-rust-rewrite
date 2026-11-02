//! vanilla `DoorBlock`, `TrapDoorBlock`, `FenceGateBlock`: placement, hand toggling, redstone
//! power (via `Ctx::has_neighbor_signal`), door halves, sounds.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::shapes::{DirExt, is_collision_shape_full_block, is_face_sturdy};
use super::super::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext, StateExt, behaviour, flags, registry};
use super::{interaction_sounds, placement_waterlogged, random_pitch, tag, tick_water_if_waterlogged};
use crate::game::ctx::{Ctx, sound_source};

pub struct Door;
pub static DOOR: Door = Door;
pub struct TrapDoor;
pub static TRAPDOOR: TrapDoor = TrapDoor;
pub struct Gate;
pub static GATE: Gate = Gate;

fn by_hand(state: BlockState) -> bool {
    interaction_sounds(state).is_none_or(|s| s.2)
}

fn play(ctx: &mut Ctx, except: Option<usize>, pos: BlockPos, state: BlockState, open: bool) {
    let pitch = random_pitch(ctx);
    if let Some((o, c, _)) = interaction_sounds(state) {
        ctx.play_block_sound(except, pos, if open { o } else { c }, sound_source::BLOCKS, 1.0, pitch);
    }
}

fn above(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y + 1, p.z)
}
fn below(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y - 1, p.z)
}

fn is_lower(s: BlockState) -> bool {
    s.get("half") == Some("lower")
}

// ---- doors ---------------------------------------------------------------------------------------

/// vanilla `DoorBlock.getHinge`
fn hinge(ctx: &Ctx, place: &PlaceContext) -> &'static str {
    let pos = place.clicked_pos();
    let dir = place.horizontal_direction();
    let up = above(pos);
    let left = dir.counter_clock_wise();
    let right = dir.clock_wise();
    let (lp, lap, rp, rap) = (pos.relative(left), up.relative(left), pos.relative(right), up.relative(right));
    let (ls, las, rs, ras) = (ctx.block_state(lp), ctx.block_state(lap), ctx.block_state(rp), ctx.block_state(rap));
    let full = |s: BlockState, p: BlockPos| is_collision_shape_full_block(s, p);
    let balance = (if full(ls, lp) { -1 } else { 0 })
        + (if full(las, lap) { -1 } else { 0 })
        + (if full(rs, rp) { 1 } else { 0 })
        + (if full(ras, rap) { 1 } else { 0 });
    let is_door_lower = |s: BlockState| registry::is_instance(s.block(), "DoorBlock") && is_lower(s);
    let (door_left, door_right) = (is_door_lower(ls), is_door_lower(rs));
    if (door_left && !door_right) || balance > 0 {
        return "right";
    }
    if (door_right && !door_left) || balance < 0 {
        return "left";
    }
    let (sx, _, sz) = dir.step();
    let loc = place.click_location();
    let (cx, cz) = (loc.x - pos.x as f64, loc.z - pos.z as f64);
    if (sx >= 0 || cz >= 0.5) && (sx <= 0 || cz <= 0.5) && (sz >= 0 || cx <= 0.5) && (sz <= 0 || cx >= 0.5) { "left" } else { "right" }
}

impl BlockBehaviour for Door {
    fn class_name(&self) -> &'static str {
        "DoorBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let max_y = ctx.level.dim.min_y + ctx.level.dim.height as i32 - 1;
        let up = ctx.block_state(above(pos));
        if pos.y < max_y && behaviour(up.block()).can_be_replaced(up, place) {
            let powered = ctx.has_neighbor_signal(pos) || ctx.has_neighbor_signal(above(pos));
            return Some(
                b.default_state()
                    .with_prop("facing", place.horizontal_direction().name())
                    .with_prop("hinge", hinge(ctx, place))
                    .with_bool("powered", powered)
                    .with_bool("open", powered)
                    .with_prop("half", "lower"),
            );
        }
        None
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _player: Option<usize>, _item: &crate::item::ItemStack) {
        ctx.set_block_and_update(above(pos), state.with_prop("half", "upper"));
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let bp = below(pos);
        let bs = ctx.block_state(bp);
        if is_lower(state) { is_face_sturdy(bs, bp, Direction::Up) } else { bs.block() == state.block() }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        let half = state.get("half");
        if dir.axis() == crate::physics::Axis::Y && is_lower(state) == (dir == Direction::Up) {
            if registry::is_instance(n.block(), "DoorBlock") && n.get("half") != half {
                return n.with_prop("half", half.unwrap_or("lower"));
            }
            return BlockState::AIR;
        }
        if is_lower(state) && dir == Direction::Down && !self.can_survive(state, ctx, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        let p = &ctx.players[player];
        if p.prevents_block_drops() || !p.has_correct_tool_for_drops(state) {
            super::double_plant::prevent_drop_from_bottom_part(ctx, pos, state, player);
        }
        super::double_plant::block_player_will_destroy(ctx, pos, state, player)
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if !by_hand(state) {
            return InteractionResult::Pass;
        }
        let s = state.with_bool("open", !state.bool_prop("open"));
        ctx.set_block(pos, s, flags::UPDATE_CLIENTS | flags::UPDATE_IMMEDIATE);
        play(ctx, Some(player), pos, s, s.bool_prop("open"));
        InteractionResult::Success
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        changed: Block,
        _o: Option<super::super::Orientation>,
        _m: bool,
    ) {
        let other = if is_lower(state) { above(pos) } else { below(pos) };
        let signal = ctx.has_neighbor_signal(pos) || ctx.has_neighbor_signal(other);
        if state.block() != changed && signal != state.bool_prop("powered") {
            if signal != state.bool_prop("open") {
                play(ctx, None, pos, state, signal);
            }
            ctx.set_block(pos, state.with_bool("powered", signal).with_bool("open", signal), flags::UPDATE_CLIENTS);
        }
    }
}

// ---- trapdoors ----------------------------------------------------------------------------------

impl BlockBehaviour for TrapDoor {
    fn class_name(&self) -> &'static str {
        "TrapDoorBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let face = place.clicked_face();
        let pos = place.clicked_pos();
        let mut s = if place.replacing_clicked_on_block() || !face.is_horizontal() {
            b.default_state()
                .with_prop("facing", place.horizontal_direction().opposite().name())
                .with_prop("half", if face == Direction::Up { "bottom" } else { "top" })
        } else {
            let top = place.click_location().y - pos.y as f64 > 0.5;
            b.default_state().with_prop("facing", face.name()).with_prop("half", if top { "top" } else { "bottom" })
        };
        if ctx.has_neighbor_signal(pos) {
            s = s.with_bool("open", true).with_bool("powered", true);
        }
        Some(s.with_bool("waterlogged", placement_waterlogged(ctx, pos)))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _d: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        state
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if !by_hand(state) {
            return InteractionResult::Pass;
        }
        // vanilla toggle
        let s = state.with_bool("open", !state.bool_prop("open"));
        ctx.set_block(pos, s, flags::UPDATE_CLIENTS);
        tick_water_if_waterlogged(ctx, s, pos);
        play(ctx, Some(player), pos, s, s.bool_prop("open"));
        InteractionResult::Success
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<super::super::Orientation>,
        _m: bool,
    ) {
        let signal = ctx.has_neighbor_signal(pos);
        if signal != state.bool_prop("powered") {
            let mut s = state;
            if s.bool_prop("open") != signal {
                s = s.with_bool("open", signal);
                play(ctx, None, pos, s, signal);
            }
            ctx.set_block(pos, s.with_bool("powered", signal), flags::UPDATE_CLIENTS);
            tick_water_if_waterlogged(ctx, s, pos);
        }
    }
}

// ---- fence gates ----------------------------------------------------------------------------------

fn is_wall(s: BlockState) -> bool {
    tag(s, "minecraft:walls")
}

impl BlockBehaviour for Gate {
    fn class_name(&self) -> &'static str {
        "FenceGateBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let open = ctx.has_neighbor_signal(pos);
        let dir = place.horizontal_direction();
        let w = |d: Direction| is_wall(ctx.block_state(pos.relative(d)));
        let in_wall = match dir.axis() {
            crate::physics::Axis::Z => w(Direction::West) || w(Direction::East),
            _ => w(Direction::North) || w(Direction::South),
        };
        Some(
            b.default_state()
                .with_prop("facing", dir.name())
                .with_bool("open", open)
                .with_bool("powered", open)
                .with_bool("in_wall", in_wall),
        )
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        if super::facing(state).is_some_and(|f| f.clock_wise().axis() == dir.axis()) {
            let in_wall = is_wall(n) || is_wall(ctx.block_state(pos.relative(dir.opposite())));
            return state.with_bool("in_wall", in_wall);
        }
        state
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let s2 = if state.bool_prop("open") {
            let s = state.with_bool("open", false);
            ctx.set_block(pos, s, flags::UPDATE_CLIENTS | flags::UPDATE_IMMEDIATE);
            s
        } else {
            let pdir = Direction::from_y_rot(ctx.players[player].y_rot as f64);
            let mut s = state;
            if super::facing(s) == Some(pdir.opposite()) {
                s = s.with_prop("facing", pdir.name());
            }
            let s = s.with_bool("open", true);
            ctx.set_block(pos, s, flags::UPDATE_CLIENTS | flags::UPDATE_IMMEDIATE);
            s
        };
        play(ctx, Some(player), pos, s2, s2.bool_prop("open"));
        InteractionResult::Success
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        _changed: Block,
        _o: Option<super::super::Orientation>,
        _m: bool,
    ) {
        let power = ctx.has_neighbor_signal(pos);
        if state.bool_prop("powered") != power {
            ctx.set_block(pos, state.with_bool("powered", power).with_bool("open", power), flags::UPDATE_CLIENTS);
            if state.bool_prop("open") != power {
                play(ctx, None, pos, state, power);
            }
        }
    }
}
