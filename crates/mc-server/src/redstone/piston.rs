//! vanilla pistons: `PistonBaseBlock` (quasi-connectivity, block events 0/1/2, `moveBlocks`),
//! `PistonStructureResolver` (push limit 12, slime/honey branching), `PistonHeadBlock`,
//! `MovingPistonBlock` and `PistonMovingBlockEntity` (`tick`, `finalTick`).
//!
//! OWNERSHIP: agent B. Entity pushing (`moveCollidedEntities` / `moveStuckEntities`, entity
//! movement with `MoverType.PISTON`) needs agent A's movement code and is not implemented yet
//! (reported once when a moving block has entities in its path).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::java::JavaHashMap;
use crate::block::ids as B;
use crate::block::props;
use crate::block::tags::keys;
use crate::block::{BlockBehaviour, BlockHit, InteractionResult, Orientation, PlaceContext, PosExt, behaviour, flags};
use crate::block_entity::piston::{PistonMovingBlockEntity, dir_3d, dir_from_3d};
use crate::game::ctx::{Ctx, sound_source};

thread_local! {
    /// vanilla `ServerLevel.handlingTick` (set from the level tick start until block events
    /// are done; see `ticks::set_handling_tick`)
    static HANDLING_TICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn set_handling_tick(v: bool) {
    HANDLING_TICK.with(|c| c.set(v));
}

fn is_handling_tick() -> bool {
    HANDLING_TICK.with(|c| c.get())
}

#[inline]
fn facing(s: BlockState) -> Direction {
    props::FACING.dir(s).unwrap_or(Direction::North)
}

fn is_piston(b: Block) -> bool {
    b == B::PISTON || b == B::STICKY_PISTON
}

fn push_reaction(s: BlockState) -> &'static str {
    s.physical().push_reaction
}

/// vanilla `PistonBaseBlock.isPushable`
pub fn is_pushable(
    ctx: &Ctx,
    state: BlockState,
    pos: BlockPos,
    direction: Direction,
    allow_destroyable: bool,
    connection: Direction,
) -> bool {
    let min_y = ctx.level.dim.min_y;
    let max_y = min_y + ctx.level.dim.height as i32 - 1;
    if pos.y < min_y || pos.y > max_y || !ctx.level.border.is_within_bounds(pos.x as f64, pos.z as f64, 0.0) {
        return false;
    }
    if state.is_air() {
        return true;
    }
    if direction == Direction::Down && pos.y == min_y {
        return false;
    }
    if direction == Direction::Up && pos.y == max_y {
        return false;
    }
    if !is_piston(state.block()) {
        if state.hardness() == -1.0 {
            return false;
        }
        match push_reaction(state) {
            "IMMOVEABLE" => return false,
            "POPPED" => return allow_destroyable,
            "PUSH" => return direction == connection,
            _ => {}
        }
    } else if props::EXTENDED.bool(state) {
        return false;
    }
    !state.physical().block_entity
}

// ---- PistonStructureResolver ---------------------------------------------------------------------

pub struct StructureResolver {
    piston_pos: BlockPos,
    extending: bool,
    start_pos: BlockPos,
    pub push_direction: Direction,
    pub to_push: Vec<BlockPos>,
    pub to_destroy: Vec<BlockPos>,
    piston_direction: Direction,
}

fn is_sticky(s: BlockState) -> bool {
    s.block() == B::SLIME_BLOCK || s.block() == B::HONEY_BLOCK
}

fn can_stick_to_each_other(a: BlockState, b: BlockState) -> bool {
    if a.block() == B::HONEY_BLOCK && b.block() == B::SLIME_BLOCK {
        return false;
    }
    if a.block() == B::SLIME_BLOCK && b.block() == B::HONEY_BLOCK {
        return false;
    }
    is_sticky(a) || is_sticky(b)
}

impl StructureResolver {
    pub fn new(piston_pos: BlockPos, direction: Direction, extending: bool) -> Self {
        let (push_direction, start_pos) = if extending {
            (direction, piston_pos.relative(direction))
        } else {
            (direction.opposite(), piston_pos.relative_n(direction, 2))
        };
        StructureResolver {
            piston_pos,
            extending,
            start_pos,
            push_direction,
            to_push: Vec::new(),
            to_destroy: Vec::new(),
            piston_direction: direction,
        }
    }

