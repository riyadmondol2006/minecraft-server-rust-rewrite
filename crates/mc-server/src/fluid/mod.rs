//! Fluids: vanilla `Fluid`, `FluidState`, `FlowingFluid`, `WaterFluid`, `LavaFluid`,
//! `LiquidBlockContainer` and the fluid tick (`ServerLevel.tickFluid`).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).
//!
//! * [`FluidState`] — (type, amount, falling) as vanilla's interned fluid states; a block
//!   state's fluid comes from a per-state table ([`fluid_state`]).
//! * [`tick`] — `FlowingFluid.tick`: level recomputation (`getNewLiquid`), spreading down and to
//!   the sides with vanilla's slope search (`getSpread` / `getSlopeDistance` and its
//!   `SpreadContext` caches), source conversion (game rules), lava's random spread delay, lava
//!   → stone when flowing down into water.
//! * [`container`] — `LiquidBlockContainer` / `SimpleWaterloggedBlock` (waterlogging).
//! * [`liquid_block`] — the `LiquidBlock` behaviour (water/lava blocks: tick scheduling, lava +
//!   water → obsidian / cobblestone, lava over soul soil next to blue ice → basalt, bubble
//!   column checks), [`bubble_column`] — `BubbleColumnBlock`.

pub mod bubble_column;
pub mod container;
#[cfg(test)]
mod flow_tests;
pub mod liquid_block;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use crate::block::PosExt;
use crate::block::ids as B;
use crate::block::props;
use crate::block::shapes::merged_face_occludes;
use crate::block::tags::keys;
use crate::block::{HORIZONTAL, StateExt};
use crate::game::ctx::Ctx;
use crate::ticks::FluidType;

/// vanilla `Fluids` (ordinals are the `minecraft:fluid` registry ids, checked in a test).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
#[repr(u8)]
pub enum FluidKind {
    Empty = 0,
    FlowingWater = 1,
    Water = 2,
    FlowingLava = 3,
    Lava = 4,
}

impl FluidKind {
    /// Scheduled-tick type (`minecraft:fluid` registry id).
    #[inline]
    pub fn tick_type(self) -> FluidType {
        FluidType(self as u16)
    }
    pub fn from_tick_type(t: FluidType) -> Option<FluidKind> {
        Some(match t.0 {
            0 => FluidKind::Empty,
            1 => FluidKind::FlowingWater,
            2 => FluidKind::Water,
            3 => FluidKind::FlowingLava,
            4 => FluidKind::Lava,
            _ => return None,
        })
    }
    /// vanilla `FluidTags.WATER` (water, flowing_water)
    #[inline]
    pub fn is_water(self) -> bool {
        matches!(self, FluidKind::Water | FluidKind::FlowingWater)
    }
    /// vanilla `FluidTags.LAVA` (lava, flowing_lava)
    #[inline]
    pub fn is_lava(self) -> bool {
        matches!(self, FluidKind::Lava | FluidKind::FlowingLava)
    }
    /// vanilla `Fluid.isSame` (water and lava families; empty is only the same as empty)
    #[inline]
    pub fn is_same(self, other: FluidKind) -> bool {
        match self {
            FluidKind::Empty => other == FluidKind::Empty,
            k if k.is_water() => other.is_water(),
            _ => other.is_lava(),
        }
    }
    pub fn family(self) -> Option<Family> {
        match self {
            FluidKind::Empty => None,
            k if k.is_water() => Some(Family::Water),
            _ => Some(Family::Lava),
        }
    }
    /// vanilla `Fluid.getTickDelay(level)`
    pub fn tick_delay(self, ctx: &Ctx) -> i32 {
        match self.family() {
            None => 0,
            Some(f) => f.tick_delay(ctx),
        }
    }
    /// vanilla `Fluid.isRandomlyTicking` (lava only)
    pub fn is_randomly_ticking(self) -> bool {
        self.is_lava()
    }
}

/// vanilla `FluidState`: type, amount (1–8; sources 8) and the `falling` property.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FluidState {
    pub kind: FluidKind,
    pub amount: u8,
    pub falling: bool,
}

impl FluidState {
    pub const EMPTY: FluidState = FluidState { kind: FluidKind::Empty, amount: 0, falling: false };

