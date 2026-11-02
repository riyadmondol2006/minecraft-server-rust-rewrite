//! Connection blocks: vanilla `FenceBlock`, `IronBarsBlock` (bars, glass panes), `WallBlock`
//! and `StairBlock` shapes (`getStateForPlacement` + `updateShape`).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::shapes::{DirExt, face_covers, is_face_sturdy, local_collision_shape};
use super::super::{BlockBehaviour, PlaceContext, StateExt, registry};
use super::{is_exception_for_connection, placement_waterlogged, tag, tick_water_if_waterlogged};
use crate::game::ctx::Ctx;

pub struct Fence;
pub static FENCE: Fence = Fence;
pub struct Bars;
pub static BARS: Bars = Bars;
pub struct Wall;
pub static WALL: Wall = Wall;
pub struct Stairs;
pub static STAIRS: Stairs = Stairs;

fn prop(d: Direction) -> &'static str {
    d.name()
}

/// vanilla `FenceGateBlock.connectsToDirection`
fn gate_connects(state: BlockState, dir: Direction) -> bool {
    registry::is_instance(state.block(), "FenceGateBlock") && super::facing(state).is_some_and(|f| f.axis() == dir.clock_wise().axis())
}

// ---- fences -------------------------------------------------------------------------------

/// vanilla `FenceBlock.connectsTo(state, faceSolid, direction)` for a fence of block `me`.
fn fence_connects(me: Block, state: BlockState, face_solid: bool, dir: Direction) -> bool {
    // isSameFence: fences, and wooden-ness must match
    let same =
        tag(state, "minecraft:fences") && tag(state, "minecraft:wooden_fences") == super::super::tags::has(me, "minecraft:wooden_fences");
    (!is_exception_for_connection(state) && face_solid) || same || gate_connects(state, dir)
}

impl BlockBehaviour for Fence {
    fn class_name(&self) -> &'static str {
        "FenceBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let mut s = b.default_state();
        for (d, from) in [
            (Direction::North, Direction::South),
            (Direction::East, Direction::West),
            (Direction::South, Direction::North),
            (Direction::West, Direction::East),
        ] {
            let np = pos.relative(d);
            let ns = ctx.block_state(np);
            s = s.with_bool(prop(d), fence_connects(b, ns, is_face_sturdy(ns, np, from), from));
        }
        Some(s.with_bool("waterlogged", placement_waterlogged(ctx, pos)))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        if dir.is_horizontal() {
            let from = dir.opposite();
            return state.with_bool(prop(dir), fence_connects(state.block(), n, is_face_sturdy(n, np, from), from));
        }
        state
    }
}

// ---- bars / panes ---------------------------------------------------------------------------

/// vanilla `IronBarsBlock.attachsTo`
fn bars_attach(state: BlockState, face_solid: bool) -> bool {
    (!is_exception_for_connection(state) && face_solid)
        || registry::is_instance(state.block(), "IronBarsBlock")
        || tag(state, "minecraft:walls")
}

impl BlockBehaviour for Bars {
    fn class_name(&self) -> &'static str {
        "IronBarsBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let mut s = b.default_state();
        for (d, from) in [
            (Direction::North, Direction::South),
            (Direction::South, Direction::North),
            (Direction::West, Direction::East),
            (Direction::East, Direction::West),
        ] {
            let np = pos.relative(d);
            let ns = ctx.block_state(np);
            s = s.with_bool(prop(d), bars_attach(ns, is_face_sturdy(ns, np, from)));
        }
        Some(s.with_bool("waterlogged", placement_waterlogged(ctx, pos)))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        if dir.is_horizontal() {
            return state.with_bool(prop(dir), bars_attach(n, is_face_sturdy(n, np, dir.opposite())));
        }
        state
    }
}

// ---- walls -------------------------------------------------------------------------------------

/// vanilla `WallBlock.connectsTo`
fn wall_connects(state: BlockState, face_solid: bool, dir: Direction) -> bool {
    tag(state, "minecraft:walls")
        || (!is_exception_for_connection(state) && face_solid)
        || registry::is_instance(state.block(), "IronBarsBlock")
        || gate_connects(state, dir)
}

/// The XZ rectangle of vanilla's `TEST_SHAPES_WALL.get(dir)` (rotations of box(7,0,0,9,16,9)).
fn wall_test_rect(d: Direction) -> [f64; 4] {
    let (lo, hi) = (7.0 / 16.0, 9.0 / 16.0);
    match d {
        Direction::North => [lo, hi, 0.0, 9.0 / 16.0],
        Direction::South => [lo, hi, lo, 1.0],
        Direction::West => [0.0, 9.0 / 16.0, lo, hi],
        _ => [lo, 1.0, lo, hi],
    }
}
/// vanilla `TEST_SHAPE_POST` = column(2, 0, 16)
const POST_RECT: [f64; 4] = [7.0 / 16.0, 9.0 / 16.0, 7.0 / 16.0, 9.0 / 16.0];

fn wall_side(connected: bool, above: &crate::physics::shape::Placed, d: Direction) -> &'static str {
    if !connected {
        "none"
    } else if face_covers(above, Direction::Down, wall_test_rect(d)) {
        "tall"
    } else {
        "low"
    }
}