    /// vanilla `resolve`
    pub fn resolve(&mut self, ctx: &Ctx) -> bool {
        self.to_push.clear();
        self.to_destroy.clear();
        let next = ctx.block_state(self.start_pos);
        if !is_pushable(ctx, next, self.start_pos, self.push_direction, false, self.piston_direction) {
            if self.extending && push_reaction(next) == "POPPED" {
                self.to_destroy.push(self.start_pos);
                return true;
            }
            return false;
        }
        if !self.add_block_line(ctx, self.start_pos, self.push_direction) {
            return false;
        }
        let mut i = 0;
        while i < self.to_push.len() {
            let p = self.to_push[i];
            if is_sticky(ctx.block_state(p)) && !self.add_branching_blocks(ctx, p) {
                return false;
            }
            i += 1;
        }
        true
    }

    fn add_block_line(&mut self, ctx: &Ctx, start: BlockPos, direction: Direction) -> bool {
        let mut next = ctx.block_state(start);
        if next.is_air()
            || !is_pushable(ctx, next, start, self.push_direction, false, direction)
            || start == self.piston_pos
            || self.to_push.contains(&start)
        {
            return true;
        }
        let mut block_count = 1;
        if 1 + self.to_push.len() > 12 {
            return false;
        }
        while is_sticky(next) {
            let p = start.relative_n(self.push_direction.opposite(), block_count);
            let previous = next;
            next = ctx.block_state(p);
            if next.is_air()
                || !can_stick_to_each_other(previous, next)
                || !is_pushable(ctx, next, p, self.push_direction, false, self.push_direction.opposite())
                || p == self.piston_pos
            {
                break;
            }
            block_count += 1;
            if block_count as usize + self.to_push.len() > 12 {
                return false;
            }
        }
        let mut blocks_added = 0usize;
        for i in (0..block_count).rev() {
            self.to_push.push(start.relative_n(self.push_direction.opposite(), i));
            blocks_added += 1;
        }
        let mut i2 = 1;
        loop {
            let p2 = start.relative_n(self.push_direction, i2);
            if let Some(collision) = self.to_push.iter().position(|q| *q == p2) {
                self.reorder_list_at_collision(blocks_added, collision);
                for j in 0..=(collision + blocks_added) {
                    let bp = self.to_push[j];
                    if is_sticky(ctx.block_state(bp)) && !self.add_branching_blocks(ctx, bp) {
                        return false;
                    }
                }
                return true;
            }
            let n2 = ctx.block_state(p2);
            if n2.is_air() {
                return true;
            }
            if !is_pushable(ctx, n2, p2, self.push_direction, true, self.push_direction) || p2 == self.piston_pos {
                return false;
            }
            if push_reaction(n2) == "POPPED" {
                self.to_destroy.push(p2);
                return true;
            }
            if self.to_push.len() >= 12 {
                return false;
            }
            self.to_push.push(p2);
            blocks_added += 1;
            i2 += 1;
        }
    }

    /// vanilla `reorderListAtCollision`
    fn reorder_list_at_collision(&mut self, blocks_added: usize, collision: usize) {
        let n = self.to_push.len();
        let head: Vec<BlockPos> = self.to_push[..collision].to_vec();
        let last_line: Vec<BlockPos> = self.to_push[n - blocks_added..].to_vec();
        let collision_to_line: Vec<BlockPos> = self.to_push[collision..n - blocks_added].to_vec();
        self.to_push.clear();
        self.to_push.extend(head);
        self.to_push.extend(last_line);
        self.to_push.extend(collision_to_line);
    }

    /// vanilla `addBranchingBlocks`
    fn add_branching_blocks(&mut self, ctx: &Ctx, from: BlockPos) -> bool {
        use crate::block::shapes::DirExt;
        let from_state = ctx.block_state(from);
        for d in Direction::ALL {
            if d.axis() == self.push_direction.axis() {
                continue;
            }
            let np = from.relative(d);
            let ns = ctx.block_state(np);
            if can_stick_to_each_other(ns, from_state) && !self.add_block_line(ctx, np, d) {
                return false;
            }
        }
        true
    }
}

// ---- PistonBaseBlock ----------------------------------------------------------------------------------

/// vanilla `PistonBaseBlock.getNeighborSignal` (incl. quasi-connectivity from the block above)
fn neighbor_signal(ctx: &Ctx, pos: BlockPos, push: Direction) -> bool {
    for d in Direction::ALL {
        if d != push && ctx.has_signal(pos.relative(d), d) {
            return true;
        }
    }
    if ctx.has_signal(pos, Direction::Down) {
        return true;
    }
    let above = pos.above();
    for d in Direction::ALL {
        if d != Direction::Down && ctx.has_signal(above.relative(d), d) {
            return true;
        }
    }
    false
}

