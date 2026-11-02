//! vanilla column / attached growing plants: `CactusBlock`, `SugarCaneBlock`, `CocoaBlock` and
//! the `GrowingPlantHeadBlock` / `GrowingPlantBodyBlock` family (kelp, weeping vines,
//! twisting vines, cave vines with glow berries): survival (scheduled-tick destruction),
//! growth random ticks, head/body conversion, bone meal, berry picking.
//!
//! Not implemented: cactus contact damage (agent A's damage API; logged once).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::super::bonemeal::Source;
use super::super::tags::keys;
use super::super::{
    BlockBehaviour, BlockHit, EntityRef, HORIZONTAL, InteractionResult, PlaceContext, PosExt, flags, ids as B, props, registry, shapes,
};
use crate::fluid::FluidKind;
use crate::game::ctx::Ctx;

fn once(what: &'static str) {
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&what) {
        s.push(what);
        tracing::warn!("unimplemented: {what}");
    }
}

/// `level.getBlockState(pos.below(height)).is(block)` column height below `pos` (bounded by the
/// build height)
fn column_below(ctx: &Ctx, pos: BlockPos, b: Block, stop: impl Fn(i32) -> bool) -> i32 {
    let mut height = 1;
    while ctx.inside_build_height(pos.y - height) && ctx.block_state(pos.below_n(height)).block() == b {
        height += 1;
        if stop(height) {
            break;
        }
    }
    height
}

// ---- cactus -----------------------------------------------------------------------------------

pub struct Cactus;
pub static CACTUS: Cactus = Cactus;

/// vanilla `CactusBlock.canSurvive`
fn cactus_can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    for d in HORIZONTAL {
        let n = pos.relative(d);
        if ctx.block_state(n).physical().solid || ctx.fluid_state(n).is_lava() {
            return false;
        }
    }
    let below = ctx.block_state(pos.below());
    (below.block() == B::CACTUS || keys::SUPPORTS_CACTUS.state(below))
        && !registry::is_instance(ctx.block_state(pos.above()).block(), "LiquidBlock")
}

impl BlockBehaviour for Cactus {
    fn class_name(&self) -> &'static str {
        "CactusBlock"
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        cactus_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if !cactus_can_survive(ctx, pos) {
            ctx.schedule_tick(pos, state.block(), 1);
        }
        state
    }
    fn tick(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !cactus_can_survive(ctx, pos) {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let above = pos.above();
        if !ctx.block_state(above).is_air() {
            return;
        }
        let age = props::AGE.int(state);
        // the column below: stop (return) at height 3 with age 15
        let mut height = 1;
        while ctx.inside_build_height(pos.y - height) && ctx.block_state(pos.below_n(height)).block() == B::CACTUS {
            height += 1;
            if height == 3 && age == 15 {
                return;
            }
        }
        if age == 8 && cactus_can_survive(ctx, above) {
            let chance = if height >= 3 { 0.25 } else { 0.1 };
            if ctx.level.random.next_double() <= chance {
                ctx.set_block_and_update(above, B::CACTUS_FLOWER.default_state());
            }
        } else if age == 15 && height < 3 {
            ctx.set_block_and_update(above, B::CACTUS.default_state());
            let reset = props::AGE.with_int(state, 0);
            ctx.set_block(pos, reset, flags::UPDATE_NONE);
            // vanilla level.neighborChanged(aboveBlock, above, this, null, false)
            ctx.neighbor_changed_full(reset, above, B::CACTUS, None, false);
        }
        if age < 15 {
            ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_NONE);
        }
    }
    fn entity_inside(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _entity: EntityRef<'_>) {
        once("cactus contact damage (agent A's damage sources)");
    }
}

// ---- sugar cane ---------------------------------------------------------------------------------

pub struct SugarCane;
pub static SUGAR_CANE: SugarCane = SugarCane;

