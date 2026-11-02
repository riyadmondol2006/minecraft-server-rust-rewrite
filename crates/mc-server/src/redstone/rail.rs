//! vanilla rails, block side: `BaseRailBlock` (placement, survival on rigid faces, slopes),
//! `RailState` (connection / shape resolution when rails are placed or updated), `RailBlock`
//! (curves; T-junction switching by redstone), `PoweredRailBlock` (powered and activator rails:
//! power propagating up to 8 rails along straight / sloped lines).
//!
//! Not implemented: `DetectorRailBlock` minecart detection and its signal / comparator output
//! (needs agent A's minecarts; detector rails get the shapes and survival of the base class
//! only), minecart movement (A).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::tags::keys;
use crate::block::{BlockBehaviour, Orientation, PlaceContext, PosExt, ids as B, props, registry, shapes};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;

/// vanilla `RailShape`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    NorthSouth,
    EastWest,
    AscendingEast,
    AscendingWest,
    AscendingNorth,
    AscendingSouth,
    SouthEast,
    SouthWest,
    NorthWest,
    NorthEast,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::NorthSouth => "north_south",
            Shape::EastWest => "east_west",
            Shape::AscendingEast => "ascending_east",
            Shape::AscendingWest => "ascending_west",
            Shape::AscendingNorth => "ascending_north",
            Shape::AscendingSouth => "ascending_south",
            Shape::SouthEast => "south_east",
            Shape::SouthWest => "south_west",
            Shape::NorthWest => "north_west",
            Shape::NorthEast => "north_east",
        }
    }
    pub fn from_name(s: &str) -> Option<Shape> {
        Some(match s {
            "north_south" => Shape::NorthSouth,
            "east_west" => Shape::EastWest,
            "ascending_east" => Shape::AscendingEast,
            "ascending_west" => Shape::AscendingWest,
            "ascending_north" => Shape::AscendingNorth,
            "ascending_south" => Shape::AscendingSouth,
            "south_east" => Shape::SouthEast,
            "south_west" => Shape::SouthWest,
            "north_west" => Shape::NorthWest,
            "north_east" => Shape::NorthEast,
            _ => return None,
        })
    }
    pub fn is_slope(self) -> bool {
        matches!(self, Shape::AscendingEast | Shape::AscendingWest | Shape::AscendingNorth | Shape::AscendingSouth)
    }
}

/// The rail shape of a rail state.
pub fn shape_of(s: BlockState) -> Shape {
    props::SHAPE.str(s).and_then(Shape::from_name).unwrap_or(Shape::NorthSouth)
}

fn with_shape(s: BlockState, shape: Shape) -> BlockState {
    props::SHAPE.with_str(s, shape.name())
}

/// vanilla `BaseRailBlock.isRail(state)`: `#rails` and a `BaseRailBlock`
pub fn is_rail(s: BlockState) -> bool {
    keys::RAILS.state(s) && registry::is_instance(s.block(), "BaseRailBlock")
}

/// `BaseRailBlock.isStraight` (powered, detector and activator rails)
fn is_straight(b: Block) -> bool {
    b != B::RAIL
}

/// vanilla `Block.canSupportRigidBlock(level, below)`
fn can_support_rigid(ctx: &Ctx, pos: BlockPos) -> bool {
    shapes::is_face_sturdy_rigid(ctx.block_state(pos), pos, Direction::Up)
}

/// vanilla `RailState`
struct RailState {
    pos: BlockPos,
    block: Block,
    state: BlockState,
    straight: bool,
    connections: Vec<BlockPos>,
}

impl RailState {
    fn new(pos: BlockPos, state: BlockState) -> RailState {
        let mut r =
            RailState { pos, block: state.block(), state, straight: is_straight(state.block()), connections: Vec::with_capacity(3) };
        r.update_connections(shape_of(state));
        r
    }

    fn update_connections(&mut self, shape: Shape) {
        self.connections.clear();
        let p = self.pos;
        let (a, b) = match shape {
            Shape::NorthSouth => (p.north(), p.south()),
            Shape::EastWest => (p.west(), p.east()),
            Shape::AscendingEast => (p.west(), p.east().above()),
            Shape::AscendingWest => (p.west().above(), p.east()),
            Shape::AscendingNorth => (p.north().above(), p.south()),
            Shape::AscendingSouth => (p.north(), p.south().above()),
            Shape::SouthEast => (p.east(), p.south()),
            Shape::SouthWest => (p.west(), p.south()),
            Shape::NorthWest => (p.west(), p.north()),
            Shape::NorthEast => (p.east(), p.north()),
        };
        self.connections.push(a);
        self.connections.push(b);
    }

