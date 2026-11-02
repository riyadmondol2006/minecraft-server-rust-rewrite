//! vanilla `RedstoneWireBlock` with `DefaultRedstoneWireEvaluator` (default feature flags) and
//! `ExperimentalRedstoneWireEvaluator` (the `minecraft:redstone_experiments` feature).
//!
//! OWNERSHIP: agent B.
//!
//! Exactness notes:
//! * vanilla's `shouldSignal` is a field of the (singleton) wire block toggled off while a
//!   wire computes its block signal; here it is a thread-local flag with the same scope.
//! * `DefaultRedstoneWireEvaluator` notifies the wire and its six neighbours through a
//!   `java.util.HashSet<BlockPos>`; the update order is that set's iteration order
//!   ([`java_hash_set_order`]), which depends on `BlockPos.hashCode` — reproduced exactly.

use std::cell::Cell;

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::ids as B;
use crate::block::props::{self, Prop};
use crate::block::shapes::is_face_sturdy;
use crate::block::{BlockBehaviour, BlockHit, HORIZONTAL, InteractionResult, Orientation, PlaceContext, PosExt, behaviour, flags};
use crate::game::ctx::Ctx;

thread_local! {
    /// vanilla `RedstoneWireBlock.shouldSignal`
    static SHOULD_SIGNAL: Cell<bool> = const { Cell::new(true) };
}

#[inline]
fn should_signal() -> bool {
    SHOULD_SIGNAL.with(|c| c.get())
}

/// vanilla `RedstoneSide`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Up,
    Side,
    None,
}

impl Side {
    #[inline]
    pub fn is_connected(self) -> bool {
        self != Side::None
    }
    fn name(self) -> &'static str {
        match self {
            Side::Up => "up",
            Side::Side => "side",
            Side::None => "none",
        }
    }
}

/// vanilla `RedstoneWireBlock.PROPERTY_BY_DIRECTION`
fn side_prop(d: Direction) -> Option<&'static Prop> {
    match d {
        Direction::North => Some(&props::NORTH),
        Direction::East => Some(&props::EAST),
        Direction::South => Some(&props::SOUTH),
        Direction::West => Some(&props::WEST),
        _ => None,
    }
}

#[inline]
pub fn side(state: BlockState, d: Direction) -> Side {
    match side_prop(d).and_then(|p| p.str(state)) {
        Some("up") => Side::Up,
        Some("side") => Side::Side,
        _ => Side::None,
    }
}

#[inline]
fn with_side(state: BlockState, d: Direction, s: Side) -> BlockState {
    match side_prop(d) {
        Some(p) => p.with_str(state, s.name()),
        None => state,
    }
}

#[inline]
pub fn power(state: BlockState) -> i32 {
    props::POWER.int(state)
}

fn cross_state() -> BlockState {
    let mut s = B::REDSTONE_WIRE.default_state();
    for d in HORIZONTAL {
        s = with_side(s, d, Side::Side);
    }
    s
}

fn is_cross(s: BlockState) -> bool {
    HORIZONTAL.iter().all(|d| side(s, *d).is_connected())
}

fn is_dot(s: BlockState) -> bool {
    !HORIZONTAL.iter().any(|d| side(s, *d).is_connected())
}

/// `state.isRedstoneConductor(level, pos)`
#[inline]
fn conductor(s: BlockState) -> bool {
    s.physical().redstone_conductor
}

/// vanilla `RedstoneWireBlock.canSurviveOn`
fn can_survive_on(state: BlockState, pos: BlockPos) -> bool {
    is_face_sturdy(state, pos, Direction::Up) || state.block() == B::HOPPER
}

/// vanilla `RedstoneWireBlock.shouldConnectTo(state, level, pos, direction)`
fn should_connect_to_state(ctx: &Ctx, s: BlockState, pos: BlockPos, dir: Option<Direction>) -> bool {
    behaviour(s.block()).should_redstone_wire_connect_to(s, ctx, pos, dir)
}

fn should_connect_to(ctx: &Ctx, pos: BlockPos) -> bool {
    should_connect_to_state(ctx, ctx.block_state(pos), pos, None)
}