/// vanilla `PistonBaseBlock.checkIfExtend`
fn check_if_extend(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let dir = facing(state);
    let extend = neighbor_signal(ctx, pos, dir);
    let extended = props::EXTENDED.bool(state);
    if extend && !extended {
        let mut r = StructureResolver::new(pos, dir, true);
        if r.resolve(ctx) {
            ctx.block_event(pos, state.block(), 0, dir_3d(dir));
        }
        return;
    }
    if !extend && extended {
        let pushed_pos = pos.relative_n(dir, 2);
        let pushed = ctx.block_state(pushed_pos);
        let mut event = 1;
        if pushed.block() == B::MOVING_PISTON
            && facing(pushed) == dir
            && let Some(be) = ctx.level.block_entity(pushed_pos).and_then(|b| b.logic_as::<PistonMovingBlockEntity>())
            && be.extending
            && (be.get_progress(0.0) < 0.5 || ctx.game_time() == be.last_ticked || is_handling_tick())
        {
            event = 2;
        }
        ctx.block_event(pos, state.block(), event, dir_3d(dir));
    }
}

/// Install a moving-piston block entity (vanilla `level.setBlockEntity(MovingPistonBlock
/// .newMovingBlockEntity(...))`).
fn set_moving_block_entity(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    moved: BlockState,
    dir: Direction,
    extending: bool,
    source: bool,
) {
    let be = crate::block_entity::new_block_entity(
        "minecraft:piston",
        pos,
        state,
        Box::new(PistonMovingBlockEntity::new(moved, dir, extending, source)),
    );
    if let Some(be) = be {
        ctx.level.set_block_entity(be);
    }
}

fn sticky_type(b: Block) -> &'static str {
    if b == B::STICKY_PISTON { "sticky" } else { "normal" }
}

/// vanilla `PistonBaseBlock.moveBlocks`
fn move_blocks(ctx: &mut Ctx, piston_pos: BlockPos, direction: Direction, extending: bool, piston_block: Block) -> bool {
    let arm_pos = piston_pos.relative(direction);
    if !extending && ctx.block_state(arm_pos).block() == B::PISTON_HEAD {
        ctx.set_block(arm_pos, BlockState::AIR, 276);
    }
    let mut resolver = StructureResolver::new(piston_pos, direction, extending);
    if !resolver.resolve(ctx) {
        return false;
    }
    let mut delete_after_move: JavaHashMap<BlockState> = JavaHashMap::new();
    let to_push = resolver.to_push.clone();
    let mut to_push_shapes = Vec::with_capacity(to_push.len());
    for &p in &to_push {
        let s = ctx.block_state(p);
        to_push_shapes.push(s);
        delete_after_move.put(p, s);
    }
    let to_destroy = resolver.to_destroy.clone();
    let mut to_update: Vec<BlockState> = Vec::with_capacity(to_push.len() + to_destroy.len());
    let push_direction = if extending { direction } else { direction.opposite() };
    for &p2 in to_destroy.iter().rev() {
        let s2 = ctx.block_state(p2);
        crate::block::behaviours::drop_resources(ctx, s2, p2, &crate::item::ItemStack::EMPTY);
        ctx.set_block(p2, BlockState::AIR, flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE);
        ctx.game_event(crate::block::game_event::BLOCK_DESTROY, p2, None);
        to_update.push(s2);
    }
    for (i3, &p3) in to_push.iter().enumerate().rev() {
        let current = ctx.block_state(p3);
        let p4 = p3.relative(push_direction);
        delete_after_move.remove(p4);
        let actual = props::FACING.with_dir(B::MOVING_PISTON.default_state(), direction);
        ctx.set_block(p4, actual, 324);
        set_moving_block_entity(ctx, p4, actual, to_push_shapes[i3], direction, extending, false);
        to_update.push(current);
    }
    if extending {
        let head = props::TYPE.with_str(props::FACING.with_dir(B::PISTON_HEAD.default_state(), direction), sticky_type(piston_block));
        let moving = props::TYPE.with_str(props::FACING.with_dir(B::MOVING_PISTON.default_state(), direction), sticky_type(piston_block));
        delete_after_move.remove(arm_pos);
        ctx.set_block(arm_pos, moving, 324);
        set_moving_block_entity(ctx, arm_pos, moving, head, direction, true, true);
    }
    let air = BlockState::AIR;
    let deleted = delete_after_move.iter_ordered();
    for (p, _) in &deleted {
        ctx.set_block(*p, air, 82);
    }
    for (p5, old) in &deleted {
        behaviour(old.block()).update_indirect_neighbour_shapes(*old, ctx, *p5, flags::UPDATE_CLIENTS, flags::UPDATE_LIMIT);
        ctx.update_neighbour_shapes(air, *p5, flags::UPDATE_CLIENTS, flags::UPDATE_LIMIT);
        behaviour(air.block()).update_indirect_neighbour_shapes(air, ctx, *p5, flags::UPDATE_CLIENTS, flags::UPDATE_LIMIT);
    }
    let o = crate::block::neighbor::initial_orientation(ctx, Some(resolver.push_direction), None);
    let mut k = 0;
    for &p6 in to_destroy.iter().rev() {
        let s4 = to_update[k];
        k += 1;
        behaviour(s4.block()).affect_neighbors_after_removal(s4, ctx, p6, false);
        behaviour(s4.block()).update_indirect_neighbour_shapes(s4, ctx, p6, flags::UPDATE_CLIENTS, flags::UPDATE_LIMIT);
        ctx.update_neighbors_at_except_from_facing(p6, s4.block(), None, o);
    }
    for &p7 in to_push.iter().rev() {
        let b = to_update[k].block();
        k += 1;
        ctx.update_neighbors_at_except_from_facing(p7, b, None, o);
    }
    if extending {
        ctx.update_neighbors_at_except_from_facing(arm_pos, B::PISTON_HEAD, None, o);
    }
    true
}