    /// `getRail(pos)`: the rail at, above or below `pos`
    fn get_rail(ctx: &Ctx, pos: BlockPos) -> Option<RailState> {
        for p in [pos, pos.above(), pos.below()] {
            let s = ctx.block_state(p);
            if is_rail(s) {
                return Some(RailState::new(p, s));
            }
        }
        None
    }

    fn remove_soft_connections(&mut self, ctx: &Ctx) {
        let mut i = 0;
        while i < self.connections.len() {
            match RailState::get_rail(ctx, self.connections[i]) {
                Some(r) if r.connects_to(self) => {
                    self.connections[i] = r.pos;
                    i += 1;
                }
                _ => {
                    self.connections.remove(i);
                }
            }
        }
    }

    fn has_rail(ctx: &Ctx, pos: BlockPos) -> bool {
        is_rail(ctx.block_state(pos)) || is_rail(ctx.block_state(pos.above())) || is_rail(ctx.block_state(pos.below()))
    }

    fn connects_to(&self, other: &RailState) -> bool {
        self.has_connection(other.pos)
    }

    fn has_connection(&self, p: BlockPos) -> bool {
        self.connections.iter().any(|c| c.x == p.x && c.z == p.z)
    }

    fn count_potential_connections(&self, ctx: &Ctx) -> i32 {
        crate::block::HORIZONTAL.iter().filter(|d| RailState::has_rail(ctx, self.pos.relative(**d))).count() as i32
    }

    fn can_connect_to(&self, other: &RailState) -> bool {
        self.connects_to(other) || self.connections.len() != 2
    }

    /// `connectTo(rail)`
    fn connect_to(&mut self, ctx: &mut Ctx, other_pos: BlockPos) {
        self.connections.push(other_pos);
        let p = self.pos;
        let (north, south, west, east) = (p.north(), p.south(), p.west(), p.east());
        let n = self.has_connection(north);
        let s = self.has_connection(south);
        let w = self.has_connection(west);
        let e = self.has_connection(east);
        let mut shape = None;
        if n || s {
            shape = Some(Shape::NorthSouth);
        }
        if w || e {
            shape = Some(Shape::EastWest);
        }
        if !self.straight {
            if s && e && !n && !w {
                shape = Some(Shape::SouthEast);
            }
            if s && w && !n && !e {
                shape = Some(Shape::SouthWest);
            }
            if n && w && !s && !e {
                shape = Some(Shape::NorthWest);
            }
            if n && e && !s && !w {
                shape = Some(Shape::NorthEast);
            }
        }
        if shape == Some(Shape::NorthSouth) {
            if is_rail(ctx.block_state(north.above())) {
                shape = Some(Shape::AscendingNorth);
            }
            if is_rail(ctx.block_state(south.above())) {
                shape = Some(Shape::AscendingSouth);
            }
        }
        if shape == Some(Shape::EastWest) {
            if is_rail(ctx.block_state(east.above())) {
                shape = Some(Shape::AscendingEast);
            }
            if is_rail(ctx.block_state(west.above())) {
                shape = Some(Shape::AscendingWest);
            }
        }
        self.state = with_shape(self.state, shape.unwrap_or(Shape::NorthSouth));
        ctx.set_block_and_update(self.pos, self.state);
    }

    fn has_neighbor_rail(&self, ctx: &Ctx, pos: BlockPos) -> bool {
        match RailState::get_rail(ctx, pos) {
            None => false,
            Some(mut n) => {
                n.remove_soft_connections(ctx);
                n.can_connect_to(self)
            }
        }
    }