/// vanilla `SugarCaneBlock.canSurvive`
fn sugar_cane_can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    let below = ctx.block_state(pos.below());
    if below.block() == B::SUGAR_CANE {
        return true;
    }
    if !keys::SUPPORTS_SUGAR_CANE.state(below) {
        return false;
    }
    let bp = pos.below();
    HORIZONTAL.iter().any(|d| {
        let n = bp.relative(*d);
        super::vegetation::fluid_tag(ctx.fluid_state(n).kind, "minecraft:supports_sugar_cane_adjacently")
            || keys::SUPPORTS_SUGAR_CANE_ADJACENTLY.state(ctx.block_state(n))
    })
}

impl BlockBehaviour for SugarCane {
    fn class_name(&self) -> &'static str {
        "SugarCaneBlock"
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        sugar_cane_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if !sugar_cane_can_survive(ctx, pos) {
            ctx.schedule_tick(pos, state.block(), 1);
        }
        state
    }
    fn tick(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !sugar_cane_can_survive(ctx, pos) {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !ctx.block_state(pos.above()).is_air() {
            return;
        }
        let height = column_below(ctx, pos, B::SUGAR_CANE, |_| false);
        if height < 3 {
            let age = props::AGE.int(state);
            if age == 15 {
                ctx.set_block_and_update(pos.above(), B::SUGAR_CANE.default_state());
                ctx.set_block(pos, props::AGE.with_int(state, 0), flags::UPDATE_NONE);
            } else {
                ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_NONE);
            }
        }
    }
}

// ---- cocoa ------------------------------------------------------------------------------------

pub struct Cocoa;
pub static COCOA: Cocoa = Cocoa;

fn cocoa_can_survive(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    props::FACING.dir(state).is_some_and(|d| keys::SUPPORTS_COCOA.state(ctx.block_state(pos.relative(d))))
}

impl BlockBehaviour for Cocoa {
    fn class_name(&self) -> &'static str {
        "CocoaBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        for d in place.nearest_looking_directions() {
            if matches!(d, Direction::Up | Direction::Down) {
                continue;
            }
            let s = props::FACING.with_dir(b.default_state(), d);
            if cocoa_can_survive(ctx, s, pos) {
                return Some(s);
            }
        }
        None
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        cocoa_can_survive(ctx, state, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        if Some(dir) == props::FACING.dir(state) && !cocoa_can_survive(ctx, state, pos) {
            return BlockState::AIR;
        }
        state
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let age = props::AGE.int(state);
        if ctx.level.random.next_int_bound(5) == 0 && age < 2 {
            ctx.set_block(pos, props::AGE.with_int(state, age + 1), flags::UPDATE_CLIENTS);
        }
    }
    fn is_valid_bonemeal_target(&self, state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        props::AGE.int(state) < 2
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        ctx.set_block(pos, props::AGE.with_int(state, props::AGE.int(state) + 1), flags::UPDATE_CLIENTS);
    }
}

// ---- GrowingPlantHeadBlock / GrowingPlantBodyBlock ----------------------------------------------

/// The vanilla configuration of a growing plant (head / body pair).
#[derive(Clone, Copy)]
struct Growing {
    head: Block,
    body: Block,
    dir: Direction,
    /// `scheduleFluidTicks` (kelp)
    fluid_ticks: bool,
    /// `growPerTickProbability`
    grow_probability: f64,
}

fn growing(b: Block) -> Option<Growing> {
    let g = |head, body, dir, fluid_ticks, grow_probability| Some(Growing { head, body, dir, fluid_ticks, grow_probability });
    if b == B::KELP || b == B::KELP_PLANT {
        g(B::KELP, B::KELP_PLANT, Direction::Up, true, 0.14)
    } else if b == B::WEEPING_VINES || b == B::WEEPING_VINES_PLANT {
        g(B::WEEPING_VINES, B::WEEPING_VINES_PLANT, Direction::Down, false, 0.1)
    } else if b == B::TWISTING_VINES || b == B::TWISTING_VINES_PLANT {
        g(B::TWISTING_VINES, B::TWISTING_VINES_PLANT, Direction::Up, false, 0.1)
    } else if b == B::CAVE_VINES || b == B::CAVE_VINES_PLANT {
        g(B::CAVE_VINES, B::CAVE_VINES_PLANT, Direction::Down, false, 0.1)
    } else {
        None
    }
}

