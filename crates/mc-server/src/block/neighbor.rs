//! vanilla `CollectingNeighborUpdater`: neighbour and shape updates are queued depth-first
//! (updates triggered while running go to `added_this_layer` and are pushed on top of the
//! stack, first-added on top), bounded by `max-chained-neighbor-updates`.
//!
//! OWNERSHIP: agent B; the `Ctx::set_block` pipeline and flag semantics are shared core — signature changes go through docs/STATUS.md.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::Orientation;
use crate::game::ctx::Ctx;

/// vanilla: NeighborUpdater.UPDATE_ORDER
pub const UPDATE_ORDER: [Direction; 6] =
    [Direction::West, Direction::East, Direction::Down, Direction::Up, Direction::North, Direction::South];

#[derive(Clone, Debug)]
enum Update {
    Shape { dir: Direction, neighbor_state: BlockState, pos: BlockPos, neighbor_pos: BlockPos, flags: i32, limit: i32 },
    Simple { pos: BlockPos, block: Block, orientation: Option<Orientation> },
    Full { state: BlockState, pos: BlockPos, block: Block, orientation: Option<Orientation>, moved_by_piston: bool },
    Multi { source: BlockPos, block: Block, orientation: Option<Orientation>, skip: Option<Direction>, idx: usize },
}

/// Per-level updater state.
#[derive(Debug)]
pub struct NeighborUpdater {
    stack: Vec<Update>,
    added_this_layer: Vec<Update>,
    count: i32,
    /// `max-chained-neighbor-updates` (negative = unlimited)
    pub max_chained: i32,
}

impl NeighborUpdater {
    pub fn new(max_chained: i32) -> Self {
        NeighborUpdater { stack: Vec::new(), added_this_layer: Vec::new(), count: 0, max_chained }
    }
}

fn add_and_run(ctx: &mut Ctx, pos: BlockPos, u: Update) {
    let n = &mut ctx.level.neighbors;
    let running = n.count > 0;
    let too_many = n.max_chained >= 0 && n.count >= n.max_chained;
    n.count += 1;
    if !too_many {
        if running {
            n.added_this_layer.push(u);
        } else {
            n.stack.push(u);
        }
    } else if n.count - 1 == n.max_chained {
        tracing::error!("Too many chained neighbor updates. Skipping the rest. First skipped position: {}, {}, {}", pos.x, pos.y, pos.z);
    }
    if !running {
        run_updates(ctx);
    }
}

fn run_updates(ctx: &mut Ctx) {
    loop {
        let n = &mut ctx.level.neighbors;
        if n.stack.is_empty() && n.added_this_layer.is_empty() {
            n.count = 0;
            return;
        }
        let added = std::mem::take(&mut n.added_this_layer);
        n.stack.extend(added.into_iter().rev());
        let Some(mut top) = n.stack.pop() else { continue };
        loop {
            let more = run_next(&mut top, ctx);
            if !more {
                break;
            }
            if !ctx.level.neighbors.added_this_layer.is_empty() {
                ctx.level.neighbors.stack.push(top);
                break;
            }
        }
    }
}

/// One step of an update; `true` if the update has more steps.
fn run_next(u: &mut Update, ctx: &mut Ctx) -> bool {
    match u {
        Update::Shape { dir, neighbor_state, pos, neighbor_pos, flags, limit } => {
            execute_shape_update(ctx, *dir, *pos, *neighbor_pos, *neighbor_state, *flags, *limit);
            false
        }
        Update::Simple { pos, block, orientation } => {
            let state = ctx.block_state(*pos);
            execute_update(ctx, state, *pos, *block, *orientation, false);
            false
        }
        Update::Full { state, pos, block, orientation, moved_by_piston } => {
            execute_update(ctx, *state, *pos, *block, *orientation, *moved_by_piston);
            false
        }
        Update::Multi { source, block, orientation, skip, idx } => {
            let dir = UPDATE_ORDER[*idx];
            *idx += 1;
            let npos = source.relative(dir);
            let state = ctx.block_state(npos);
            let mut o = None;
            if ctx.redstone_experiments() {
                if orientation.is_none() {
                    *orientation = initial_orientation(ctx, skip.map(|d| d.opposite()), None);
                }
                o = orientation.map(|or| or.with_front(dir));
            }
            execute_update(ctx, state, npos, *block, o, false);
            if *idx < UPDATE_ORDER.len() && Some(UPDATE_ORDER[*idx]) == *skip {
                *idx += 1;
            }
            *idx < UPDATE_ORDER.len()
        }
    }
}

