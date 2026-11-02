//! vanilla `BasePressurePlateBlock`, `PressurePlateBlock` (sensitivity EVERYTHING / MOBS) and
//! `WeightedPressurePlateBlock` (`maxWeight`), data from the jar's `BlockSetType`s.
//!
//! OWNERSHIP: agent B. Entities are counted from the entity store and the player list; the
//! entity whose movement triggered `entityInside` is outside the store during its tick and is
//! passed in explicitly.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::props;
use crate::block::shapes::{is_face_sturdy_center, is_face_sturdy_rigid};
use crate::block::{BlockBehaviour, EntityRef, PosExt, flags};
use crate::game::ctx::{Ctx, sound_source};
use crate::physics::Aabb;

pub struct Plate;
pub static PLATE: Plate = Plate;

/// (MOBS sensitivity, max weight (0 = not weighted), click on, click off) from the jar.
fn plate_type(b: Block) -> (bool, i32, &'static str, &'static str) {
    crate::block::vanilla::PLATES.iter().find(|e| e.0 == b.0).map(|e| (e.1, e.2 as i32, e.3, e.4)).unwrap_or((
        false,
        0,
        "minecraft:block.wooden_pressure_plate.click_on",
        "minecraft:block.wooden_pressure_plate.click_off",
    ))
}

fn weighted(b: Block) -> bool {
    plate_type(b).1 > 0
}

/// vanilla `getSignalForState`
fn signal_for_state(s: BlockState) -> i32 {
    if weighted(s.block()) {
        props::POWER.int(s)
    } else if props::POWERED.bool(s) {
        15
    } else {
        0
    }
}

/// vanilla `setSignalForState`
fn set_signal_for_state(s: BlockState, signal: i32) -> BlockState {
    if weighted(s.block()) { props::POWER.with_int(s, signal) } else { props::POWERED.with_bool(s, signal > 0) }
}

/// vanilla `getPressedTime`: 20, weighted plates 10
fn pressed_time(b: Block) -> i32 {
    if weighted(b) { 10 } else { 20 }
}

/// vanilla `TOUCH_AABB.move(pos)` (`Block.column(14, 0, 4)`)
fn touch_aabb(pos: BlockPos) -> Aabb {
    Aabb::new(pos.x as f64 + 0.0625, pos.y as f64, pos.z as f64 + 0.0625, pos.x as f64 + 0.9375, pos.y as f64 + 0.25, pos.z as f64 + 0.9375)
}

/// Whether an entity type is a `LivingEntity` (living types carry attributes in mc-data).
pub fn is_living_kind(k: mc_data::EntityKind) -> bool {
    !k.properties().attributes.is_empty()
}

/// vanilla `BasePressurePlateBlock.getEntityCount(level, box, class)` with
/// `NO_SPECTATORS.and(!isIgnoringBlockTriggers)`.
pub fn entity_count(ctx: &Ctx, bb: &Aabb, living_only: bool, extra: Option<&crate::entity::EntityBase>) -> i32 {
    let mut n = 0;
    for p in ctx.players.iter() {
        if p.level == ctx.li && !p.removed && !p.is_spectator() && p.bounding_box().intersects(bb) {
            n += 1;
        }
    }
    ctx.level.entities.query(bb, |_, e| {
        if e.base.removed.is_none() && (!living_only || is_living_kind(e.base.kind)) && e.base.bb().intersects(bb) {
            n += 1;
        }
        true
    });
    if let Some(e) = extra
        && e.removed.is_none()
        && (!living_only || is_living_kind(e.kind))
        && e.bb().intersects(bb)
    {
        n += 1;
    }
    n
}

/// vanilla `getSignalStrength`
fn signal_strength(ctx: &Ctx, pos: BlockPos, b: Block, extra: Option<&crate::entity::EntityBase>) -> i32 {
    let (mobs, max_weight, _, _) = plate_type(b);
    let bb = touch_aabb(pos);
    if max_weight > 0 {
        // WeightedPressurePlateBlock
        let count = entity_count(ctx, &bb, false, extra).min(max_weight);
        if count > 0 {
            let percent = count.min(max_weight) as f32 / max_weight as f32;
            return mth_ceil(percent * 15.0);
        }
        return 0;
    }
    if entity_count(ctx, &bb, mobs, extra) > 0 { 15 } else { 0 }
}

/// vanilla `Mth.ceil(float)`
fn mth_ceil(v: f32) -> i32 {
    let i = v as i32;
    if v > i as f32 { i + 1 } else { i }
}

/// vanilla `BasePressurePlateBlock.updateNeighbours`
fn update_neighbours(ctx: &mut Ctx, pos: BlockPos, b: Block) {
    ctx.update_neighbors_at(pos, b);
    ctx.update_neighbors_at(pos.below(), b);
}

/// vanilla `BasePressurePlateBlock.checkPressed`
fn check_pressed(ctx: &mut Ctx, pos: BlockPos, state: BlockState, old_signal: i32, extra: Option<&crate::entity::EntityBase>) {
    let b = state.block();
    let signal = signal_strength(ctx, pos, b, extra);
    let was = old_signal > 0;
    let is = signal > 0;
    if old_signal != signal {
        let new = set_signal_for_state(state, signal);
        ctx.set_block(pos, new, flags::UPDATE_CLIENTS);
        update_neighbours(ctx, pos, b);
    }
    let (_, _, on, off) = plate_type(b);
    if !is && was {
        ctx.play_block_sound(None, pos, off, sound_source::BLOCKS, 1.0, 1.0);
        ctx.game_event(crate::block::game_event::BLOCK_DEACTIVATE, pos, None);
    } else if is && !was {
        ctx.play_block_sound(None, pos, on, sound_source::BLOCKS, 1.0, 1.0);
        ctx.game_event(crate::block::game_event::BLOCK_ACTIVATE, pos, None);
    }
    if is {
        ctx.schedule_tick(pos, b, pressed_time(b));
    }
}

impl BlockBehaviour for Plate {
    fn class_name(&self) -> &'static str {
        "BasePressurePlateBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &crate::block::PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        // vanilla: canSupportRigidBlock(below) || canSupportCenter(below, UP)
        let below = pos.below();
        let s = ctx.block_state(below);
        is_face_sturdy_rigid(s, below, Direction::Up) || is_face_sturdy_center(s, below, Direction::Up)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if dir == Direction::Down && !self.can_survive(state, ctx, pos) { BlockState::AIR } else { state }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let signal = signal_for_state(state);
        if signal > 0 {
            check_pressed(ctx, pos, state, signal, None);
        }
    }
    fn entity_inside(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: EntityRef<'_>) {
        let signal = signal_for_state(state);
        if signal != 0 {
            return;
        }
        match entity {
            EntityRef::Entity(e) => {
                let e: &crate::entity::EntityBase = e;
                check_pressed(ctx, pos, state, signal, Some(e));
            }
            EntityRef::Player(_) => check_pressed(ctx, pos, state, signal, None),
        }
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston && signal_for_state(state) > 0 {
            update_neighbours(ctx, pos, state.block());
        }
    }
    fn direct_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if dir == Direction::Up { signal_for_state(state) } else { 0 }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        signal_for_state(state)
    }
}