/// vanilla `RedstoneWireBlock.getConnectingSide(level, pos, direction, canConnectUp)`
fn connecting_side(ctx: &Ctx, pos: BlockPos, dir: Direction, can_connect_up: bool) -> Side {
    let rel = pos.relative(dir);
    let rs = ctx.block_state(rel);
    if can_connect_up {
        let placeable_above = crate::block::registry::is_instance(rs.block(), "TrapDoorBlock") || can_survive_on(rs, rel);
        if placeable_above && should_connect_to(ctx, rel.above()) {
            if is_face_sturdy(rs, rel, dir.opposite()) {
                return Side::Up;
            }
            return Side::Side;
        }
    }
    if should_connect_to_state(ctx, rs, rel, Some(dir)) || (!conductor(rs) && should_connect_to(ctx, rel.below())) {
        return Side::Side;
    }
    Side::None
}

/// vanilla `getConnectingSide(level, pos, direction)` (`canConnectUp` = no conductor above)
fn connecting_side_auto(ctx: &Ctx, pos: BlockPos, dir: Direction) -> Side {
    let up = !conductor(ctx.block_state(pos.above()));
    connecting_side(ctx, pos, dir, up)
}

/// vanilla `RedstoneWireBlock.getMissingConnections`
fn missing_connections(ctx: &Ctx, mut state: BlockState, pos: BlockPos) -> BlockState {
    let can_connect_up = !conductor(ctx.block_state(pos.above()));
    for d in HORIZONTAL {
        if !side(state, d).is_connected() {
            let sc = connecting_side(ctx, pos, d, can_connect_up);
            state = with_side(state, d, sc);
        }
    }
    state
}

/// vanilla `RedstoneWireBlock.getConnectionState`
pub fn connection_state(ctx: &Ctx, state: BlockState, pos: BlockPos) -> BlockState {
    let was_dot = is_dot(state);
    let base = props::POWER.with_int(B::REDSTONE_WIRE.default_state(), power(state));
    let mut s = missing_connections(ctx, base, pos);
    if was_dot && is_dot(s) {
        return s;
    }
    let north = side(s, Direction::North).is_connected();
    let south = side(s, Direction::South).is_connected();
    let east = side(s, Direction::East).is_connected();
    let west = side(s, Direction::West).is_connected();
    let ns_empty = !north && !south;
    let ew_empty = !east && !west;
    if !west && ns_empty {
        s = with_side(s, Direction::West, Side::Side);
    }
    if !east && ns_empty {
        s = with_side(s, Direction::East, Side::Side);
    }
    if !north && ew_empty {
        s = with_side(s, Direction::North, Side::Side);
    }
    if !south && ew_empty {
        s = with_side(s, Direction::South, Side::Side);
    }
    s
}

/// vanilla `RedstoneWireBlock.getBlockSignal` (wires do not count as sources meanwhile)
pub fn block_signal(ctx: &Ctx, pos: BlockPos) -> i32 {
    SHOULD_SIGNAL.with(|c| c.set(false));
    let v = ctx.best_neighbor_signal(pos);
    SHOULD_SIGNAL.with(|c| c.set(true));
    v
}

/// vanilla `RedstoneWireEvaluator.getWireSignal`
#[inline]
fn wire_signal(state: BlockState) -> i32 {
    if state.block() == B::REDSTONE_WIRE { power(state) } else { 0 }
}

/// vanilla `RedstoneWireEvaluator.getIncomingWireSignal` (with an override for the
/// experimental evaluator's pending powers)
fn incoming_wire_signal(ctx: &Ctx, pos: BlockPos, pending: Option<&Pending>) -> i32 {
    let ws = |p: BlockPos, s: BlockState| -> i32 {
        if let Some(pd) = pending
            && let Some(v) = pd.get(p)
        {
            return unpack_power(v);
        }
        wire_signal(s)
    };
    let mut w = 0;
    for d in HORIZONTAL {
        let n = pos.relative(d);
        let ns = ctx.block_state(n);
        w = w.max(ws(n, ns));
        let above = pos.above();
        if conductor(ns) && !conductor(ctx.block_state(above)) {
            let an = n.above();
            w = w.max(ws(an, ctx.block_state(an)));
        } else if !conductor(ns) {
            let bn = n.below();
            w = w.max(ws(bn, ctx.block_state(bn)));
        }
    }
    (w - 1).max(0)
}