/// `GrowingPlantHeadBlock.canGrowInto`
fn can_grow_into(g: Growing, s: BlockState) -> bool {
    if g.head == B::KELP { s.block() == B::WATER } else { s.is_air() }
}

/// `canAttachTo` (kelp: not `#cannot_support_kelp`)
fn can_attach_to(g: Growing, s: BlockState) -> bool {
    g.head != B::KELP || !keys::CANNOT_SUPPORT_KELP.state(s)
}

/// vanilla `GrowingPlantBlock.canSurvive`
fn growing_can_survive(ctx: &Ctx, g: Growing, pos: BlockPos) -> bool {
    let ap = pos.relative(g.dir.opposite());
    let a = ctx.block_state(ap);
    if !can_attach_to(g, a) {
        return false;
    }
    a.block() == g.head || a.block() == g.body || shapes::is_face_sturdy(a, ap, g.dir)
}

/// `GrowingPlantHeadBlock.getStateForPlacement(random)`: a random age 0–24
fn head_for_placement(ctx: &mut Ctx, g: Growing) -> BlockState {
    let age = ctx.level.random.next_int_bound(25);
    props::AGE.with_int(g.head.default_state(), age)
}

/// `NetherVines.getBlocksToGrowWhenBonemealed`
fn nether_vines_blocks_to_grow(ctx: &mut Ctx) -> i32 {
    let mut p = 1.0f64;
    let mut n = 0;
    while ctx.level.random.next_double() < p {
        p *= 0.826;
        n += 1;
    }
    n
}

fn is_cave_vines(g: Growing) -> bool {
    g.head == B::CAVE_VINES
}

/// vanilla `BlockUtil.getTopConnectedBlock(level, pos, body, dir, head)`
fn top_connected(ctx: &Ctx, g: Growing, pos: BlockPos) -> Option<BlockPos> {
    let mut p = pos;
    loop {
        p = p.relative(g.dir);
        let s = ctx.block_state(p);
        if s.block() == g.body && ctx.inside_build_height(p.y) {
            continue;
        }
        return (s.block() == g.head).then_some(p);
    }
}

/// `GrowingPlantHeadBlock.performBonemeal`
fn head_bonemeal(ctx: &mut Ctx, g: Growing, state: BlockState, pos: BlockPos) {
    let mut forward = pos.relative(g.dir);
    let mut next_age = (props::AGE.int(state) + 1).min(25);
    let blocks = if g.head == B::KELP { 1 } else { nether_vines_blocks_to_grow(ctx) };
    let mut i = 0;
    while i < blocks && can_grow_into(g, ctx.block_state(forward)) && ctx.inside_build_height(forward.y) {
        ctx.set_block_and_update(forward, props::AGE.with_int(state, next_age));
        forward = forward.relative(g.dir);
        next_age = (next_age + 1).min(25);
        i += 1;
    }
}

pub struct GrowingPlant;
pub static GROWING_PLANT: GrowingPlant = GrowingPlant;