/// vanilla `WallBlock.updateShape(level, state, topPos, topNeighbour, n, e, s, w)`
fn wall_shape(state: BlockState, top_pos: BlockPos, top: BlockState, c: [bool; 4]) -> BlockState {
    // aboveShape = topNeighbour.getCollisionShape(level, topPos).getFaceShape(DOWN)
    let above = local_collision_shape(top, top_pos);
    let s = state
        .with_prop("north", wall_side(c[0], &above, Direction::North))
        .with_prop("east", wall_side(c[1], &above, Direction::East))
        .with_prop("south", wall_side(c[2], &above, Direction::South))
        .with_prop("west", wall_side(c[3], &above, Direction::West));
    s.with_bool("up", should_raise_post(s, top, &above))
}

/// vanilla `WallBlock.shouldRaisePost`
fn should_raise_post(state: BlockState, top: BlockState, above: &crate::physics::shape::Placed) -> bool {
    if registry::is_instance(top.block(), "WallBlock") && top.bool_prop("up") {
        return true;
    }
    let side = |n: &str| state.get(n).unwrap_or("none");
    let (n, s, e, w) = (side("north"), side("south"), side("east"), side("west"));
    let (sn, wn, en, nn) = (s == "none", w == "none", e == "none", n == "none");
    let has_corner = !((!nn || !sn || !wn || !en) && nn == sn && wn == en);
    if has_corner {
        return true;
    }
    let high = (n == "tall" && s == "tall") || (e == "tall" && w == "tall");
    if high {
        return false;
    }
    tag(top, "minecraft:wall_post_override") || face_covers(above, Direction::Down, POST_RECT)
}

fn wall_connected(state: BlockState, side: &str) -> bool {
    state.get(side).is_some_and(|v| v != "none")
}

impl BlockBehaviour for Wall {
    fn class_name(&self) -> &'static str {
        "WallBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let conn = |d: Direction| {
            let np = pos.relative(d);
            let ns = ctx.block_state(np);
            wall_connects(ns, is_face_sturdy(ns, np, d.opposite()), d.opposite())
        };
        let c = [conn(Direction::North), conn(Direction::East), conn(Direction::South), conn(Direction::West)];
        let top_pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let top = ctx.block_state(top_pos);
        let s = b.default_state().with_bool("waterlogged", placement_waterlogged(ctx, pos));
        Some(wall_shape(s, top_pos, top, c))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        match dir {
            Direction::Down => state,
            Direction::Up => {
                let c = ["north", "east", "south", "west"].map(|s| wall_connected(state, s));
                wall_shape(state, np, n, c)
            }
            _ => {
                let opposite = dir.opposite();
                let c = [Direction::North, Direction::East, Direction::South, Direction::West].map(|d| {
                    if d == dir { wall_connects(n, is_face_sturdy(n, np, opposite), opposite) } else { wall_connected(state, d.name()) }
                });
                let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
                let top = ctx.block_state(above);
                wall_shape(state, above, top, c)
            }
        }
    }
}

// ---- stairs ---------------------------------------------------------------------------------------

fn is_stairs(s: BlockState) -> bool {
    registry::is_instance(s.block(), "StairBlock")
}

/// vanilla `StairBlock.canTakeShape`
fn can_take_shape(state: BlockState, ctx: &Ctx, pos: BlockPos, neighbour: Direction) -> bool {
    let n = ctx.block_state(pos.relative(neighbour));
    !(is_stairs(n) && n.get("facing") == state.get("facing") && n.get("half") == state.get("half"))
}

/// vanilla `StairBlock.getStairsShape`
fn stairs_shape(state: BlockState, ctx: &Ctx, pos: BlockPos) -> &'static str {
    let Some(facing) = super::facing(state) else { return "straight" };
    let behind = ctx.block_state(pos.relative(facing));
    if is_stairs(behind)
        && state.get("half") == behind.get("half")
        && let Some(bf) = super::facing(behind)
        && bf.axis() != facing.axis()
        && can_take_shape(state, ctx, pos, bf.opposite())
    {
        return if bf == facing.counter_clock_wise() { "outer_left" } else { "outer_right" };
    }
    let front = ctx.block_state(pos.relative(facing.opposite()));
    if is_stairs(front)
        && state.get("half") == front.get("half")
        && let Some(ff) = super::facing(front)
        && ff.axis() != facing.axis()
        && can_take_shape(state, ctx, pos, ff)
    {
        return if ff == facing.counter_clock_wise() { "inner_left" } else { "inner_right" };
    }
    "straight"
}

impl BlockBehaviour for Stairs {
    fn class_name(&self) -> &'static str {
        "StairBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let face = place.clicked_face();
        let pos = place.clicked_pos();
        let top = face == Direction::Down || (face != Direction::Up && place.click_location().y - pos.y as f64 > 0.5);
        let s = b
            .default_state()
            .with_prop("facing", place.horizontal_direction().name())
            .with_prop("half", if top { "top" } else { "bottom" })
            .with_bool("waterlogged", placement_waterlogged(ctx, pos));
        Some(s.with_prop("shape", stairs_shape(s, ctx, pos)))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        if dir.is_horizontal() {
            return state.with_prop("shape", stairs_shape(state, ctx, pos));
        }
        state
    }
}