    /// vanilla `FlowingFluid.getSource(falling)` of a family
    pub fn source(f: Family, falling: bool) -> FluidState {
        FluidState { kind: f.source(), amount: 8, falling }
    }
    /// vanilla `FlowingFluid.getFlowing(amount, falling)`
    pub fn flowing(f: Family, amount: i32, falling: bool) -> FluidState {
        FluidState { kind: f.flowing(), amount: amount.clamp(1, 8) as u8, falling }
    }
    #[inline]
    pub fn is_empty(self) -> bool {
        self.kind == FluidKind::Empty
    }
    /// vanilla `isSource`
    #[inline]
    pub fn is_source(self) -> bool {
        matches!(self.kind, FluidKind::Water | FluidKind::Lava)
    }
    /// vanilla `isSourceOfType(fluid)`
    #[inline]
    pub fn is_source_of(self, kind: FluidKind) -> bool {
        self.kind == kind && self.is_source()
    }
    #[inline]
    pub fn amount(self) -> i32 {
        self.amount as i32
    }
    /// vanilla `isFull` (amount 8)
    #[inline]
    pub fn is_full(self) -> bool {
        self.amount == 8
    }
    /// vanilla `getOwnHeight` (`amount / 9.0f`)
    #[inline]
    pub fn own_height(self) -> f32 {
        if self.is_empty() { 0.0 } else { self.amount as f32 / 9.0f32 }
    }
    /// vanilla `FlowingFluid.getLegacyLevel`
    pub fn legacy_level(self) -> i32 {
        if self.is_source() {
            return 0;
        }
        (8 - (self.amount as i32).min(8)) + if self.falling { 8 } else { 0 }
    }
    /// vanilla `createLegacyBlock` (water / lava block with LEVEL; air for empty)
    pub fn create_legacy_block(self) -> BlockState {
        match self.kind.family() {
            None => BlockState::AIR,
            Some(Family::Water) => props::LEVEL.with_int(B::WATER.default_state(), self.legacy_level()),
            Some(Family::Lava) => props::LEVEL.with_int(B::LAVA.default_state(), self.legacy_level()),
        }
    }
    pub fn family(self) -> Option<Family> {
        self.kind.family()
    }
    /// vanilla `FluidState.is(FluidTags.WATER)`
    #[inline]
    pub fn is_water(self) -> bool {
        self.kind.is_water()
    }
    #[inline]
    pub fn is_lava(self) -> bool {
        self.kind.is_lava()
    }
}

/// The two flowing fluids (`WaterFluid` / `LavaFluid` with their source and flowing variants).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    Water,
    Lava,
}

impl Family {
    pub fn source(self) -> FluidKind {
        match self {
            Family::Water => FluidKind::Water,
            Family::Lava => FluidKind::Lava,
        }
    }
    pub fn flowing(self) -> FluidKind {
        match self {
            Family::Water => FluidKind::FlowingWater,
            Family::Lava => FluidKind::FlowingLava,
        }
    }
    /// vanilla `getTickDelay`: water 5, lava 30 (10 with fast lava)
    pub fn tick_delay(self, ctx: &Ctx) -> i32 {
        match self {
            Family::Water => 5,
            Family::Lava => {
                if fast_lava(ctx) {
                    10
                } else {
                    30
                }
            }
        }
    }
    /// vanilla `getDropOff`: water 1, lava 2 (1 with fast lava)
    pub fn drop_off(self, ctx: &Ctx) -> i32 {
        match self {
            Family::Water => 1,
            Family::Lava => {
                if fast_lava(ctx) {
                    1
                } else {
                    2
                }
            }
        }
    }
    /// vanilla `getSlopeFindDistance`: water 4, lava 2 (4 with fast lava)
    pub fn slope_find_distance(self, ctx: &Ctx) -> i32 {
        match self {
            Family::Water => 4,
            Family::Lava => {
                if fast_lava(ctx) {
                    4
                } else {
                    2
                }
            }
        }
    }
    /// vanilla `canConvertToSource` (game rules `water_source_conversion` /
    /// `lava_source_conversion`)
    pub fn can_convert_to_source(self, ctx: &Ctx) -> bool {
        match self {
            Family::Water => ctx.rule_bool("minecraft:water_source_conversion"),
            Family::Lava => ctx.rule_bool("minecraft:lava_source_conversion"),
        }
    }
}

/// vanilla `LevelEvent.LAVA_FIZZ`
pub const LEVEL_EVENT_LAVA_FIZZ: i32 = 1501;

/// vanilla `EnvironmentAttributes.FAST_LAVA` of the level's dimension type (the nether).
pub fn fast_lava(ctx: &Ctx) -> bool {
    dim_attribute_bool(ctx, "minecraft:gameplay/fast_lava")
}

/// vanilla `EnvironmentAttributes.WATER_EVAPORATES` of the level's dimension type.
pub fn water_evaporates(ctx: &Ctx) -> bool {
    dim_attribute_bool(ctx, "minecraft:gameplay/water_evaporates")
}

