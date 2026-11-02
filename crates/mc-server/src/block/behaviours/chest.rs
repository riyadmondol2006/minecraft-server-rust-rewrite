//! vanilla `ChestBlock` (+ trapped/copper chests, which share it): double-chest placement and
//! connection, opening the menu (`DoubleBlockCombiner`), lid block event, comparator output.
//!
//! Not ported: trapped chest redstone output, piglin anger, chest open statistics, the
//! `lock` predicate (locked chests refuse to open, see `open`).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::Component;
use mc_protocol::types::{BlockPos, Direction};

use super::super::shapes::DirExt;
use super::super::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext, StateExt};
use super::{placement_waterlogged, tick_water_if_waterlogged};
use crate::block_entity::chest::ChestBlockEntity;
use crate::game::ctx::Ctx;

pub struct Chest;
pub static CHEST: Chest = Chest;

/// vanilla `ChestBlock.getConnectedDirection`
pub fn connected_direction(state: BlockState) -> Direction {
    let f = super::facing(state).unwrap_or(Direction::North);
    if state.get("type") == Some("left") { f.clock_wise() } else { f.counter_clock_wise() }
}

fn opposite_type(t: &str) -> &'static str {
    match t {
        "left" => "right",
        "right" => "left",
        _ => "single",
    }
}

/// vanilla `candidatePartnerFacing`
fn candidate_partner_facing(ctx: &Ctx, me: Block, pos: BlockPos, dir: Direction) -> Option<Direction> {
    let s = ctx.block_state(pos.relative(dir));
    (s.block() == me && s.get("type") == Some("single")).then(|| super::facing(s)).flatten()
}

/// vanilla `ChestBlock.isChestBlockedAt`: a redstone conductor above, or a sitting cat on top.
pub fn is_chest_blocked_at(ctx: &Ctx, pos: BlockPos) -> bool {
    let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
    if ctx.block_state(above).physical().redstone_conductor {
        return true;
    }
    // vanilla isCatSittingOnChest: cats are not modelled; saved cats keep their NBT (`Sitting`)
    let bb = crate::physics::Aabb::new(
        pos.x as f64,
        pos.y as f64 + 1.0,
        pos.z as f64,
        pos.x as f64 + 1.0,
        pos.y as f64 + 2.0,
        pos.z as f64 + 1.0,
    );
    let cat = crate::entity::types::kind("minecraft:cat");
    let mut sitting = false;
    ctx.level.entities.query(&bb, |_, e| {
        if e.base.kind == cat && e.base.bb().intersects(&bb) && e.base.raw.get("Sitting").and_then(|v| v.as_bool()) == Some(true) {
            sitting = true;
            return false;
        }
        true
    });
    sitting
}

/// vanilla `DoubleBlockCombiner.combineWithNeigbour` for chests: `None` = acceptNone (no block
/// entity or blocked), else (first, second) with `first` the `right` half.
pub fn combine(ctx: &Ctx, state: BlockState, pos: BlockPos, ignore_blocked: bool) -> Option<(BlockPos, Option<BlockPos>)> {
    let is_chest_be = |p: BlockPos| ctx.level.block_entity(p).is_some_and(|be| be.logic_as::<ChestBlockEntity>().is_some());
    if !is_chest_be(pos) {
        return None;
    }
    if !ignore_blocked && is_chest_blocked_at(ctx, pos) {
        return None;
    }
    let t = state.get("type").unwrap_or("single");
    if t == "single" {
        return Some((pos, None));
    }
    let np = pos.relative(connected_direction(state));
    let ns = ctx.block_state(np);
    let nt = ns.get("type").unwrap_or("single");
    if ns.block() == state.block() && nt != "single" && nt != t && ns.get("facing") == state.get("facing") {
        if !ignore_blocked && is_chest_blocked_at(ctx, np) {
            return None;
        }
        if is_chest_be(np) {
            // vanilla BlockType FIRST = RIGHT
            return Some(if t == "right" { (pos, Some(np)) } else { (np, Some(pos)) });
        }
    }
    Some((pos, None))
}