pub struct PistonBase;
pub static PISTON_BASE: PistonBase = PistonBase;

impl BlockBehaviour for PistonBase {
    fn class_name(&self) -> &'static str {
        "PistonBaseBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(props::EXTENDED.with_bool(props::FACING.with_dir(block.default_state(), place.nearest_looking_direction().opposite()), false))
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _player: Option<usize>, _item: &crate::item::ItemStack) {
        check_if_extend(ctx, pos, state);
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        check_if_extend(ctx, pos, state);
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() != state.block() && ctx.level.block_entity(pos).is_none() {
            check_if_extend(ctx, pos, state);
        }
    }
    fn trigger_event(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, b0: i32, b1: i32) -> bool {
        let direction = facing(state);
        let extended_state = props::EXTENDED.with_bool(state, true);
        let extend = neighbor_signal(ctx, pos, direction);
        if extend && (b0 == 1 || b0 == 2) {
            ctx.set_block(pos, extended_state, flags::UPDATE_CLIENTS);
            return false;
        }
        if !extend && b0 == 0 {
            return false;
        }
        let block = state.block();
        if b0 == 0 {
            if move_blocks(ctx, pos, direction, true, block) {
                ctx.set_block(pos, extended_state, 67);
                let pitch = ctx.level.random.next_float() * 0.25 + 0.6;
                ctx.play_block_sound(None, pos, "minecraft:block.piston.extend", sound_source::BLOCKS, 0.5, pitch);
                ctx.game_event(crate::block::game_event::BLOCK_ACTIVATE, pos, None);
                return true;
            }
            return false;
        }
        if b0 == 1 || b0 == 2 {
            let prev = pos.relative(direction);
            if ctx.level.block_entity(prev).is_some_and(|b| b.logic_as::<PistonMovingBlockEntity>().is_some()) {
                final_tick(ctx, prev);
            }
            let moving = props::TYPE.with_str(props::FACING.with_dir(B::MOVING_PISTON.default_state(), direction), sticky_type(block));
            ctx.set_block(pos, moving, 276);
            let moved = props::FACING.with_dir(block.default_state(), dir_from_3d(b1 & 7));
            set_moving_block_entity(ctx, pos, moving, moved, direction, false, true);
            ctx.update_neighbors_at(pos, B::MOVING_PISTON);
            ctx.update_neighbour_shapes(moving, pos, flags::UPDATE_CLIENTS, flags::UPDATE_LIMIT);
            if block == B::STICKY_PISTON {
                let two = pos.relative_n(direction, 2);
                let moving_state = ctx.block_state(two);
                let mut piston_piece = false;
                if moving_state.block() == B::MOVING_PISTON {
                    let hit = ctx
                        .level
                        .block_entity(two)
                        .and_then(|b| b.logic_as::<PistonMovingBlockEntity>())
                        .is_some_and(|e| e.direction == direction && e.extending);
                    if hit {
                        final_tick(ctx, two);
                        piston_piece = true;
                    }
                }
                if !piston_piece {
                    if b0 == 1
                        && !moving_state.is_air()
                        && is_pushable(ctx, moving_state, two, direction.opposite(), false, direction)
                        && (push_reaction(moving_state) == "PUSH_PULL" || is_piston(moving_state.block()))
                    {
                        move_blocks(ctx, pos, direction, false, block);
                    } else {
                        ctx.remove_block(pos.relative(direction), false);
                    }
                }
            } else {
                ctx.remove_block(pos.relative(direction), false);
            }
            let pitch = ctx.level.random.next_float() * 0.15 + 0.6;
            ctx.play_block_sound(None, pos, "minecraft:block.piston.contract", sound_source::BLOCKS, 0.5, pitch);
            ctx.game_event(crate::block::game_event::BLOCK_DEACTIVATE, pos, None);
            return true;
        }
        true
    }
}