/// A boolean dimension-type attribute (`attributes` of the dimension type JSON), cached per
/// (dimension type, attribute).
pub fn dim_attribute_bool(ctx: &Ctx, attr: &'static str) -> bool {
    thread_local! {
        static CACHE: RefCell<HashMap<(String, &'static str), bool>> = RefCell::new(HashMap::new());
    }
    let dim = &ctx.level.dim.name;
    if let Some(v) = CACHE.with(|c| c.borrow().get(&(dim.clone(), attr)).copied()) {
        return v;
    }
    let v = ctx
        .data()
        .registries
        .get_json("minecraft:dimension_type", dim)
        .and_then(|j| j.get("attributes"))
        .and_then(|a| a.get(attr))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    CACHE.with(|c| c.borrow_mut().insert((dim.clone(), attr), v));
    v
}

/// vanilla `BlockState.getFluidState()` (per-state table; `LiquidBlock` levels map like
/// `LiquidBlock.stateCache`: 0 = source, 1–7 = flowing 8 − level, ≥ 8 = falling 8).
#[inline]
pub fn fluid_state(s: BlockState) -> FluidState {
    static T: OnceLock<Box<[u8]>> = OnceLock::new();
    let t = T.get_or_init(|| {
        (0..BlockState::COUNT as u16)
            .map(|id| {
                let s = BlockState(id);
                let b = s.block();
                let fs = if b == B::WATER || b == B::LAVA {
                    let fam = if b == B::WATER { Family::Water } else { Family::Lava };
                    let level = props::LEVEL.int(s);
                    if level == 0 {
                        FluidState::source(fam, false)
                    } else if level < 8 {
                        FluidState::flowing(fam, 8 - level, false)
                    } else {
                        FluidState::flowing(fam, 8, true)
                    }
                } else {
                    let f = s.fluid();
                    let kind = match f.kind {
                        "minecraft:water" => FluidKind::Water,
                        "minecraft:flowing_water" => FluidKind::FlowingWater,
                        "minecraft:lava" => FluidKind::Lava,
                        "minecraft:flowing_lava" => FluidKind::FlowingLava,
                        _ => FluidKind::Empty,
                    };
                    if kind == FluidKind::Empty {
                        FluidState::EMPTY
                    } else {
                        FluidState { kind, amount: f.amount.clamp(1, 8), falling: false }
                    }
                };
                pack(fs)
            })
            .collect()
    });
    unpack(t[s.0 as usize])
}

fn pack(f: FluidState) -> u8 {
    (f.kind as u8) | ((f.amount & 15) << 3) | ((f.falling as u8) << 7)
}

fn unpack(v: u8) -> FluidState {
    let kind = match v & 7 {
        1 => FluidKind::FlowingWater,
        2 => FluidKind::Water,
        3 => FluidKind::FlowingLava,
        4 => FluidKind::Lava,
        _ => return FluidState::EMPTY,
    };
    FluidState { kind, amount: (v >> 3) & 15, falling: v & 0x80 != 0 }
}

impl Ctx<'_> {
    /// vanilla `Level.getFluidState(pos)`
    #[inline]
    pub fn fluid_state(&self, pos: BlockPos) -> FluidState {
        fluid_state(self.block_state(pos))
    }
}

/// vanilla `FluidState.getHeight(level, pos)` (`FlowingFluid.getHeight`: 1 if the same fluid
/// is above, else the own height).
pub fn height(ctx: &Ctx, pos: BlockPos, f: FluidState) -> f32 {
    if f.is_empty() {
        return 0.0;
    }
    if f.kind.is_same(ctx.fluid_state(pos.above()).kind) { 1.0 } else { f.own_height() }
}

/// vanilla `FluidState.canBeReplacedWith(level, pos, other, direction)`.
pub fn can_be_replaced_with(ctx: &Ctx, state: FluidState, pos: BlockPos, other: FluidKind, dir: Direction) -> bool {
    match state.family() {
        // EmptyFluid
        None => true,
        // WaterFluid
        Some(Family::Water) => dir == Direction::Down && !other.is_water(),
        // LavaFluid (MIN_LEVEL_CUTOFF)
        Some(Family::Lava) => height(ctx, pos, state) >= 0.44444445f32 && other.is_water(),
    }
}

// ---- FlowingFluid -------------------------------------------------------------------------

/// vanilla `ServerLevel.tickFluid`: runs `FluidState.tick` if the fluid at `pos` is still of
/// the scheduled type.
pub fn tick_fluid(ctx: &mut Ctx, pos: BlockPos, kind: FluidType) {
    let state = ctx.block_state(pos);
    let fs = fluid_state(state);
    if Some(fs.kind) == FluidKind::from_tick_type(kind) && !fs.is_empty() {
        tick(ctx, pos, state, fs);
    }
}