    /// `place(hasSignal, first, defaultShape)`
    fn place(mut self, ctx: &mut Ctx, has_signal: bool, first: bool, default: Shape) -> RailState {
        let p = self.pos;
        let (north, south, west, east) = (p.north(), p.south(), p.west(), p.east());
        let n = self.has_neighbor_rail(ctx, north);
        let s = self.has_neighbor_rail(ctx, south);
        let w = self.has_neighbor_rail(ctx, west);
        let e = self.has_neighbor_rail(ctx, east);
        let mut shape = None;
        let ns = n || s;
        let we = w || e;
        if ns && !we {
            shape = Some(Shape::NorthSouth);
        }
        if we && !ns {
            shape = Some(Shape::EastWest);
        }
        let (se, sw, ne, nw) = (s && e, s && w, n && e, n && w);
        if !self.straight {
            if se && !n && !w {
                shape = Some(Shape::SouthEast);
            }
            if sw && !n && !e {
                shape = Some(Shape::SouthWest);
            }
            if nw && !s && !e {
                shape = Some(Shape::NorthWest);
            }
            if ne && !s && !w {
                shape = Some(Shape::NorthEast);
            }
        }
        if shape.is_none() {
            if ns && we {
                shape = Some(default);
            } else if ns {
                shape = Some(Shape::NorthSouth);
            } else if we {
                shape = Some(Shape::EastWest);
            }
            if !self.straight {
                if has_signal {
                    if se {
                        shape = Some(Shape::SouthEast);
                    }
                    if sw {
                        shape = Some(Shape::SouthWest);
                    }
                    if ne {
                        shape = Some(Shape::NorthEast);
                    }
                    if nw {
                        shape = Some(Shape::NorthWest);
                    }
                } else {
                    if nw {
                        shape = Some(Shape::NorthWest);
                    }
                    if ne {
                        shape = Some(Shape::NorthEast);
                    }
                    if sw {
                        shape = Some(Shape::SouthWest);
                    }
                    if se {
                        shape = Some(Shape::SouthEast);
                    }
                }
            }
        }
        if shape == Some(Shape::NorthSouth) {
            if is_rail(ctx.block_state(north.above())) {
                shape = Some(Shape::AscendingNorth);
            }
            if is_rail(ctx.block_state(south.above())) {
                shape = Some(Shape::AscendingSouth);
            }
        }
        if shape == Some(Shape::EastWest) {
            if is_rail(ctx.block_state(east.above())) {
                shape = Some(Shape::AscendingEast);
            }
            if is_rail(ctx.block_state(west.above())) {
                shape = Some(Shape::AscendingWest);
            }
        }
        let shape = shape.unwrap_or(default);
        self.update_connections(shape);
        self.state = with_shape(self.state, shape);
        if first || ctx.block_state(self.pos) != self.state {
            ctx.set_block_and_update(self.pos, self.state);
            let me = RailState {
                pos: self.pos,
                block: self.block,
                state: self.state,
                straight: self.straight,
                connections: self.connections.clone(),
            };
            for c in self.connections.clone() {
                if let Some(mut n) = RailState::get_rail(ctx, c) {
                    n.remove_soft_connections(ctx);
                    if n.can_connect_to(&me) {
                        n.connect_to(ctx, me.pos);
                    }
                }
            }
        }
        self
    }
}

/// vanilla `BaseRailBlock.updateDir`
fn update_dir(ctx: &mut Ctx, pos: BlockPos, state: BlockState, first: bool) -> BlockState {
    let current = shape_of(state);
    let signal = ctx.has_neighbor_signal(pos);
    RailState::new(pos, state).place(ctx, signal, first, current).state
}

/// vanilla `BaseRailBlock.shouldBeRemoved`
fn should_be_removed(ctx: &Ctx, pos: BlockPos, shape: Shape) -> bool {
    if !can_support_rigid(ctx, pos.below()) {
        return true;
    }
    match shape {
        Shape::AscendingEast => !can_support_rigid(ctx, pos.east()),
        Shape::AscendingWest => !can_support_rigid(ctx, pos.west()),
        Shape::AscendingNorth => !can_support_rigid(ctx, pos.north()),
        Shape::AscendingSouth => !can_support_rigid(ctx, pos.south()),
        _ => false,
    }
}

/// `BaseRailBlock.updateState(state, level, pos, movedByPiston)` (from `onPlace`)
fn update_state_on_place(ctx: &mut Ctx, state: BlockState, pos: BlockPos, moved: bool) -> BlockState {
    let s = update_dir(ctx, pos, state, true);
    if is_straight(state.block()) {
        ctx.neighbor_changed_full(s, pos, state.block(), None, moved);
    }
    s
}

// ---- powered / activator rails --------------------------------------------------------------

/// vanilla `PoweredRailBlock.findPoweredRailSignal`
fn find_powered_rail_signal(ctx: &Ctx, b: Block, pos: BlockPos, state: BlockState, forward: bool, depth: i32) -> bool {
    if depth >= 8 {
        return false;
    }
    let (mut x, mut y, mut z) = (pos.x, pos.y, pos.z);
    let mut check_below = true;
    let mut shape = shape_of(state);
    match shape {
        Shape::NorthSouth => z = if forward { z + 1 } else { z - 1 },
        Shape::EastWest => x = if forward { x - 1 } else { x + 1 },
        Shape::AscendingEast => {
            if forward {
                x -= 1;
            } else {
                x += 1;
                y += 1;
                check_below = false;
            }
            shape = Shape::EastWest;
        }
        Shape::AscendingWest => {
            if forward {
                x -= 1;
                y += 1;
                check_below = false;
            } else {
                x += 1;
            }
            shape = Shape::EastWest;
        }
        Shape::AscendingNorth => {
            if forward {
                z += 1;
            } else {
                z -= 1;
                y += 1;
                check_below = false;
            }
            shape = Shape::NorthSouth;
        }
        Shape::AscendingSouth => {
            if forward {
                z += 1;
                y += 1;
                check_below = false;
            } else {
                z -= 1;
            }
            shape = Shape::NorthSouth;
        }
        _ => {}
    }
    if is_same_rail_with_power(ctx, b, BlockPos::new(x, y, z), forward, depth, shape) {
        return true;
    }
    check_below && is_same_rail_with_power(ctx, b, BlockPos::new(x, y - 1, z), forward, depth, shape)
}

