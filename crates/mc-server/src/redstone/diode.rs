//! vanilla `DiodeBlock`, `RepeaterBlock` and `ComparatorBlock` (+ `ComparatorBlockEntity`).
//!
//! OWNERSHIP: agent B.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::ids as B;
use crate::block::props;
use crate::block::shapes::{DirExt, is_face_sturdy_rigid};
use crate::block::{BlockBehaviour, BlockHit, InteractionResult, Orientation, PlaceContext, PosExt, behaviour, flags};
use crate::game::ctx::{Ctx, sound_source};
use crate::ticks::TickPriority;

/// vanilla `DiodeBlock.isDiode` (repeaters and comparators)
#[inline]
pub fn is_diode(s: BlockState) -> bool {
    let b = s.block();
    b == B::REPEATER || b == B::COMPARATOR
}

#[inline]
fn facing(s: BlockState) -> Direction {
    props::FACING.dir(s).unwrap_or(Direction::North)
}

#[inline]
fn powered(s: BlockState) -> bool {
    props::POWERED.bool(s)
}

/// The two diode kinds (vanilla subclasses).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Repeater,
    Comparator,
}

fn kind(s: BlockState) -> Kind {
    if s.block() == B::COMPARATOR { Kind::Comparator } else { Kind::Repeater }
}

/// vanilla `getDelay`: repeater `delay * 2`, comparator 2
fn delay(s: BlockState) -> i32 {
    match kind(s) {
        Kind::Repeater => props::DELAY.int(s) * 2,
        Kind::Comparator => 2,
    }
}

/// vanilla `DiodeBlock.canSurviveOn` (rigid top face)
fn can_survive_on(state: BlockState, pos: BlockPos) -> bool {
    is_face_sturdy_rigid(state, pos, Direction::Up)
}

/// vanilla `DiodeBlock.getInputSignal` (+ `ComparatorBlock.getInputSignal`)
fn input_signal(ctx: &Ctx, pos: BlockPos, state: BlockState) -> i32 {
    let dir = facing(state);
    let target = pos.relative(dir);
    let mut input = ctx.signal(target, dir);
    if input < 15 {
        let ts = ctx.block_state(target);
        input = input.max(if ts.block() == B::REDSTONE_WIRE { props::POWER.int(ts) } else { 0 });
    }
    if kind(state) == Kind::Repeater {
        return input;
    }
    // ComparatorBlock.getInputSignal
    let mut result = input;
    let ts = ctx.block_state(target);
    let tb = behaviour(ts.block());
    if tb.has_analog_output_signal(ts) {
        result = tb.analog_output_signal(ts, ctx, target, dir.opposite());
    } else if result < 15 && ts.physical().redstone_conductor {
        let target2 = target.relative(dir);
        let ts2 = ctx.block_state(target2);
        let frame = item_frame_analog_output(ctx, dir, target2).unwrap_or(i32::MIN);
        let tb2 = behaviour(ts2.block());
        let block = if tb2.has_analog_output_signal(ts2) { tb2.analog_output_signal(ts2, ctx, target2, dir.opposite()) } else { i32::MIN };
        let v = frame.max(block);
        if v != i32::MIN {
            result = v;
        }
    }
    result
}