/// vanilla `FlowingFluid.tick(level, pos, blockState, fluidState)`.
pub fn tick(ctx: &mut Ctx, pos: BlockPos, mut block_state: BlockState, mut fs: FluidState) {
    let Some(fam) = fs.family() else { return };
    if !fs.is_source() {
        let here = ctx.block_state(pos);
        let new_fs = get_new_liquid(ctx, fam, pos, here);
        let delay = spread_delay(ctx, fam, pos, fs, new_fs);
        if new_fs.is_empty() {
            fs = new_fs;
            block_state = BlockState::AIR;
            ctx.set_block_and_update(pos, block_state);
        } else if new_fs != fs {
            fs = new_fs;
            block_state = fs.create_legacy_block();
            ctx.set_block_and_update(pos, block_state);
            ctx.schedule_fluid_tick(pos, fs.kind.tick_type(), delay);
        }
    }
    spread(ctx, fam, pos, block_state, fs);
}

/// vanilla `FlowingFluid.getSpreadDelay` / `LavaFluid.getSpreadDelay` (lava rising slows down
/// 4× with probability 3/4, drawn from the level random).
fn spread_delay(ctx: &mut Ctx, fam: Family, pos: BlockPos, old: FluidState, new: FluidState) -> i32 {
    let result = fam.tick_delay(ctx);
    if fam == Family::Lava
        && !old.is_empty()
        && !new.is_empty()
        && !old.falling
        && !new.falling
        && height(ctx, pos, new) > height(ctx, pos, old)
        && ctx.level.random.next_int_bound(4) != 0
    {
        return result * 4;
    }
    result
}

/// vanilla `FlowingFluid.spread`
fn spread(ctx: &mut Ctx, fam: Family, pos: BlockPos, state: BlockState, fs: FluidState) {
    if fs.is_empty() {
        return;
    }
    let below_pos = pos.below();
    let below_state = ctx.block_state(below_pos);
    let below_fluid = fluid_state(below_state);
    if can_maybe_pass_through(ctx, fam, pos, state, Direction::Down, below_pos, below_state, below_fluid) {
        let new_below = get_new_liquid(ctx, fam, below_pos, below_state);
        let new_kind = new_below.kind;
        if can_be_replaced_with(ctx, below_fluid, below_pos, new_kind, Direction::Down)
            && can_hold_specific_fluid(ctx, below_pos, below_state, new_kind)
        {
            spread_to(ctx, fam, below_pos, below_state, Direction::Down, new_below);
            if source_neighbor_count(ctx, fam, pos) >= 3 {
                spread_to_sides(ctx, fam, pos, fs, state);
            }
            return;
        }
    }
    if fs.is_source() || !is_water_hole(ctx, fam, pos, state, below_pos, below_state) {
        spread_to_sides(ctx, fam, pos, fs, state);
    }
}

/// vanilla `FlowingFluid.spreadToSides`
fn spread_to_sides(ctx: &mut Ctx, fam: Family, pos: BlockPos, fs: FluidState, state: BlockState) {
    let mut neighbor = fs.amount() - fam.drop_off(ctx);
    if fs.falling {
        neighbor = 7;
    }
    if neighbor <= 0 {
        return;
    }
    let spreads = get_spread(ctx, fam, pos, state);
    // EnumMap iteration order: Direction ordinal (north, south, west, east)
    for (dir, new_fluid) in spreads {
        let npos = pos.relative(dir);
        let nstate = ctx.block_state(npos);
        spread_to(ctx, fam, npos, nstate, dir, new_fluid);
    }
}

/// vanilla `FlowingFluid.getNewLiquid`
pub fn get_new_liquid(ctx: &Ctx, fam: Family, pos: BlockPos, state: BlockState) -> FluidState {
    let mut highest = 0;
    let mut sources = 0;
    for d in HORIZONTAL {
        let rel = pos.relative(d);
        let bs = ctx.block_state(rel);
        let f = fluid_state(bs);
        if f.family() == Some(fam) && can_pass_through_wall(ctx, d, pos, state, rel, bs) {
            if f.is_source() {
                sources += 1;
            }
            highest = highest.max(f.amount());
        }
    }
    if sources >= 2 && fam.can_convert_to_source(ctx) {
        let below = ctx.block_state(pos.below());
        let below_fluid = fluid_state(below);
        if below.physical().solid || is_source_block_of(fam, below_fluid) {
            return FluidState::source(fam, false);
        }
    }
    let above_pos = pos.above();
    let above = ctx.block_state(above_pos);
    let above_fluid = fluid_state(above);
    if !above_fluid.is_empty()
        && above_fluid.family() == Some(fam)
        && can_pass_through_wall(ctx, Direction::Up, pos, state, above_pos, above)
    {
        return FluidState::flowing(fam, 8, true);
    }
    let amount = highest - fam.drop_off(ctx);
    if amount <= 0 {
        return FluidState::EMPTY;
    }
    FluidState::flowing(fam, amount, false)
}