impl BlockBehaviour for GrowingPlant {
    fn class_name(&self) -> &'static str {
        "GrowingPlantBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let g = growing(b)?;
        let pos = place.clicked_pos();
        // KelpBlock.getStateForPlacement: only in full water
        if g.head == B::KELP {
            let f = ctx.fluid_state(pos);
            if !(f.is_water() && f.is_full()) {
                return None;
            }
        }
        let toward = ctx.block_state(pos.relative(g.dir));
        if toward.block() == g.head || toward.block() == g.body {
            return Some(g.body.default_state());
        }
        // head.getStateForPlacement(level.getRandom()): the random age is drawn by the caller
        // through `random_head_age` (placement takes `&Ctx`); see `set_placed_by`
        Some(g.head.default_state())
    }
    fn set_placed_by(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, _p: Option<usize>, _i: &crate::item::ItemStack) {
        // the random age of a freshly placed head (vanilla draws it inside getStateForPlacement)
        if let Some(g) = growing(state.block())
            && state.block() == g.head
            && state == g.head.default_state()
        {
            let s = head_for_placement(ctx, g);
            ctx.set_block(pos, s, flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE);
        }
    }
    fn can_be_replaced(&self, state: BlockState, place: &PlaceContext) -> bool {
        let base = state.is_replaceable() && (place.item.is_empty() || super::super::place::item_block(&place.item) != Some(state.block()));
        // GrowingPlantBodyBlock.canBeReplaced: not with the head's item
        if let Some(g) = growing(state.block())
            && state.block() == g.body
            && base
            && super::super::place::item_block(&place.item) == Some(g.head)
        {
            return false;
        }
        base
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        growing(state.block()).is_none_or(|g| growing_can_survive(ctx, g, pos))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        let Some(g) = growing(state.block()) else { return state };
        if state.block() == g.head {
            if dir == g.dir.opposite() {
                if !growing_can_survive(ctx, g, pos) {
                    ctx.schedule_tick(pos, state.block(), 1);
                } else {
                    let ahead = ctx.block_state(pos.relative(g.dir));
                    if ahead.block() == g.head || ahead.block() == g.body {
                        return body_from_head(g, state);
                    }
                }
            }
            if dir == g.dir && (n.block() == g.head || n.block() == g.body) {
                return body_from_head(g, state);
            }
        } else {
            if dir == g.dir.opposite() && !growing_can_survive(ctx, g, pos) {
                ctx.schedule_tick(pos, state.block(), 1);
            }
            if dir == g.dir && n.block() != g.body && n.block() != g.head {
                let mut head = head_for_placement(ctx, g);
                // CaveVinesPlantBlock.updateHeadAfterConvertedFromBody: keep the berries
                if is_cave_vines(g) {
                    head = props::BERRIES.with_bool(head, props::BERRIES.bool(state));
                }
                return head;
            }
        }
        if g.fluid_ticks {
            ctx.schedule_fluid_tick(pos, FluidKind::Water.tick_type(), super::WATER_TICK_DELAY);
        }
        state
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if let Some(g) = growing(state.block())
            && !growing_can_survive(ctx, g, pos)
        {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let Some(g) = growing(state.block()) else { return };
        if state.block() != g.head {
            return;
        }
        if props::AGE.int(state) < 25 && ctx.level.random.next_double() < g.grow_probability {
            let gp = pos.relative(g.dir);
            if can_grow_into(g, ctx.block_state(gp)) {
                // getGrowIntoState: state.cycle(AGE) (+ cave vines: berries with 11 %)
                let age = props::AGE.int(state);
                let mut s = props::AGE.with_int(state, if age >= 25 { 0 } else { age + 1 });
                if is_cave_vines(g) {
                    s = props::BERRIES.with_bool(s, ctx.level.random.next_float() < 0.11);
                }
                ctx.set_block_and_update(gp, s);
            }
        }
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        // CaveVines.use: pick the glow berries
        if !growing(state.block()).is_some_and(is_cave_vines) || !props::BERRIES.bool(state) {
            return InteractionResult::Pass;
        }
        super::drop_from_block_interact_loot_table(ctx, "minecraft:harvest/cave_vine", pos, state, None, Some(player));
        // Mth.randomBetween(random, 0.8f, 1.2f)
        let pitch = ctx.level.random.next_float() * (1.2f32 - 0.8f32) + 0.8f32;
        ctx.play_block_sound(None, pos, "minecraft:block.cave_vines.pick_berries", crate::game::ctx::sound_source::BLOCKS, 1.0, pitch);
        let new = props::BERRIES.with_bool(state, false);
        ctx.set_block(pos, new, flags::UPDATE_CLIENTS);
        ctx.game_event(super::super::game_event::BLOCK_CHANGE, pos, Some(super::super::game_event::EventSource::Player(player)));
        InteractionResult::Success
    }
    fn is_valid_bonemeal_target(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        let Some(g) = growing(state.block()) else { return false };
        if is_cave_vines(g) {
            return !props::BERRIES.bool(state);
        }
        let head_pos = if state.block() == g.head { Some(pos) } else { top_connected(ctx, g, pos) };
        head_pos.is_some_and(|hp| {
            let gp = hp.relative(g.dir);
            can_grow_into(g, ctx.block_state(gp)) && ctx.inside_build_height(gp.y)
        })
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        let Some(g) = growing(state.block()) else { return };
        if is_cave_vines(g) {
            ctx.set_block(pos, props::BERRIES.with_bool(state, true), flags::UPDATE_CLIENTS);
            return;
        }
        if state.block() == g.head {
            head_bonemeal(ctx, g, state, pos);
        } else if let Some(hp) = top_connected(ctx, g, pos) {
            let hs = ctx.block_state(hp);
            head_bonemeal(ctx, g, hs, hp);
        }
    }
}