/// vanilla `ComparatorBlock.getItemFrame` → `ItemFrame.getAnalogOutput`: the single item frame
/// whose box intersects `t_pos` and that faces `dir` (frames are read from their saved data
/// while agent A does not simulate them: `TileX/Y/Z`, `Facing`, `Item`, `ItemRotation`).
pub fn item_frame_analog_output(ctx: &Ctx, dir: Direction, t_pos: BlockPos) -> Option<i32> {
    let frame = crate::entity::types::kind("minecraft:item_frame");
    let glow = crate::entity::types::kind("minecraft:glow_item_frame");
    let area = crate::physics::Aabb::new(
        t_pos.x as f64,
        t_pos.y as f64,
        t_pos.z as f64,
        t_pos.x as f64 + 1.0,
        t_pos.y as f64 + 1.0,
        t_pos.z as f64 + 1.0,
    );
    let mut found: Vec<i32> = Vec::new();
    ctx.level.entities.query(&area, |_, e| {
        if e.base.removed.is_some() || (e.base.kind != frame && e.base.kind != glow) {
            return true;
        }
        let raw = &e.base.raw;
        let (Some(x), Some(y), Some(z)) = (
            raw.get("TileX").and_then(|v| v.as_i32()),
            raw.get("TileY").and_then(|v| v.as_i32()),
            raw.get("TileZ").and_then(|v| v.as_i32()),
        ) else {
            return true;
        };
        let facing = match raw.get("Facing").and_then(|v| v.as_i32()) {
            Some(0) => Direction::Down,
            Some(1) => Direction::Up,
            Some(2) => Direction::North,
            Some(3) => Direction::South,
            Some(4) => Direction::West,
            _ => Direction::East,
        };
        if facing != dir {
            return true;
        }
        // vanilla ItemFrame.calculateBoundingBox
        let (sx, sy, sz) = facing.offset();
        let c = (x as f64 + 0.5 - sx as f64 * 0.46875, y as f64 + 0.5 - sy as f64 * 0.46875, z as f64 + 0.5 - sz as f64 * 0.46875);
        let axis = facing.axis();
        let d = |a: crate::physics::Axis| if axis == a { 0.0625 } else { 0.75 };
        let (dx, dy, dz) = (d(crate::physics::Axis::X), d(crate::physics::Axis::Y), d(crate::physics::Axis::Z));
        let bb = crate::physics::Aabb::new(c.0 - dx / 2.0, c.1 - dy / 2.0, c.2 - dz / 2.0, c.0 + dx / 2.0, c.1 + dy / 2.0, c.2 + dz / 2.0);
        if !bb.intersects(&area) {
            return true;
        }
        let has_item = matches!(raw.get("Item"), Some(mc_nbt::Tag::Compound(c)) if !c.is_empty());
        let rot = raw.get("ItemRotation").and_then(|v| v.as_i32()).unwrap_or(0);
        found.push(if has_item { rot.rem_euclid(8) + 1 } else { 0 });
        true
    });
    if found.len() == 1 { Some(found[0]) } else { None }
}

/// vanilla `DiodeBlock.getAlternateSignal`
fn alternate_signal(ctx: &Ctx, pos: BlockPos, state: BlockState) -> i32 {
    let dir = facing(state);
    let cw = dir.clock_wise();
    let ccw = dir.counter_clock_wise();
    let only_diodes = kind(state) == Kind::Repeater;
    ctx.control_input_signal(pos.relative(cw), cw, only_diodes).max(ctx.control_input_signal(pos.relative(ccw), ccw, only_diodes))
}

/// vanilla `isLocked` (repeaters: a powered diode at the side)
fn is_locked(ctx: &Ctx, pos: BlockPos, state: BlockState) -> bool {
    kind(state) == Kind::Repeater && alternate_signal(ctx, pos, state) > 0
}

fn comparator_subtract(state: BlockState) -> bool {
    props::MODE.str(state) == Some("subtract")
}

/// vanilla `shouldTurnOn` (+ comparator override)
fn should_turn_on(ctx: &Ctx, pos: BlockPos, state: BlockState) -> bool {
    match kind(state) {
        Kind::Repeater => input_signal(ctx, pos, state) > 0,
        Kind::Comparator => {
            let input = input_signal(ctx, pos, state);
            if input == 0 {
                return false;
            }
            let side = alternate_signal(ctx, pos, state);
            if input > side {
                return true;
            }
            input == side && !comparator_subtract(state)
        }
    }
}