/// The collision shape `FlowingFluid.canPassThroughWall` uses: vanilla
/// `BlockState.getCollisionShape(level, pos)` — the state's cached shape (computed at
/// `BlockPos.ZERO`) unless the block has a dynamic shape.
fn wall_shape(state: BlockState, pos: BlockPos) -> crate::physics::shape::Placed {
    if crate::block::vanilla::DYNAMIC_SHAPE[state.block().0 as usize] {
        crate::block::shapes::local_collision_shape(state, pos)
    } else {
        crate::block::shapes::local_collision_shape(state, BlockPos::new(0, 0, 0))
    }
}

/// vanilla `FlowingFluid.canPassThroughWall` (the result for non-dynamic shapes depends only on
/// the two states and the direction, so it is cached like vanilla's `OCCLUSION_CACHE`).
pub fn can_pass_through_wall(
    _ctx: &Ctx,
    dir: Direction,
    source_pos: BlockPos,
    source: BlockState,
    target_pos: BlockPos,
    target: BlockState,
) -> bool {
    thread_local! {
        static CACHE: RefCell<HashMap<(u16, u16, u8), bool>> = RefCell::new(HashMap::new());
    }
    let dynamic =
        crate::block::vanilla::DYNAMIC_SHAPE[source.block().0 as usize] || crate::block::vanilla::DYNAMIC_SHAPE[target.block().0 as usize];
    let key = (source.0, target.0, dir as u8);
    if !dynamic && let Some(v) = CACHE.with(|c| c.borrow().get(&key).copied()) {
        return v;
    }
    let target_shape = wall_shape(target, target_pos);
    let source_shape = wall_shape(source, source_pos);
    let result = if target_shape.is_full_block || source_shape.is_full_block {
        false
    } else if source_shape.is_empty() && target_shape.is_empty() {
        true
    } else {
        !merged_face_occludes(&source_shape, &target_shape, dir)
    };
    if !dynamic {
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= 1 << 16 {
                c.clear();
            }
            c.insert(key, result);
        });
    }
    result
}

/// vanilla `FlowingFluid.spreadTo` (+ `LavaFluid.spreadTo`: lava flowing down into water makes
/// stone).
fn spread_to(ctx: &mut Ctx, fam: Family, pos: BlockPos, state: BlockState, dir: Direction, target: FluidState) {
    if fam == Family::Lava && dir == Direction::Down {
        let f = ctx.fluid_state(pos);
        if f.is_water() {
            if crate::block::registry::is_instance(state.block(), "LiquidBlock") {
                ctx.set_block_and_update(pos, B::STONE.default_state());
            }
            ctx.level_event(None, LEVEL_EVENT_LAVA_FIZZ, pos, 0);
            return;
        }
    }
    if container::is_liquid_block_container(state.block()) {
        container::place_liquid(ctx, pos, state, target);
    } else {
        if !state.is_air() {
            before_destroying_block(ctx, fam, pos, state);
        }
        ctx.set_block_and_update(pos, target.create_legacy_block());
    }
}

/// vanilla `WaterFluid.beforeDestroyingBlock` (drops) / `LavaFluid.beforeDestroyingBlock` (fizz).
fn before_destroying_block(ctx: &mut Ctx, fam: Family, pos: BlockPos, state: BlockState) {
    match fam {
        Family::Water => crate::block::behaviours::drop_resources(ctx, state, pos, &crate::item::ItemStack::EMPTY),
        Family::Lava => ctx.level_event(None, LEVEL_EVENT_LAVA_FIZZ, pos, 0),
    }
}

/// vanilla `FlowingFluid.SpreadContext` (block-state and hole caches keyed by the position
/// relative to the origin).
struct SpreadContext {
    origin: BlockPos,
    states: HashMap<u16, BlockState>,
    holes: HashMap<u16, bool>,
}

impl SpreadContext {
    fn key(&self, pos: BlockPos) -> u16 {
        let rx = pos.x - self.origin.x;
        let rz = pos.z - self.origin.z;
        ((((rx + 128) & 255) << 8) | ((rz + 128) & 255)) as u16
    }
    fn block_state(&mut self, ctx: &Ctx, pos: BlockPos) -> BlockState {
        let k = self.key(pos);
        *self.states.entry(k).or_insert_with(|| ctx.block_state(pos))
    }
    fn is_hole(&mut self, ctx: &Ctx, fam: Family, pos: BlockPos) -> bool {
        let k = self.key(pos);
        if let Some(&h) = self.holes.get(&k) {
            return h;
        }
        let state = self.block_state(ctx, pos);
        let below = pos.below();
        let below_state = ctx.block_state(below);
        let h = is_water_hole(ctx, fam, pos, state, below, below_state);
        self.holes.insert(k, h);
        h
    }
}