/// `java.util.HashSet<BlockPos>` iteration order (see [`super::java`]).
pub fn java_hash_set_order(positions: &[BlockPos]) -> Vec<BlockPos> {
    let mut m = super::java::JavaHashMap::new();
    for &p in positions {
        m.put(p, ());
    }
    m.iter_ordered().into_iter().map(|(p, _)| p).collect()
}

/// vanilla `DefaultRedstoneWireEvaluator.updatePowerStrength`
fn default_update_power_strength(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let target = {
        let bs = block_signal(ctx, pos);
        if bs == 15 { bs } else { bs.max(incoming_wire_signal(ctx, pos, None)) }
    };
    if power(state) != target {
        if ctx.block_state(pos) == state {
            ctx.set_block(pos, props::POWER.with_int(state, target), flags::UPDATE_CLIENTS);
        }
        for p in seven_in_hash_set_order(pos) {
            ctx.update_neighbors_at(p, B::REDSTONE_WIRE);
        }
    }
}

/// [`java_hash_set_order`] of `pos` and its six neighbours (`Direction.values()` order), without
/// allocating: 7 distinct positions in a fresh `HashSet` (capacity 16) iterate by bucket, then
/// insertion index.
pub fn seven_in_hash_set_order(pos: BlockPos) -> [BlockPos; 7] {
    let mut v = [pos; 7];
    for (i, d) in Direction::ALL.into_iter().enumerate() {
        v[i + 1] = pos.relative(d);
    }
    let mut keyed = [(0u32, 0usize); 7];
    for (i, p) in v.iter().enumerate() {
        let h = super::java::block_pos_hash(*p);
        keyed[i] = (((h ^ ((h as u32) >> 16) as i32) & 15) as u32, i);
    }
    keyed.sort_unstable();
    let mut out = [pos; 7];
    for (k, (_, i)) in keyed.iter().enumerate() {
        out[k] = v[*i];
    }
    out
}

// ---- experimental evaluator --------------------------------------------------------------------

/// `Object2IntLinkedOpenHashMap<BlockPos>` of packed (orientation << 4 | power), insertion order
#[derive(Default)]
struct Pending {
    order: Vec<BlockPos>,
    map: std::collections::HashMap<BlockPos, i32>,
}

impl Pending {
    fn get(&self, p: BlockPos) -> Option<i32> {
        self.map.get(&p).copied()
    }
    /// vanilla `setPower` (keeps the first orientation)
    fn set_power(&mut self, p: BlockPos, power: i32, o: Orientation) {
        match self.map.get_mut(&p) {
            Some(v) => *v = ((*v >> 4) << 4) | power,
            None => {
                self.map.insert(p, ((o.index() as i32) << 4) | power);
                self.order.push(p);
            }
        }
    }
}

#[inline]
fn unpack_power(v: i32) -> i32 {
    v & 15
}
#[inline]
fn unpack_orientation(v: i32) -> Orientation {
    Orientation::from_index((v >> 4) as u8).unwrap_or(Orientation::of(
        Direction::Up,
        Direction::North,
        crate::block::orientation::SideBias::Left,
    ))
}

struct Experimental {
    to_turn_off: std::collections::VecDeque<BlockPos>,
    to_turn_on: std::collections::VecDeque<BlockPos>,
    updated: Pending,
}

