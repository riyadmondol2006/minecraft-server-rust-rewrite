//! vanilla `ButtonBlock` (press duration and sounds from `BlockSetType`, arrow activation for
//! wooden buttons) and the shared `FaceAttachedHorizontalDirectionalBlock` rules.
//!
//! OWNERSHIP: agent B.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::behaviours::lever::{can_attach, connected_direction};
use crate::block::props;
use crate::block::shapes::DirExt;
use crate::block::{BlockBehaviour, BlockHit, EntityRef, InteractionResult, PlaceContext};
use crate::game::ctx::{Ctx, sound_source};

pub struct Button;
pub static BUTTON: Button = Button;

/// (ticksToStayPressed, arrows, click on, click off) of a button block (from the jar).
fn button_type(b: Block) -> (i32, bool, &'static str, &'static str) {
    crate::block::vanilla::BUTTONS
        .iter()
        .find(|e| e.0 == b.0)
        .map(|e| (e.1 as i32, e.2, e.3, e.4))
        .unwrap_or((20, false, "minecraft:block.stone_button.click_on", "minecraft:block.stone_button.click_off"))
}

/// vanilla `FaceAttachedHorizontalDirectionalBlock.getStateForPlacement`
pub fn face_attached_state_for_placement(ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
    let pos = place.clicked_pos();
    for d in place.nearest_looking_directions() {
        let s = if d.axis() == crate::physics::Axis::Y {
            let face = if d == Direction::Up { "ceiling" } else { "floor" };
            props::FACING.with_dir(props::FACE.with_str(b.default_state(), face), place.horizontal_direction())
        } else {
            props::FACING.with_dir(props::FACE.with_str(b.default_state(), "wall"), d.opposite())
        };
        if can_attach(ctx, pos, connected_direction(s).opposite()) {
            return Some(s);
        }
    }
    None
}

/// vanilla `ButtonBlock.updateNeighbours`
fn update_neighbours(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let front = connected_direction(state).opposite();
    let up = if front.is_horizontal() { Direction::Up } else { props::FACING.dir(state).unwrap_or(Direction::North) };
    let o = crate::block::neighbor::initial_orientation(ctx, Some(front), Some(up));
    let b = state.block();
    ctx.update_neighbors_at_except_from_facing(pos, b, None, o);
    ctx.update_neighbors_at_except_from_facing(pos.relative(front), b, None, o);
}

/// vanilla `ButtonBlock.playSound` (`level.playSound(player?, pos, sound, BLOCKS)`: volume 1,
/// pitch 1; the presser hears it client-side)
fn play_sound(ctx: &mut Ctx, player: Option<usize>, pos: BlockPos, b: Block, pressed: bool) {
    let (_, _, on, off) = button_type(b);
    ctx.play_block_sound(if pressed { player } else { None }, pos, if pressed { on } else { off }, sound_source::BLOCKS, 1.0, 1.0);
}

/// vanilla `ButtonBlock.press`
pub fn press(ctx: &mut Ctx, state: BlockState, pos: BlockPos, player: Option<usize>) {
    ctx.set_block_and_update(pos, props::POWERED.with_bool(state, true));
    update_neighbours(ctx, state, pos);
    let (ticks, _, _, _) = button_type(state.block());
    ctx.schedule_tick(pos, state.block(), ticks);
    play_sound(ctx, player, pos, state.block(), true);
    ctx.game_event(crate::block::game_event::BLOCK_ACTIVATE, pos, player.map(crate::block::game_event::EventSource::Player));
}

/// vanilla `ButtonBlock.checkPressed` (arrows inside the button's outline box; `extra` = the
/// arrow currently being moved, which is outside the entity store during its tick)
fn check_pressed(ctx: &mut Ctx, state: BlockState, pos: BlockPos, extra: bool) {
    let b = state.block();
    let (ticks, arrows, _, _) = button_type(b);
    let should = arrows && (extra || arrow_inside(ctx, state, pos));
    let was = props::POWERED.bool(state);
    if should != was {
        ctx.set_block_and_update(pos, props::POWERED.with_bool(state, should));
        update_neighbours(ctx, state, pos);
        play_sound(ctx, None, pos, b, should);
        let ev = if should { crate::block::game_event::BLOCK_ACTIVATE } else { crate::block::game_event::BLOCK_DEACTIVATE };
        ctx.game_event(ev, pos, None);
    }
    if should {
        ctx.schedule_tick(pos, b, ticks);
    }
}

/// `level.getEntitiesOfClass(AbstractArrow.class, state.getShape(level, pos).bounds().move(pos))`
fn arrow_inside(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let Some(bb) = crate::block::shapes::outline_shape(state, pos).bounds() else { return false };
    let kinds = ["minecraft:arrow", "minecraft:spectral_arrow", "minecraft:trident"].map(crate::entity::types::kind);
    let mut found = false;
    ctx.level.entities.query(&bb, |_, e| {
        if e.base.removed.is_none() && kinds.contains(&e.base.kind) && e.base.bb().intersects(&bb) {
            found = true;
            return false;
        }
        true
    });
    found
}

impl BlockBehaviour for Button {
    fn class_name(&self) -> &'static str {
        "ButtonBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        face_attached_state_for_placement(ctx, place, b)
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        can_attach(ctx, pos, connected_direction(state).opposite())
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if connected_direction(state).opposite() == dir && !self.can_survive(state, ctx, pos) { BlockState::AIR } else { state }
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        if props::POWERED.bool(state) {
            return InteractionResult::Consume;
        }
        press(ctx, state, pos, Some(player));
        InteractionResult::Success
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, moved_by_piston: bool) {
        if !moved_by_piston && props::POWERED.bool(state) {
            update_neighbours(ctx, state, pos);
        }
    }
    fn direct_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if props::POWERED.bool(state) && connected_direction(state) == dir { 15 } else { 0 }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        if props::POWERED.bool(state) { 15 } else { 0 }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::POWERED.bool(state) {
            check_pressed(ctx, state, pos, false);
        }
    }
    fn entity_inside(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: EntityRef<'_>) {
        let (_, arrows, _, _) = button_type(state.block());
        if !arrows || props::POWERED.bool(state) {
            return;
        }
        let extra = match entity {
            EntityRef::Entity(e) => {
                let kinds = ["minecraft:arrow", "minecraft:spectral_arrow", "minecraft:trident"].map(crate::entity::types::kind);
                kinds.contains(&e.kind)
                    && crate::block::shapes::outline_shape(state, pos).bounds().is_some_and(|bb| e.bb().intersects(&bb))
            }
            EntityRef::Player(_) => false,
        };
        check_pressed(ctx, state, pos, extra);
    }
}