/// vanilla `FlowingFluid.getSlopeDistance`
#[allow(clippy::too_many_arguments)]
fn get_slope_distance(ctx: &Ctx, fam: Family, pos: BlockPos, pass: i32, from: Direction, state: BlockState, sc: &mut SpreadContext) -> i32 {
    let mut lowest = 1000;
    for d in HORIZONTAL {
        if d == from {
            continue;
        }
        let test_pos = pos.relative(d);
        let test_state = sc.block_state(ctx, test_pos);
        let test_fluid = fluid_state(test_state);
        if !can_pass_through(ctx, fam, fam.flowing(), pos, state, d, test_pos, test_state, test_fluid) {
            continue;
        }
        if sc.is_hole(ctx, fam, test_pos) {
            return pass;
        }
        if pass < fam.slope_find_distance(ctx) {
            let v = get_slope_distance(ctx, fam, test_pos, pass + 1, d.opposite(), test_state, sc);
            if v < lowest {
                lowest = v;
            }
        }
    }
    lowest
}

/// vanilla `FlowingFluid.isWaterHole`
fn is_water_hole(ctx: &Ctx, fam: Family, top_pos: BlockPos, top: BlockState, bottom_pos: BlockPos, bottom: BlockState) -> bool {
    if !can_pass_through_wall(ctx, Direction::Down, top_pos, top, bottom_pos, bottom) {
        return false;
    }
    if fluid_state(bottom).family() == Some(fam) {
        return true;
    }
    can_hold_fluid(ctx, bottom_pos, bottom, fam.flowing())
}

/// vanilla `FlowingFluid.canPassThrough`
#[allow(clippy::too_many_arguments)]
fn can_pass_through(
    ctx: &Ctx,
    fam: Family,
    fluid: FluidKind,
    source_pos: BlockPos,
    source: BlockState,
    dir: Direction,
    test_pos: BlockPos,
    test: BlockState,
    test_fluid: FluidState,
) -> bool {
    can_maybe_pass_through(ctx, fam, source_pos, source, dir, test_pos, test, test_fluid)
        && can_hold_specific_fluid(ctx, test_pos, test, fluid)
}

/// vanilla `FlowingFluid.canMaybePassThrough`
#[allow(clippy::too_many_arguments)]
fn can_maybe_pass_through(
    ctx: &Ctx,
    fam: Family,
    source_pos: BlockPos,
    source: BlockState,
    dir: Direction,
    test_pos: BlockPos,
    test: BlockState,
    test_fluid: FluidState,
) -> bool {
    !is_source_block_of(fam, test_fluid) && can_hold_any_fluid(test) && can_pass_through_wall(ctx, dir, source_pos, source, test_pos, test)
}

/// vanilla `FlowingFluid.isSourceBlockOfThisType`
#[inline]
fn is_source_block_of(fam: Family, f: FluidState) -> bool {
    f.family() == Some(fam) && f.is_source()
}

/// vanilla `FlowingFluid.sourceNeighborCount`
fn source_neighbor_count(ctx: &Ctx, fam: Family, pos: BlockPos) -> i32 {
    HORIZONTAL.into_iter().filter(|d| is_source_block_of(fam, ctx.fluid_state(pos.relative(*d)))).count() as i32
}

/// vanilla `FlowingFluid.getSpread` — the directions (in `Direction` ordinal order, like the
/// `EnumMap`) with the lowest slope distance and the fluid that flows there.
pub fn get_spread(ctx: &Ctx, fam: Family, pos: BlockPos, state: BlockState) -> Vec<(Direction, FluidState)> {
    let mut lowest = 1000;
    // indexed by Direction ordinal (EnumMap)
    let mut result: [Option<FluidState>; 6] = [None; 6];
    let mut sc: Option<SpreadContext> = None;
    for d in HORIZONTAL {
        let test_pos = pos.relative(d);
        let test_state = ctx.block_state(test_pos);
        let test_fluid = fluid_state(test_state);
        if !can_maybe_pass_through(ctx, fam, pos, state, d, test_pos, test_state, test_fluid) {
            continue;
        }
        let new_fluid = get_new_liquid(ctx, fam, test_pos, test_state);
        if !can_hold_specific_fluid(ctx, test_pos, test_state, new_fluid.kind) {
            continue;
        }
        let sc = sc.get_or_insert_with(|| SpreadContext { origin: pos, states: HashMap::new(), holes: HashMap::new() });
        let distance =
            if sc.is_hole(ctx, fam, test_pos) { 0 } else { get_slope_distance(ctx, fam, test_pos, 1, d.opposite(), test_state, sc) };
        if distance < lowest {
            result = [None; 6];
        }
        if distance <= lowest {
            if can_be_replaced_with(ctx, test_fluid, test_pos, new_fluid.kind, d) {
                result[d as usize] = Some(new_fluid);
            }
            lowest = distance;
        }
    }
    let mut out = Vec::with_capacity(4);
    for (i, r) in result.iter().enumerate() {
        if let Some(f) = r {
            out.push((crate::block::props::dir_from_ordinal(i as u8), *f));
        }
    }
    out
}