impl Experimental {
    fn enqueue_neighbor_wire(&mut self, ctx: &Ctx, pos: BlockPos, new_from: i32, o: Orientation, allow_off: bool) {
        let state = ctx.block_state(pos);
        if state.block() != B::REDSTONE_WIRE {
            return;
        }
        let to = match self.updated.get(pos) {
            Some(v) => unpack_power(v),
            None => wire_signal(state),
        };
        if to < new_from - 1 && !self.to_turn_on.contains(&pos) {
            self.to_turn_on.push_back(pos);
            self.updated.set_power(pos, to, o);
        }
        if allow_off && to > new_from && !self.to_turn_off.contains(&pos) {
            self.to_turn_off.push_back(pos);
            self.updated.set_power(pos, to, o);
        }
    }
    fn propagate(&mut self, ctx: &Ctx, pos: BlockPos, new_power: i32, o: Orientation, allow_off: bool) {
        for h in o.horizontal_directions() {
            self.enqueue_neighbor_wire(ctx, pos.relative(h), new_power, o.with_front(h), allow_off);
        }
        for v in o.vertical_directions() {
            let off = pos.relative(v);
            let solid = conductor(ctx.block_state(off));
            for h in o.horizontal_directions() {
                let n = pos.relative(h);
                // vanilla: up and not solid, or down and the side block not a conductor
                if (v == Direction::Up && !solid) || (v == Direction::Down && !conductor(ctx.block_state(n))) {
                    self.enqueue_neighbor_wire(ctx, off.relative(h), new_power, o.with_front(h), allow_off);
                }
            }
        }
    }
    fn calculate(&mut self, ctx: &Ctx, initial: BlockPos, io: Orientation) {
        let is = ctx.block_state(initial);
        if is.block() == B::REDSTONE_WIRE {
            self.updated.set_power(initial, power(is), io);
            self.to_turn_off.push_back(initial);
        } else {
            self.propagate(ctx, initial, 0, io, true);
        }
        while let Some(pos) = self.to_turn_off.pop_front() {
            let packed = self.updated.get(pos).unwrap_or(0);
            let o = unpack_orientation(packed);
            let old = unpack_power(packed);
            let bp = block_signal(ctx, pos);
            let wp = incoming_wire_signal(ctx, pos, Some(&self.updated));
            let new = bp.max(wp);
            let to_set = if new < old {
                if bp > 0 && !self.to_turn_on.contains(&pos) {
                    self.to_turn_on.push_back(pos);
                }
                0
            } else {
                new
            };
            if to_set != old {
                self.updated.set_power(pos, to_set, o);
            }
            self.propagate(ctx, pos, to_set, o, old > new);
        }
        while let Some(pos) = self.to_turn_on.pop_front() {
            let packed = self.updated.get(pos).unwrap_or(0);
            let old = unpack_power(packed);
            let bp = block_signal(ctx, pos);
            let wp = incoming_wire_signal(ctx, pos, Some(&self.updated));
            let new = bp.max(wp);
            let o = unpack_orientation(packed);
            if new > old {
                self.updated.set_power(pos, new, o);
            } else if new < old {
                tracing::error!("Turning off wire while trying to turn it on. Should not happen. ({pos:?})");
            }
            self.propagate(ctx, pos, new, o, false);
        }
    }
}

/// vanilla `ExperimentalRedstoneWireEvaluator.isConnected`
fn exp_is_connected(state: BlockState, d: Direction) -> bool {
    match side_prop(d) {
        None => d == Direction::Down,
        Some(_) => side(state, d).is_connected(),
    }
}

/// vanilla `ExperimentalRedstoneWireEvaluator.updatePowerStrength`
fn experimental_update_power_strength(ctx: &mut Ctx, initial: BlockPos, orientation: Option<Orientation>, shape_update_initial: bool) {
    let base = match orientation {
        Some(o) => o,
        None => Orientation::random(ctx.level.random.next_int_bound(48)),
    };
    let io = base.with_up(Direction::Up).with_side_bias(crate::block::orientation::SideBias::Left);
    let mut ev = Experimental { to_turn_off: Default::default(), to_turn_on: Default::default(), updated: Pending::default() };
    ev.calculate(ctx, initial, io);
    // apply: entries whose wire already has the power are removed (iterator.remove)
    let mut kept: Vec<(BlockPos, i32)> = Vec::new();
    for (i, pos) in ev.updated.order.iter().enumerate() {
        let packed = ev.updated.map[pos];
        let new_level = unpack_power(packed);
        let state = ctx.block_state(*pos);
        if state.block() == B::REDSTONE_WIRE && power(state) != new_level {
            let mut fl = flags::UPDATE_CLIENTS;
            if !shape_update_initial || i != 0 {
                fl |= flags::UPDATE_SKIP_SHAPE_UPDATE_ON_WIRE;
            }
            ctx.set_block(*pos, props::POWER.with_int(state, new_level), fl);
            kept.push((*pos, packed));
        }
    }
    // causeNeighborUpdates
    for (wire_pos, packed) in kept {
        let o = unpack_orientation(packed);
        let state = ctx.block_state(wire_pos);
        for nd in o.directions() {
            if !exp_is_connected(state, nd) {
                continue;
            }
            let np = wire_pos.relative(nd);
            let ns = ctx.block_state(np);
            let no = o.with_front_preserve_up(nd);
            ctx.neighbor_changed_full(ns, np, B::REDSTONE_WIRE, Some(no), false);
            if conductor(ns) {
                for d in no.directions() {
                    if d != nd.opposite() {
                        ctx.neighbor_changed(np.relative(d), B::REDSTONE_WIRE, Some(no.with_front_preserve_up(d)));
                    }
                }
            }
        }
    }
}