/// vanilla `ComparatorBlock.calculateOutputSignal`
fn calculate_output_signal(ctx: &Ctx, pos: BlockPos, state: BlockState) -> i32 {
    let input = input_signal(ctx, pos, state);
    if input == 0 {
        return 0;
    }
    let alt = alternate_signal(ctx, pos, state);
    if alt > input {
        return 0;
    }
    if comparator_subtract(state) { input - alt } else { input }
}

/// The comparator block entity's `OutputSignal`.
fn comparator_output(ctx: &Ctx, pos: BlockPos) -> i32 {
    ctx.level
        .block_entity(pos)
        .and_then(|be| be.logic_as::<crate::block_entity::comparator::ComparatorBlockEntity>())
        .map_or(0, |c| c.output)
}

/// vanilla `DiodeBlock.shouldPrioritize`
fn should_prioritize(ctx: &Ctx, pos: BlockPos, state: BlockState) -> bool {
    let d = facing(state).opposite();
    let os = ctx.block_state(pos.relative(d));
    is_diode(os) && facing(os) != d
}

/// vanilla `DiodeBlock.updateNeighborsInFront`
fn update_neighbors_in_front(ctx: &mut Ctx, pos: BlockPos, state: BlockState, block: Block) {
    let dir = facing(state);
    let opp = pos.relative(dir.opposite());
    let o = crate::block::neighbor::initial_orientation(ctx, Some(dir.opposite()), Some(Direction::Up));
    ctx.neighbor_changed(opp, block, o);
    ctx.update_neighbors_at_except_from_facing(opp, block, Some(dir), o);
}

/// vanilla `DiodeBlock.checkTickOnNeighbor` (+ comparator override)
fn check_tick_on_neighbor(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let block = state.block();
    match kind(state) {
        Kind::Repeater => {
            if is_locked(ctx, pos, state) {
                return;
            }
            let on = powered(state);
            let should = should_turn_on(ctx, pos, state);
            if on != should && !ctx.level.block_ticks.will_tick_this_tick(pos, block) {
                let priority = if should_prioritize(ctx, pos, state) {
                    TickPriority::ExtremelyHigh
                } else if on {
                    TickPriority::VeryHigh
                } else {
                    TickPriority::High
                };
                let d = delay(state);
                ctx.schedule_tick_priority(pos, block, d, priority);
            }
        }
        Kind::Comparator => {
            if ctx.level.block_ticks.will_tick_this_tick(pos, block) {
                return;
            }
            let value = calculate_output_signal(ctx, pos, state);
            let old = comparator_output(ctx, pos);
            if value != old || powered(state) != should_turn_on(ctx, pos, state) {
                let priority = if should_prioritize(ctx, pos, state) { TickPriority::High } else { TickPriority::Normal };
                ctx.schedule_tick_priority(pos, block, 2, priority);
            }
        }
    }
}

/// vanilla `ComparatorBlock.refreshOutputState`
fn refresh_output_state(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let value = calculate_output_signal(ctx, pos, state);
    let mut old = 0;
    if let Some(c) =
        ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<crate::block_entity::comparator::ComparatorBlockEntity>())
    {
        old = c.output;
        c.output = value;
        if old != value {
            ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
        }
    }
    if old != value || !comparator_subtract(state) {
        let source_on = should_turn_on(ctx, pos, state);
        let is_on = powered(state);
        if is_on && !source_on {
            ctx.set_block(pos, props::POWERED.with_bool(state, false), flags::UPDATE_CLIENTS);
        } else if !is_on && source_on {
            ctx.set_block(pos, props::POWERED.with_bool(state, true), flags::UPDATE_CLIENTS);
        }
        update_neighbors_in_front(ctx, pos, state, B::COMPARATOR);
    }
}

pub struct Diode;
pub static DIODE: Diode = Diode;