/// vanilla `FlowingFluid.canHoldAnyFluid` (LiquidBlockContainer or `#washed_away_by_fluids`)
#[inline]
pub fn can_hold_any_fluid(state: BlockState) -> bool {
    container::is_liquid_block_container(state.block()) || keys::WASHED_AWAY_BY_FLUIDS.state(state)
}

/// vanilla `FlowingFluid.canHoldFluid`
fn can_hold_fluid(ctx: &Ctx, pos: BlockPos, state: BlockState, fluid: FluidKind) -> bool {
    can_hold_any_fluid(state) && can_hold_specific_fluid(ctx, pos, state, fluid)
}

/// vanilla `FlowingFluid.canHoldSpecificFluid`
fn can_hold_specific_fluid(ctx: &Ctx, pos: BlockPos, state: BlockState, fluid: FluidKind) -> bool {
    if container::is_liquid_block_container(state.block()) {
        return container::can_place_liquid(ctx, None, pos, state, fluid);
    }
    true
}

// ---- lava random tick -------------------------------------------------------------------------

/// vanilla `LavaFluid.randomTick`: sets fire above flammable blocks near the lava.
pub fn lava_random_tick(ctx: &mut Ctx, pos: BlockPos) {
    if !ctx.can_spread_fire_around(pos) {
        return;
    }
    let passes = ctx.level.random.next_int_bound(3);
    if passes > 0 {
        let mut test = pos;
        for _ in 0..passes {
            let dx = ctx.level.random.next_int_bound(3) - 1;
            let dz = ctx.level.random.next_int_bound(3) - 1;
            test = BlockPos::new(test.x + dx, test.y + 1, test.z + dz);
            if !ctx.is_loaded(test) {
                return;
            }
            let bs = ctx.block_state(test);
            if bs.is_air() {
                if has_flammable_neighbours(ctx, test) {
                    let fire = crate::block::behaviours::fire::base_fire_state(ctx, test);
                    ctx.set_block_and_update(test, fire);
                    return;
                }
            } else if keys::BLOCKS_LAVA_FIRE_SPREAD.state(bs) {
                return;
            }
        }
        return;
    }
    for _ in 0..3 {
        let dx = ctx.level.random.next_int_bound(3) - 1;
        let dz = ctx.level.random.next_int_bound(3) - 1;
        let test = BlockPos::new(pos.x + dx, pos.y, pos.z + dz);
        if !ctx.is_loaded(test) {
            return;
        }
        if ctx.block_state(test.above()).is_air() && is_flammable(ctx, test) {
            let fire = crate::block::behaviours::fire::base_fire_state(ctx, test);
            ctx.set_block_and_update(test.above(), fire);
        }
    }
}

fn has_flammable_neighbours(ctx: &Ctx, pos: BlockPos) -> bool {
    Direction::ALL.into_iter().any(|d| is_flammable(ctx, pos.relative(d)))
}

/// vanilla `LavaFluid.isFlammable` (`ignitedByLava`, unloaded → false)
fn is_flammable(ctx: &Ctx, pos: BlockPos) -> bool {
    let min = ctx.level.dim.min_y;
    let inside = pos.y >= min && pos.y < min + ctx.level.dim.height as i32;
    if inside && !ctx.is_loaded(pos) {
        return false;
    }
    ctx.block_state(pos).physical().ignited_by_lava
}