/// `updateBodyAfterConvertedFromHead(head, body.defaultBlockState())`
fn body_from_head(g: Growing, head: BlockState) -> BlockState {
    let body = g.body.default_state();
    if is_cave_vines(g) { props::BERRIES.with_bool(body, props::BERRIES.bool(head)) } else { body }
}

// ---- bamboo -------------------------------------------------------------------------------------

pub struct Bamboo;
pub static BAMBOO: Bamboo = Bamboo;
pub struct BambooSapling;
pub static BAMBOO_SAPLING: BambooSapling = BambooSapling;

fn bamboo_can_survive(ctx: &Ctx, pos: BlockPos) -> bool {
    keys::SUPPORTS_BAMBOO.state(ctx.block_state(pos.below()))
}

/// `BambooStalkBlock.getHeightAboveUpToMax` / `getHeightBelowUpToMax`
fn bamboo_height(ctx: &Ctx, pos: BlockPos, up: bool) -> i32 {
    let mut h = 0;
    while h < 16 && ctx.block_state(if up { pos.above_n(h + 1) } else { pos.below_n(h + 1) }).block() == B::BAMBOO {
        h += 1;
    }
    h
}

/// vanilla `BambooStalkBlock.growBamboo`
fn grow_bamboo(ctx: &mut Ctx, state: BlockState, pos: BlockPos, height: i32) {
    let below = ctx.block_state(pos.below());
    let two_below_pos = pos.below_n(2);
    let two_below = ctx.block_state(two_below_pos);
    let mut leaves = "none";
    if height >= 1 {
        if below.block() != B::BAMBOO || props::LEAVES.str(below) == Some("none") {
            leaves = "small";
        } else {
            leaves = "large";
            if two_below.block() == B::BAMBOO {
                ctx.set_block_and_update(pos.below(), props::LEAVES.with_str(below, "small"));
                ctx.set_block_and_update(two_below_pos, props::LEAVES.with_str(two_below, "none"));
            }
        }
    }
    let age = if props::AGE.int(state) == 1 || two_below.block() == B::BAMBOO { 1 } else { 0 };
    let stage = if (height < 11 || ctx.level.random.next_float() >= 0.25) && height != 15 { 0 } else { 1 };
    let s = props::AGE.with_int(B::BAMBOO.default_state(), age);
    let s = props::LEAVES.with_str(s, leaves);
    ctx.set_block_and_update(pos.above(), props::STAGE.with_int(s, stage));
}