impl BlockBehaviour for Diode {
    fn class_name(&self) -> &'static str {
        "DiodeBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        let s = props::FACING.with_dir(block.default_state(), place.horizontal_direction().opposite());
        if block == B::REPEATER {
            let locked = is_locked(ctx, place.clicked_pos(), s);
            return Some(props::LOCKED.with_bool(s, locked));
        }
        Some(s)
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let below = pos.below();
        can_survive_on(ctx.block_state(below), below)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, np: BlockPos, ns: BlockState) -> BlockState {
        if dir == Direction::Down && !can_survive_on(ns, np) {
            return BlockState::AIR;
        }
        if kind(state) == Kind::Repeater && dir.axis() != facing(state).axis() {
            return props::LOCKED.with_bool(state, is_locked(ctx, pos, state));
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if kind(state) == Kind::Comparator {
            refresh_output_state(ctx, pos, state);
            return;
        }
        if is_locked(ctx, pos, state) {
            return;
        }
        let on = powered(state);
        let should = should_turn_on(ctx, pos, state);
        if on && !should {
            ctx.set_block(pos, props::POWERED.with_bool(state, false), flags::UPDATE_CLIENTS);
        } else if !on {
            ctx.set_block(pos, props::POWERED.with_bool(state, true), flags::UPDATE_CLIENTS);
            if !should {
                let d = delay(state);
                ctx.schedule_tick_priority(pos, state.block(), d, TickPriority::VeryHigh);
            }
        }
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        if ctx.block_state(pos).block() != state.block() {
            return;
        }
        if self.can_survive(state, ctx, pos) {
            check_tick_on_neighbor(ctx, pos, state);
            return;
        }
        crate::block::behaviours::drop_resources(ctx, state, pos, &crate::item::ItemStack::EMPTY);
        ctx.remove_block(pos, false);
        for d in Direction::ALL {
            ctx.update_neighbors_at(pos.relative(d), state.block());
        }
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _player: Option<usize>, _item: &crate::item::ItemStack) {
        if should_turn_on(ctx, pos, state) {
            ctx.schedule_tick(pos, state.block(), 1);
        }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _old: BlockState, _moved: bool) {
        update_neighbors_in_front(ctx, pos, state, state.block());
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston {
            update_neighbors_in_front(ctx, pos, state, state.block());
        }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> i32 {
        if !powered(state) {
            return 0;
        }
        match kind(state) {
            Kind::Repeater => 15,
            Kind::Comparator => comparator_output(ctx, pos),
        }
    }
    fn signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if facing(state) == dir { self.own_signal(state, ctx, pos) } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        self.signal(state, ctx, pos, dir)
    }
    fn should_redstone_wire_connect_to(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Option<Direction>) -> bool {
        match kind(state) {
            // RepeaterBlock: along its axis
            Kind::Repeater => dir.is_some_and(|d| d == facing(state) || d == facing(state).opposite()),
            // DiodeBlock default (signal source)
            Kind::Comparator => dir.is_some(),
        }
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if !ctx.players[player].abilities.may_build {
            return InteractionResult::Pass;
        }
        match kind(state) {
            Kind::Repeater => {
                // state.cycle(DELAY)
                let d = props::DELAY.int(state);
                let next = if d >= 4 { 1 } else { d + 1 };
                ctx.set_block_and_update(pos, props::DELAY.with_int(state, next));
            }
            Kind::Comparator => {
                let next = props::MODE.with_str(state, if comparator_subtract(state) { "compare" } else { "subtract" });
                let pitch = if comparator_subtract(next) { 0.55 } else { 0.5 };
                ctx.play_block_sound(Some(player), pos, "minecraft:block.comparator.click", sound_source::BLOCKS, 0.3, pitch);
                ctx.set_block(pos, next, flags::UPDATE_CLIENTS);
                if ctx.block_state(pos).block() == B::COMPARATOR {
                    refresh_output_state(ctx, pos, next);
                }
            }
        }
        InteractionResult::Success
    }
}