/// vanilla `PoweredRailBlock.isSameRailWithPower`
fn is_same_rail_with_power(ctx: &Ctx, b: Block, pos: BlockPos, forward: bool, depth: i32, dir: Shape) -> bool {
    let s = ctx.block_state(pos);
    if s.block() != b {
        return false;
    }
    let mine = shape_of(s);
    if dir == Shape::EastWest && matches!(mine, Shape::NorthSouth | Shape::AscendingNorth | Shape::AscendingSouth) {
        return false;
    }
    if (dir != Shape::NorthSouth || !matches!(mine, Shape::EastWest | Shape::AscendingEast | Shape::AscendingWest))
        && props::POWERED.bool(s)
    {
        if ctx.has_neighbor_signal(pos) {
            return true;
        }
        return find_powered_rail_signal(ctx, b, pos, s, forward, depth + 1);
    }
    false
}

/// `updateState(state, level, pos, block)` of `RailBlock` / `PoweredRailBlock` (neighbour changes)
fn update_state_on_neighbor(ctx: &mut Ctx, state: BlockState, pos: BlockPos, changed: Block) {
    let b = state.block();
    if b == B::RAIL {
        // RailBlock: a signal source changed next to a T junction → re-place
        if crate::block::behaviour(changed).is_signal_source(changed.default_state())
            && RailState::new(pos, state).count_potential_connections(ctx) == 3
        {
            update_dir(ctx, pos, state, false);
        }
        return;
    }
    if b == B::POWERED_RAIL || b == B::ACTIVATOR_RAIL {
        let powered = props::POWERED.bool(state);
        let should = ctx.has_neighbor_signal(pos)
            || find_powered_rail_signal(ctx, b, pos, state, true, 0)
            || find_powered_rail_signal(ctx, b, pos, state, false, 0);
        if should != powered {
            ctx.set_block_and_update(pos, props::POWERED.with_bool(state, should));
            ctx.update_neighbors_at(pos.below(), b);
            if shape_of(state).is_slope() {
                ctx.update_neighbors_at(pos.above(), b);
            }
        }
    }
}

pub struct Rail;
pub static RAIL: Rail = Rail;

impl BlockBehaviour for Rail {
    fn class_name(&self) -> &'static str {
        "BaseRailBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let water = ctx.fluid_state(place.clicked_pos()).kind == FluidKind::Water;
        let d = place.horizontal_direction();
        let ew = matches!(d, Direction::East | Direction::West);
        let s = with_shape(b.default_state(), if ew { Shape::EastWest } else { Shape::NorthSouth });
        Some(props::WATERLOGGED.with_bool(s, water))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_support_rigid(ctx, pos.below())
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, moved: bool) {
        if old.block() == state.block() {
            return;
        }
        update_state_on_place(ctx, state, pos, moved);
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, changed: Block, _o: Option<Orientation>, moved: bool) {
        if ctx.block_state(pos).block() != state.block() {
            return;
        }
        if should_be_removed(ctx, pos, shape_of(state)) {
            crate::block::behaviours::drop_resources(ctx, state, pos, &crate::item::ItemStack::EMPTY);
            ctx.remove_block(pos, moved);
        } else {
            update_state_on_neighbor(ctx, state, pos, changed);
        }
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved: bool) {
        if moved {
            return;
        }
        let b = state.block();
        if shape_of(state).is_slope() {
            ctx.update_neighbors_at(pos.above(), b);
        }
        if is_straight(b) {
            ctx.update_neighbors_at(pos, b);
            ctx.update_neighbors_at(pos.below(), b);
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if props::WATERLOGGED.bool(state) {
            ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), crate::block::behaviours::WATER_TICK_DELAY);
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_names_round_trip() {
        for s in [
            Shape::NorthSouth,
            Shape::EastWest,
            Shape::AscendingEast,
            Shape::AscendingWest,
            Shape::AscendingNorth,
            Shape::AscendingSouth,
            Shape::SouthEast,
            Shape::SouthWest,
            Shape::NorthWest,
            Shape::NorthEast,
        ] {
            assert_eq!(Shape::from_name(s.name()), Some(s));
        }
    }
}