// ---- PistonHeadBlock -------------------------------------------------------------------------------------

pub struct PistonHead;
pub static PISTON_HEAD: PistonHead = PistonHead;

/// vanilla `PistonHeadBlock.isFittingBase`
fn is_fitting_base(arm: BlockState, base: BlockState) -> bool {
    let want = if props::TYPE.str(arm) == Some("normal") { B::PISTON } else { B::STICKY_PISTON };
    base.block() == want && props::EXTENDED.bool(base) && facing(base) == facing(arm)
}

impl BlockBehaviour for PistonHead {
    fn class_name(&self) -> &'static str {
        "PistonHeadBlock"
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        // vanilla: player.preventsBlockDrops() (creative) → destroy the base without drops
        if ctx.players[player].has_infinite_materials() {
            let base = pos.relative(facing(state).opposite());
            if is_fitting_base(state, ctx.block_state(base)) {
                ctx.destroy_block(base, false, None, flags::UPDATE_LIMIT);
            }
        }
        crate::block::player_will_destroy_default(ctx, pos, state, player)
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        let base = pos.relative(facing(state).opposite());
        if is_fitting_base(state, ctx.block_state(base)) {
            ctx.destroy_block(base, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir.opposite() == facing(state) && !self.can_survive(state, ctx, pos) { BlockState::AIR } else { state }
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let base = ctx.block_state(pos.relative(facing(state).opposite()));
        is_fitting_base(state, base) || (base.block() == B::MOVING_PISTON && facing(base) == facing(state))
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, changed: Block, o: Option<Orientation>, _moved: bool) {
        if self.can_survive(state, ctx, pos) {
            let back = facing(state).opposite();
            ctx.neighbor_changed(pos.relative(back), changed, o.map(|o| o.with_front(back)));
        }
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}

// ---- MovingPistonBlock ----------------------------------------------------------------------------------

pub struct MovingPiston;
pub static MOVING_PISTON: MovingPiston = MovingPiston;

impl BlockBehaviour for MovingPiston {
    fn class_name(&self) -> &'static str {
        "MovingPistonBlock"
    }
    fn destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
        let rel = pos.relative(facing(state).opposite());
        let bs = ctx.block_state(rel);
        if is_piston(bs.block()) && props::EXTENDED.bool(bs) {
            ctx.remove_block(rel, false);
        }
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _player: usize, _hit: &BlockHit) -> InteractionResult {
        if ctx.level.block_entity(pos).is_none() {
            ctx.remove_block(pos, false);
            return InteractionResult::Consume;
        }
        InteractionResult::Pass
    }
    /// vanilla `getDrops`: the moved state's drops
    fn custom_drops(&self) -> bool {
        true
    }
    fn drops(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, tool: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        let moved = ctx.level.block_entity(pos).and_then(|b| b.logic_as::<PistonMovingBlockEntity>()).map(|e| e.moved_state);
        match moved {
            Some(m) if !m.is_air() => behaviour(m.block()).drops(m, ctx, pos, tool),
            _ => Vec::new(),
        }
    }
}

// ---- PistonMovingBlockEntity logic ----------------------------------------------------------------------