/// vanilla `ChestBlock.useWithoutItem` → `getMenuProvider` → `ServerPlayer.openMenu`.
pub fn open(ctx: &mut Ctx, player: usize, state: BlockState, pos: BlockPos) {
    let Some((first, second)) = combine(ctx, state, pos, false) else { return };
    let locked =
        [Some(first), second].into_iter().flatten().any(|p| ctx.level.block_entity(p).is_some_and(|be| be.raw.contains_key("lock")));
    let title = match second {
        None => crate::menu::chest::container_title(ctx, first, "container.chest"),
        Some(s) => crate::menu::chest::custom_name(ctx, first)
            .or_else(|| crate::menu::chest::custom_name(ctx, s))
            .unwrap_or_else(|| Component::translatable("container.chestDouble", vec![])),
    };
    if locked {
        // vanilla BaseContainerBlockEntity.canOpen evaluates the lock's item predicate;
        // predicates are not implemented, so locked containers stay closed.
        tracing::warn!("unimplemented: container lock predicates; refusing to open locked chest at {pos:?}");
        ctx.players[player].send(&mc_protocol::packets::play::SystemChat {
            content: Component::translatable("container.isLocked", vec![title]),
            overlay: true,
        });
        return;
    }
    crate::menu::chest::open_menu(ctx, player, title, |ctx, id| {
        let menu = crate::menu::chest::chest_menu(id, first, second);
        // vanilla ChestMenu constructor: container.startOpen(player)
        if !ctx.players[player].is_spectator() {
            crate::block_entity::chest::start_open(ctx, first, player);
            if let Some(s) = second {
                crate::block_entity::chest::start_open(ctx, s, player);
            }
        }
        Some(menu)
    });
}

impl BlockBehaviour for Chest {
    fn class_name(&self) -> &'static str {
        "ChestBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let mut ty = "single";
        let mut facing = place.horizontal_direction().opposite();
        let secondary = place.secondary_use;
        let face = place.clicked_face();
        let pos = place.clicked_pos();
        if face.is_horizontal()
            && secondary
            && let Some(nf) = candidate_partner_facing(ctx, b, pos, face.opposite())
            && nf.axis() != face.axis()
        {
            facing = nf;
            ty = if facing.counter_clock_wise() == face.opposite() { "right" } else { "left" };
        }
        if ty == "single" && !secondary {
            // vanilla getChestType
            if Some(facing) == candidate_partner_facing(ctx, b, pos, facing.clock_wise()) {
                ty = "left";
            } else if Some(facing) == candidate_partner_facing(ctx, b, pos, facing.counter_clock_wise()) {
                ty = "right";
            }
        }
        Some(
            b.default_state()
                .with_prop("facing", facing.name())
                .with_prop("type", ty)
                .with_bool("waterlogged", placement_waterlogged(ctx, pos)),
        )
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, n: BlockState) -> BlockState {
        tick_water_if_waterlogged(ctx, state, pos);
        if n.block() == state.block() && dir.is_horizontal() {
            let nt = n.get("type").unwrap_or("single");
            if state.get("type") == Some("single")
                && nt != "single"
                && state.get("facing") == n.get("facing")
                && connected_direction(n) == dir.opposite()
            {
                return state.with_prop("type", opposite_type(nt));
            }
        } else if connected_direction(state) == dir {
            return state.with_prop("type", "single");
        }
        state
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        open(ctx, player, state, pos);
        InteractionResult::Success
    }
    /// vanilla ChestBlock.tick → ChestBlockEntity.recheckOpen
    fn tick(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        crate::block_entity::chest::recheck_openers(ctx, pos);
    }
    /// vanilla BaseEntityBlock.triggerEvent → ChestBlockEntity.triggerEvent (lid: event 1)
    fn trigger_event(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, b0: i32, _b1: i32) -> bool {
        b0 == 1 && ctx.level.block_entity(pos).is_some_and(|be| be.logic_as::<ChestBlockEntity>().is_some())
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        // vanilla Containers.updateNeighboursAfterDestroy
        ctx.update_neighbour_for_output_signal(pos, state.block());
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    /// vanilla getRedstoneSignalFromContainer(getContainer(..., false))
    fn analog_output_signal(&self, state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        let Some((first, second)) = combine(ctx, state, pos, false) else { return 0 };
        let mut total = 0.0f32;
        let mut size = 0usize;
        for p in [Some(first), second].into_iter().flatten() {
            let Some(items) = ctx.level.block_entity(p).and_then(|be| be.logic.container_ref()) else { continue };
            size += items.len();
            for s in items {
                if !s.is_empty() {
                    total += s.count as f32 / s.max_stack_size().min(99) as f32;
                }
            }
        }
        if size == 0 {
            return 0;
        }
        let alpha = total / size as f32;
        // vanilla Mth.lerpDiscrete(alpha, 0, 15)
        crate::physics::floor((alpha * 14.0) as f64) + if alpha > 0.0 { 1 } else { 0 }
    }
}