/// vanilla `RedstoneWireBlock.updatePowerStrength`
fn update_power_strength(ctx: &mut Ctx, pos: BlockPos, state: BlockState, orientation: Option<Orientation>, shape_update_initial: bool) {
    if ctx.redstone_experiments() {
        experimental_update_power_strength(ctx, pos, orientation, shape_update_initial);
    } else {
        default_update_power_strength(ctx, pos, state);
    }
}

/// vanilla `RedstoneWireBlock.checkCornerChangeAt`
fn check_corner_change_at(ctx: &mut Ctx, pos: BlockPos) {
    if ctx.block_state(pos).block() != B::REDSTONE_WIRE {
        return;
    }
    ctx.update_neighbors_at(pos, B::REDSTONE_WIRE);
    for d in Direction::ALL {
        ctx.update_neighbors_at(pos.relative(d), B::REDSTONE_WIRE);
    }
}

/// vanilla `RedstoneWireBlock.updateNeighborsOfNeighboringWires`
fn update_neighbors_of_neighboring_wires(ctx: &mut Ctx, pos: BlockPos) {
    for d in HORIZONTAL {
        check_corner_change_at(ctx, pos.relative(d));
    }
    for d in HORIZONTAL {
        let target = pos.relative(d);
        if conductor(ctx.block_state(target)) {
            check_corner_change_at(ctx, target.above());
        } else {
            check_corner_change_at(ctx, target.below());
        }
    }
}

/// vanilla `RedstoneWireBlock.updatesOnShapeChange`
fn updates_on_shape_change(ctx: &mut Ctx, pos: BlockPos, old: BlockState, new: BlockState) {
    let o = crate::block::neighbor::initial_orientation(ctx, None, Some(Direction::Up));
    for d in HORIZONTAL {
        let rel = pos.relative(d);
        if side(old, d).is_connected() != side(new, d).is_connected() && conductor(ctx.block_state(rel)) {
            ctx.update_neighbors_at_except_from_facing(rel, new.block(), Some(d.opposite()), o.map(|o| o.with_front(d)));
        }
    }
}

pub struct Wire;
pub static WIRE: Wire = Wire;