/// vanilla: NeighborUpdater.executeShapeUpdate
fn execute_shape_update(
    ctx: &mut Ctx,
    dir: Direction,
    pos: BlockPos,
    neighbor_pos: BlockPos,
    neighbor: BlockState,
    flags: i32,
    limit: i32,
) {
    let current = ctx.block_state(pos);
    if flags & super::flags::UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE != 0 && current.block() == super::block("minecraft:redstone_wire") {
        return;
    }
    let new = super::behaviour(current.block()).update_shape(current, ctx, pos, dir, neighbor_pos, neighbor);
    super::update::update_or_destroy(ctx, current, new, pos, flags, limit);
}

/// vanilla: NeighborUpdater.executeUpdate → BlockState.handleNeighborChanged
fn execute_update(
    ctx: &mut Ctx,
    state: BlockState,
    pos: BlockPos,
    changed: Block,
    orientation: Option<Orientation>,
    moved_by_piston: bool,
) {
    super::behaviour(state.block()).neighbor_changed(state, ctx, pos, changed, orientation, moved_by_piston);
}

/// vanilla: ExperimentalRedstoneUtils.initialOrientation
pub fn initial_orientation(ctx: &mut Ctx, front: Option<Direction>, up: Option<Direction>) -> Option<Orientation> {
    if !ctx.redstone_experiments() {
        return None;
    }
    let r = ctx.level.random.next_int_bound(48);
    let mut o = Orientation::random(r).with_side_bias(super::orientation::SideBias::Left);
    if let Some(u) = up {
        o = o.with_up(u);
    }
    if let Some(f) = front {
        o = o.with_front(f);
    }
    Some(o)
}

impl Ctx<'_> {
    /// vanilla: Level.neighborShapeChanged → NeighborUpdater.shapeUpdate
    #[allow(clippy::too_many_arguments)]
    pub fn neighbor_shape_changed(
        &mut self,
        dir: Direction,
        pos: BlockPos,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
        flags: i32,
        limit: i32,
    ) {
        add_and_run(self, pos, Update::Shape { dir, neighbor_state: neighbor, pos, neighbor_pos, flags, limit });
    }
    /// vanilla: Level.neighborChanged(pos, block, orientation)
    pub fn neighbor_changed(&mut self, pos: BlockPos, changed: Block, orientation: Option<Orientation>) {
        add_and_run(self, pos, Update::Simple { pos, block: changed, orientation });
    }
    /// vanilla: Level.neighborChanged(state, pos, block, orientation, movedByPiston)
    pub fn neighbor_changed_full(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        changed: Block,
        orientation: Option<Orientation>,
        moved_by_piston: bool,
    ) {
        add_and_run(self, pos, Update::Full { state, pos, block: changed, orientation, moved_by_piston });
    }
    /// vanilla: Level.updateNeighborsAtExceptFromFacing
    pub fn update_neighbors_at_except_from_facing(
        &mut self,
        pos: BlockPos,
        block: Block,
        skip: Option<Direction>,
        orientation: Option<Orientation>,
    ) {
        let idx = if Some(UPDATE_ORDER[0]) == skip { 1 } else { 0 };
        add_and_run(self, pos, Update::Multi { source: pos, block, orientation, skip, idx });
    }
    /// vanilla: ServerLevel.updateNeighborsAt(pos, block) (initial orientation when experimental)
    pub fn update_neighbors_at(&mut self, pos: BlockPos, block: Block) {
        let o = initial_orientation(self, None, None);
        self.update_neighbors_at_except_from_facing(pos, block, None, o);
    }
}