/// vanilla `FlowingFluid.getFlow` (entity pushing / boat movement; used by agent A).
pub fn get_flow(ctx: &Ctx, pos: BlockPos, f: FluidState) -> mc_protocol::types::Vec3 {
    use crate::physics::vec;
    let Some(fam) = f.family() else { return mc_protocol::types::Vec3::new(0.0, 0.0, 0.0) };
    let affects = |n: FluidState| n.is_empty() || n.family() == Some(fam);
    let (mut flow_x, mut flow_z) = (0.0f64, 0.0f64);
    for d in HORIZONTAL {
        let bp = pos.relative(d);
        let nf = ctx.fluid_state(bp);
        if !affects(nf) {
            continue;
        }
        let nh = nf.own_height();
        let mut distance = 0.0f32;
        if nh == 0.0 {
            if !keys::BLOCKS_FLUID_FLOW.state(ctx.block_state(bp)) {
                let below = bp.below();
                let bf = ctx.fluid_state(below);
                if affects(bf) {
                    let h2 = bf.own_height();
                    if h2 > 0.0 {
                        distance = f.own_height() - (h2 - 0.8888889f32);
                    }
                }
            }
        } else if nh > 0.0 {
            distance = f.own_height() - nh;
        }
        if distance != 0.0 {
            let (sx, _, sz) = d.offset();
            flow_x += (sx as f32 * distance) as f64;
            flow_z += (sz as f32 * distance) as f64;
        }
    }
    let mut flow = mc_protocol::types::Vec3::new(flow_x, 0.0, flow_z);
    if f.falling {
        for d in HORIZONTAL {
            let bp = pos.relative(d);
            if is_solid_face(ctx, fam, bp, d) || is_solid_face(ctx, fam, bp.above(), d) {
                flow = vec::add(vec::normalize(flow), mc_protocol::types::Vec3::new(0.0, -6.0, 0.0));
                break;
            }
        }
    }
    vec::normalize(flow)
}

/// vanilla `FlowingFluid.isSolidFace`
fn is_solid_face(ctx: &Ctx, fam: Family, pos: BlockPos, dir: Direction) -> bool {
    let state = ctx.block_state(pos);
    if fluid_state(state).family() == Some(fam) {
        return false;
    }
    if dir == Direction::Up {
        return true;
    }
    if crate::block::registry::is_instance(state.block(), "IceBlock") {
        return false;
    }
    crate::block::shapes::is_face_sturdy(state, pos, dir)
}

/// Whether a block state's `waterlogged` property is set (vanilla `SimpleWaterloggedBlock`).
#[inline]
pub fn is_waterlogged(s: BlockState) -> bool {
    props::WATERLOGGED.bool(s)
}

/// Unused helper kept for API symmetry with vanilla's `Fluids.WATER.getSource(false)`.
pub fn water_source() -> FluidState {
    FluidState::source(Family::Water, false)
}

/// Re-export of the state helper for behaviours that check `state.is(Blocks.WATER)`.
pub fn is_water_block(s: BlockState) -> bool {
    s.is(B::WATER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_ids_and_states() {
        for (k, n) in [
            (FluidKind::Empty, "minecraft:empty"),
            (FluidKind::FlowingWater, "minecraft:flowing_water"),
            (FluidKind::Water, "minecraft:water"),
            (FluidKind::FlowingLava, "minecraft:flowing_lava"),
            (FluidKind::Lava, "minecraft:lava"),
        ] {
            assert_eq!(FluidType::by_name(n), Some(k.tick_type()), "{n}");
        }
        let w = |l: i32| props::LEVEL.with_int(B::WATER.default_state(), l);
        assert_eq!(fluid_state(w(0)), FluidState::source(Family::Water, false));
        assert_eq!(fluid_state(w(3)), FluidState::flowing(Family::Water, 5, false));
        assert_eq!(fluid_state(w(8)), FluidState::flowing(Family::Water, 8, true));
        assert_eq!(fluid_state(w(15)), FluidState::flowing(Family::Water, 8, true));
        for l in 0..16 {
            let f = fluid_state(w(l));
            // createLegacyBlock(getFluidState(level)) == level except 9..15 (all fall to 8)
            assert_eq!(props::LEVEL.int(f.create_legacy_block()), if l >= 8 { 8 } else { l });
        }
        let stairs = BlockState::parse("oak_stairs[waterlogged=true]").unwrap();
        assert_eq!(fluid_state(stairs), FluidState::source(Family::Water, false));
        assert!(fluid_state(BlockState::parse("oak_stairs[waterlogged=false]").unwrap()).is_empty());
        assert!(fluid_state(B::BUBBLE_COLUMN.default_state()).is_source_of(FluidKind::Water));
        assert!(fluid_state(B::KELP.default_state()).is_source_of(FluidKind::Water));
        assert!(fluid_state(BlockState::AIR).is_empty());
        let lava = props::LEVEL.with_int(B::LAVA.default_state(), 2);
        assert_eq!(fluid_state(lava), FluidState::flowing(Family::Lava, 6, false));
        assert_eq!(fluid_state(lava).own_height(), 6.0f32 / 9.0f32);
    }

    #[test]
    fn same_and_tags() {
        assert!(FluidKind::Water.is_same(FluidKind::FlowingWater));
        assert!(!FluidKind::Water.is_same(FluidKind::Lava));
        assert!(FluidKind::Empty.is_same(FluidKind::Empty));
        assert!(!FluidKind::Empty.is_same(FluidKind::Water));
    }
}