impl BlockBehaviour for Wire {
    fn class_name(&self) -> &'static str {
        "RedstoneWireBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, _block: Block) -> Option<BlockState> {
        Some(connection_state(ctx, cross_state(), place.clicked_pos()))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let below = pos.below();
        can_survive_on(ctx.block_state(below), below)
    }
    fn update_shape(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        dir: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        if dir == Direction::Down {
            return if can_survive_on(neighbor, neighbor_pos) { state } else { BlockState::AIR };
        }
        if dir == Direction::Up {
            return connection_state(ctx, state, pos);
        }
        let sc = connecting_side_auto(ctx, pos, dir);
        if sc.is_connected() == side(state, dir).is_connected() && !is_cross(state) {
            return with_side(state, dir, sc);
        }
        let base = with_side(props::POWER.with_int(cross_state(), power(state)), dir, sc);
        connection_state(ctx, base, pos)
    }
    fn update_indirect_neighbour_shapes(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, fl: i32, limit: i32) {
        for d in HORIZONTAL {
            let v = side(state, d);
            if v == Side::None || ctx.block_state(pos.relative(d)).block() == B::REDSTONE_WIRE {
                continue;
            }
            let down = pos.relative(d).below();
            if ctx.block_state(down).block() == B::REDSTONE_WIRE {
                let np = down.relative(d.opposite());
                let ns = ctx.block_state(np);
                ctx.neighbor_shape_changed(d.opposite(), down, np, ns, fl, limit);
            }
            let up = pos.relative(d).above();
            if ctx.block_state(up).block() == B::REDSTONE_WIRE {
                let np = up.relative(d.opposite());
                let ns = ctx.block_state(np);
                ctx.neighbor_shape_changed(d.opposite(), up, np, ns, fl, limit);
            }
        }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() == state.block() {
            return;
        }
        update_power_strength(ctx, pos, state, None, true);
        for d in [Direction::Up, Direction::Down] {
            ctx.update_neighbors_at(pos.relative(d), B::REDSTONE_WIRE);
        }
        update_neighbors_of_neighboring_wires(ctx, pos);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if moved_by_piston {
            return;
        }
        for d in Direction::ALL {
            ctx.update_neighbors_at(pos.relative(d), B::REDSTONE_WIRE);
        }
        update_power_strength(ctx, pos, state, None, false);
        update_neighbors_of_neighboring_wires(ctx, pos);
    }
    fn neighbor_changed(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        changed: Block,
        orientation: Option<Orientation>,
        _moved: bool,
    ) {
        if changed == B::REDSTONE_WIRE && ctx.redstone_experiments() {
            return;
        }
        if self.can_survive(state, ctx, pos) {
            update_power_strength(ctx, pos, state, orientation, false);
        } else {
            crate::block::behaviours::drop_resources(ctx, state, pos, &crate::item::ItemStack::EMPTY);
            ctx.remove_block(pos, false);
        }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        should_signal()
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        power(state)
    }
    fn signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if !should_signal() || dir == Direction::Down {
            return 0;
        }
        let p = power(state);
        if p == 0 {
            return 0;
        }
        if dir == Direction::Up || side(connection_state(ctx, state, pos), dir.opposite()).is_connected() { p } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
        if !should_signal() {
            return 0;
        }
        self.signal(state, ctx, pos, dir)
    }
    fn should_redstone_wire_connect_to(&self, _state: BlockState, _ctx: &Ctx, _pos: BlockPos, _dir: Option<Direction>) -> bool {
        true
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if !ctx.players[player].abilities.may_build {
            return InteractionResult::Pass;
        }
        if is_cross(state) || is_dot(state) {
            let base = if is_cross(state) { B::REDSTONE_WIRE.default_state() } else { cross_state() };
            let new = connection_state(ctx, props::POWER.with_int(base, power(state)), pos);
            if new != state {
                ctx.set_block_and_update(pos, new);
                updates_on_shape_change(ctx, pos, state, new);
                return InteractionResult::Success;
            }
        }
        InteractionResult::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JDK order of `DefaultRedstoneWireEvaluator`'s set around (0, 64, 0)
    /// (`tools/JavaHashOrder.java`).
    #[test]
    fn wire_update_order_is_the_jdk_hash_set_order() {
        let p = BlockPos::new(0, 64, 0);
        let mut v = vec![p];
        for d in Direction::ALL {
            v.push(p.relative(d));
        }
        let o: Vec<(i32, i32, i32)> = java_hash_set_order(&v).into_iter().map(|q| (q.x, q.y, q.z)).collect();
        assert_eq!(o, vec![(0, 64, 0), (0, 63, 0), (0, 64, 1), (1, 64, 0), (0, 65, 0), (0, 64, -1), (-1, 64, 0)]);
        // the allocation-free version agrees everywhere
        for x in -40..40 {
            for z in -40..40 {
                for y in [-64, -1, 0, 70, 319] {
                    let p = BlockPos::new(x * 7, y, z * 5);
                    let mut v = vec![p];
                    for d in Direction::ALL {
                        v.push(p.relative(d));
                    }
                    assert_eq!(seven_in_hash_set_order(p).to_vec(), java_hash_set_order(&v));
                }
            }
        }
    }
}