/// vanilla `PistonMovingBlockEntity.finalTick` on the block entity at `pos` (if any).
pub fn final_tick(ctx: &mut Ctx, pos: BlockPos) {
    let Some(be) = ctx.level.block_entity(pos).and_then(|b| b.logic_as::<PistonMovingBlockEntity>()) else { return };
    if be.progress_o >= 1.0 {
        return;
    }
    let (source, moved, push_dir) = (be.is_source_piston, be.moved_state, be.movement_direction());
    ctx.level.remove_block_entity(pos);
    finish_moving_block(ctx, pos, source, moved, push_dir);
}

/// The part of `finalTick` after the block entity was removed (also used from
/// `preRemoveSideEffects`, where the block entity is already gone).
fn finish_moving_block(ctx: &mut Ctx, pos: BlockPos, source: bool, moved: BlockState, push_dir: Direction) {
    if ctx.block_state(pos).block() == B::MOVING_PISTON {
        let new_state = if source { BlockState::AIR } else { crate::block::commands::update_from_neighbour_shapes(ctx, moved, pos) };
        ctx.set_block_and_update(pos, new_state);
        let o = crate::block::neighbor::initial_orientation(ctx, Some(push_dir), None);
        ctx.neighbor_changed(pos, new_state.block(), o);
    }
}

/// vanilla `PistonMovingBlockEntity.preRemoveSideEffects` → `finalTick` (the block at `pos` was
/// replaced; `be` is the removed block entity).
pub fn pre_remove_final_tick(ctx: &mut Ctx, pos: BlockPos, be: &PistonMovingBlockEntity) {
    if be.progress_o < 1.0 {
        finish_moving_block(ctx, pos, be.is_source_piston, be.moved_state, be.movement_direction());
    }
}

/// vanilla `PistonMovingBlockEntity.tick` (the block entity is taken out of the chunk while it
/// ticks; removing it = not putting it back, which `put_back_block_entity` does when the block
/// changed).
pub fn tick_moving(ctx: &mut Ctx, pos: BlockPos, _state: BlockState, be: &mut PistonMovingBlockEntity) {
    be.last_ticked = ctx.game_time();
    be.progress_o = be.progress;
    if be.progress_o >= 1.0 {
        if ctx.block_state(pos).block() == B::MOVING_PISTON {
            let new_state = crate::block::commands::update_from_neighbour_shapes(ctx, be.moved_state, pos);
            if new_state.is_air() {
                ctx.set_block(pos, be.moved_state, 340);
                crate::block::update::update_or_destroy(ctx, be.moved_state, new_state, pos, flags::UPDATE_ALL, flags::UPDATE_LIMIT);
                return;
            }
            let new_state = if props::WATERLOGGED.bool(new_state) { props::WATERLOGGED.with_bool(new_state, false) } else { new_state };
            ctx.set_block(pos, new_state, 67);
            let o = crate::block::neighbor::initial_orientation(ctx, Some(be.movement_direction()), None);
            ctx.neighbor_changed(pos, new_state.block(), o);
        }
        // removed either way (vanilla removeBlockEntity before the checks)
        be.progress = 2.0;
        return;
    }
    let new_progress = be.progress + 0.5;
    report_entity_pushing(ctx, pos, be, new_progress);
    be.progress = new_progress;
    if be.progress >= 1.0 {
        be.progress = 1.0;
    }
}

/// `moveCollidedEntities` / `moveStuckEntities` are agent A's movement code; until then this
/// only reports (once) that an entity was in a moving block's way.
fn report_entity_pushing(ctx: &Ctx, pos: BlockPos, be: &PistonMovingBlockEntity, _new_progress: f32) {
    let area = crate::physics::Aabb::new(
        pos.x as f64 - 1.0,
        pos.y as f64 - 1.0,
        pos.z as f64 - 1.0,
        pos.x as f64 + 2.0,
        pos.y as f64 + 2.5,
        pos.z as f64 + 2.0,
    );
    let mut any = ctx.players.iter().any(|p| p.level == ctx.li && p.bounding_box().intersects(&area));
    if !any {
        ctx.level.entities.query(&area, |_, e| {
            any |= e.base.bb().intersects(&area);
            !any
        });
    }
    if any {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                "unimplemented: piston entity pushing (moveCollidedEntities, agent A); first near {pos:?}, moving {:?}",
                be.moved_state
            )
        });
    }
}

/// `true` if the block entity removed itself during its tick.
pub fn removed_itself(be: &PistonMovingBlockEntity) -> bool {
    be.progress > 1.0
}

/// Tag used by the fire / lava code (`keys::FIRE` is the vanilla `BlockTags.FIRE`).
pub fn is_fire(s: BlockState) -> bool {
    keys::FIRE.state(s)
}