impl BlockBehaviour for Bamboo {
    fn class_name(&self) -> &'static str {
        "BambooStalkBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        if !ctx.fluid_state(pos).is_empty() {
            return None;
        }
        let below = ctx.block_state(pos.below());
        if !keys::SUPPORTS_BAMBOO.state(below) {
            return None;
        }
        if below.block() == B::BAMBOO_SAPLING {
            return Some(props::AGE.with_int(b.default_state(), 0));
        }
        if below.block() == B::BAMBOO {
            let age = if props::AGE.int(below) > 0 { 1 } else { 0 };
            return Some(props::AGE.with_int(b.default_state(), age));
        }
        let above = ctx.block_state(pos.above());
        if above.block() == B::BAMBOO {
            return Some(props::AGE.with_int(b.default_state(), props::AGE.int(above)));
        }
        Some(B::BAMBOO_SAPLING.default_state())
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        bamboo_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        if !bamboo_can_survive(ctx, pos) {
            ctx.schedule_tick(pos, state.block(), 1);
        }
        if dir == Direction::Up && n.block() == B::BAMBOO && props::AGE.int(n) > props::AGE.int(state) {
            // state.cycle(AGE) (AGE_1)
            return props::AGE.with_int(state, 1 - props::AGE.int(state));
        }
        state
    }
    fn tick(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if !bamboo_can_survive(ctx, pos) {
            ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
        }
    }
    fn random_tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::STAGE.int(state) == 0
            && ctx.level.random.next_int_bound(3) == 0
            && ctx.block_state(pos.above()).is_air()
            && ctx.raw_brightness(pos.above(), 0) >= 9
        {
            let height = bamboo_height(ctx, pos, false) + 1;
            if height < 16 {
                grow_bamboo(ctx, state, pos, height);
            }
        }
    }
    fn is_valid_bonemeal_target(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        let above = bamboo_height(ctx, pos, true);
        let below = bamboo_height(ctx, pos, false);
        let growth = pos.above_n(above + 1);
        above + below + 1 < 16
            && props::STAGE.int(ctx.block_state(pos.above_n(above))) != 1
            && ctx.inside_build_height(growth.y)
            && ctx.block_state(growth).is_air()
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        let above = bamboo_height(ctx, pos, true);
        let below = bamboo_height(ctx, pos, false);
        let total = above + below + 1;
        let n = 1 + ctx.level.random.next_int_bound(2);
        // heightAbove and totalHeight grow by one per new stalk
        for i in 0..n {
            let top = pos.above_n(above + i);
            let top_state = ctx.block_state(top);
            let growth = top.above();
            if total + i >= 16
                || props::STAGE.int(top_state) == 1
                || !ctx.block_state(growth).is_air()
                || !ctx.inside_build_height(growth.y)
            {
                return;
            }
            grow_bamboo(ctx, top_state, top, total + i);
        }
    }
}

impl BlockBehaviour for BambooSapling {
    fn class_name(&self) -> &'static str {
        "BambooSaplingBlock"
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        bamboo_can_survive(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        if !bamboo_can_survive(ctx, pos) {
            return BlockState::AIR;
        }
        if dir == Direction::Up && n.block() == B::BAMBOO {
            return B::BAMBOO.default_state();
        }
        state
    }
    fn random_tick(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if ctx.level.random.next_int_bound(3) == 0 && ctx.block_state(pos.above()).is_air() && ctx.raw_brightness(pos.above(), 0) >= 9 {
            ctx.set_block_and_update(pos.above(), props::LEAVES.with_str(B::BAMBOO.default_state(), "small"));
        }
    }
    fn is_valid_bonemeal_target(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) -> bool {
        ctx.block_state(pos.above()).is_air() && ctx.inside_build_height(pos.y + 1)
    }
    fn is_bonemeal_success(&self, _state: BlockState, _ctx: &mut Ctx, _pos: BlockPos, _source: Source) -> bool {
        true
    }
    fn perform_bonemeal(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _source: Source) {
        ctx.set_block_and_update(pos.above(), props::LEAVES.with_str(B::BAMBOO.default_state(), "small"));
    }
}
