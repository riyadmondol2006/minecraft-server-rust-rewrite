//! Small redstone components: vanilla `RedstoneLampBlock`, `PoweredBlock` (redstone block),
//! `TargetBlock`, `CopperBulbBlock`, `NoteBlock`, `LightningRodBlock`.
//!
//! OWNERSHIP: agent B.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::block::ids as B;
use crate::block::props;
use crate::block::{BlockBehaviour, BlockHit, InteractionResult, Orientation, PlaceContext, PosExt, flags};
use crate::game::ctx::{Ctx, sound_source};

/// vanilla `SoundSource.RECORDS` ordinal
const SOUND_SOURCE_RECORDS: i32 = 2;

/// vanilla `ItemStack.is(TagKey<Item>)` from the synced tag data (rarely used here).
pub fn item_in_tag(ctx: &Ctx, item: i32, tag: &str) -> bool {
    let tag = tag.trim_start_matches('#');
    ctx.data()
        .tags_packet
        .registries
        .iter()
        .filter(|r| r.registry == "minecraft:item")
        .any(|r| r.tags.iter().any(|t| t.name == tag && t.entries.contains(&item)))
}

// ---- redstone lamp -----------------------------------------------------------------------------

pub struct Lamp;
pub static LAMP: Lamp = Lamp;

impl BlockBehaviour for Lamp {
    fn class_name(&self) -> &'static str {
        "RedstoneLampBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(props::LIT.with_bool(block.default_state(), ctx.has_neighbor_signal(place.clicked_pos())))
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        let lit = props::LIT.bool(state);
        if lit != ctx.has_neighbor_signal(pos) {
            if lit {
                ctx.schedule_tick(pos, state.block(), 4);
            } else {
                ctx.set_block(pos, props::LIT.with_bool(state, true), flags::UPDATE_CLIENTS);
            }
        }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::LIT.bool(state) && !ctx.has_neighbor_signal(pos) {
            ctx.set_block(pos, props::LIT.with_bool(state, false), flags::UPDATE_CLIENTS);
        }
    }
}

// ---- redstone block ------------------------------------------------------------------------------

pub struct Powered;
pub static POWERED_BLOCK: Powered = Powered;

impl BlockBehaviour for Powered {
    fn class_name(&self) -> &'static str {
        "PoweredBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn own_signal(&self, _state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        15
    }
}

// ---- target ----------------------------------------------------------------------------------------

pub struct Target;
pub static TARGET: Target = Target;

/// vanilla `TargetBlock.getRedstoneStrength` (hit location relative to the face centre)
pub fn target_strength(face: Direction, hit: Vec3) -> i32 {
    use crate::block::shapes::DirExt;
    let frac = |v: f64| v - v.floor();
    let dx = (frac(hit.x) - 0.5).abs();
    let dy = (frac(hit.y) - 0.5).abs();
    let dz = (frac(hit.z) - 0.5).abs();
    let d = match face.axis() {
        crate::physics::Axis::Y => dx.max(dz),
        crate::physics::Axis::Z => dx.max(dy),
        crate::physics::Axis::X => dy.max(dz),
    };
    let v = 15.0 * ((0.5 - d) / 0.5).clamp(0.0, 1.0);
    let c = v as i32;
    let ceil = if v > c as f64 { c + 1 } else { c };
    ceil.max(1)
}

/// vanilla `TargetBlock.onProjectileHit` → `updateRedstoneOutput` (agent A's projectiles call
/// this; `arrow` = the projectile is an `AbstractArrow`). Returns the output strength.
pub fn target_hit(ctx: &mut Ctx, pos: BlockPos, face: Direction, location: Vec3, arrow: bool) -> i32 {
    let state = ctx.block_state(pos);
    let strength = target_strength(face, location);
    let duration = if arrow { 20 } else { 8 };
    if !ctx.has_scheduled_tick(pos, state.block()) {
        ctx.set_block_and_update(pos, props::POWER.with_int(state, strength));
        ctx.schedule_tick(pos, state.block(), duration);
    }
    strength
}

impl BlockBehaviour for Target {
    fn class_name(&self) -> &'static str {
        "TargetBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        if props::POWER.int(state) != 0 {
            ctx.set_block_and_update(pos, props::POWER.with_int(state, 0));
        }
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        props::POWER.int(state)
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if state.block() != old.block() && props::POWER.int(state) > 0 && !ctx.has_scheduled_tick(pos, state.block()) {
            ctx.set_block(pos, props::POWER.with_int(state, 0), flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE);
        }
    }
}

// ---- copper bulb -------------------------------------------------------------------------------------

pub struct CopperBulb;
pub static COPPER_BULB: CopperBulb = CopperBulb;

/// vanilla `CopperBulbBlock.checkAndFlip`
fn check_and_flip(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let signal = ctx.has_neighbor_signal(pos);
    if signal == props::POWERED.bool(state) {
        return;
    }
    let mut new = state;
    if !props::POWERED.bool(state) {
        new = props::LIT.with_bool(new, !props::LIT.bool(new));
        let snd = if props::LIT.bool(new) { "minecraft:block.copper_bulb.turn_on" } else { "minecraft:block.copper_bulb.turn_off" };
        ctx.play_block_sound(None, pos, snd, sound_source::BLOCKS, 1.0, 1.0);
    }
    ctx.set_block_and_update(pos, props::POWERED.with_bool(new, signal));
}

impl BlockBehaviour for CopperBulb {
    fn class_name(&self) -> &'static str {
        "CopperBulbBlock"
    }
    fn state_for_placement(&self, _ctx: &Ctx, _place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(block.default_state())
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() != state.block() {
            check_and_flip(ctx, state, pos);
        }
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        check_and_flip(ctx, state, pos);
    }
    fn has_analog_output_signal(&self, _state: BlockState) -> bool {
        true
    }
    fn analog_output_signal(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos, _dir: Direction) -> i32 {
        if props::LIT.bool(ctx.block_state(pos)) { 15 } else { 0 }
    }
}

// ---- note block ----------------------------------------------------------------------------------------

pub struct Note;
pub static NOTE_BLOCK: Note = Note;

/// vanilla `NoteBlockInstrument` → (sound event, type: 0 BASE_BLOCK, 1 MOB_HEAD, 2 CUSTOM)
fn instrument(name: &str) -> (&'static str, u8) {
    match name {
        "harp" => ("minecraft:block.note_block.harp", 0),
        "basedrum" => ("minecraft:block.note_block.basedrum", 0),
        "snare" => ("minecraft:block.note_block.snare", 0),
        "hat" => ("minecraft:block.note_block.hat", 0),
        "bass" => ("minecraft:block.note_block.bass", 0),
        "flute" => ("minecraft:block.note_block.flute", 0),
        "bell" => ("minecraft:block.note_block.bell", 0),
        "guitar" => ("minecraft:block.note_block.guitar", 0),
        "chime" => ("minecraft:block.note_block.chime", 0),
        "xylophone" => ("minecraft:block.note_block.xylophone", 0),
        "iron_xylophone" => ("minecraft:block.note_block.iron_xylophone", 0),
        "cow_bell" => ("minecraft:block.note_block.cow_bell", 0),
        "didgeridoo" => ("minecraft:block.note_block.didgeridoo", 0),
        "bit" => ("minecraft:block.note_block.bit", 0),
        "banjo" => ("minecraft:block.note_block.banjo", 0),
        "pling" => ("minecraft:block.note_block.pling", 0),
        "trumpet" => ("minecraft:block.note_block.trumpet", 0),
        "trumpet_exposed" => ("minecraft:block.note_block.trumpet_exposed", 0),
        "trumpet_oxidized" => ("minecraft:block.note_block.trumpet_oxidized", 0),
        "trumpet_weathered" => ("minecraft:block.note_block.trumpet_weathered", 0),
        "zombie" => ("minecraft:block.note_block.imitate.zombie", 1),
        "skeleton" => ("minecraft:block.note_block.imitate.skeleton", 1),
        "creeper" => ("minecraft:block.note_block.imitate.creeper", 1),
        "dragon" => ("minecraft:block.note_block.imitate.ender_dragon", 1),
        "wither_skeleton" => ("minecraft:block.note_block.imitate.wither_skeleton", 1),
        "piglin" => ("minecraft:block.note_block.imitate.piglin", 1),
        "custom_head" => ("minecraft:ui.button.click", 2),
        _ => ("minecraft:block.note_block.harp", 0),
    }
}

/// `BlockState.instrument()` (mc-data per-state instrument)
fn state_instrument(s: BlockState) -> &'static str {
    s.physical().instrument
}

/// vanilla `NoteBlock.setInstrument`
fn set_instrument(ctx: &Ctx, pos: BlockPos, state: BlockState) -> BlockState {
    let above = state_instrument(ctx.block_state(pos.above()));
    if instrument(above).1 != 0 {
        return props::INSTRUMENT.with_str(state, above);
    }
    let below = state_instrument(ctx.block_state(pos.below()));
    let v = if instrument(below).1 != 0 { "harp" } else { below };
    props::INSTRUMENT.with_str(state, v)
}

/// vanilla `NoteBlock.playNote`
fn play_note(ctx: &mut Ctx, source: Option<usize>, state: BlockState, pos: BlockPos) {
    let inst = props::INSTRUMENT.str(state).unwrap_or("harp");
    if instrument(inst).1 != 0 || ctx.block_state(pos.above()).is_air() {
        ctx.block_event(pos, B::NOTE_BLOCK, 0, 0);
        ctx.game_event(crate::block::game_event::NOTE_BLOCK_PLAY, pos, source.map(crate::block::game_event::EventSource::Player));
    }
}

impl BlockBehaviour for Note {
    fn class_name(&self) -> &'static str {
        "NoteBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        Some(set_instrument(ctx, place.clicked_pos(), block.default_state()))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if matches!(dir, Direction::Up | Direction::Down) { set_instrument(ctx, pos, state) } else { state }
    }
    fn neighbor_changed(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        let signal = ctx.has_neighbor_signal(pos);
        if signal != props::POWERED.bool(state) {
            if signal {
                play_note(ctx, None, state, pos);
            }
            ctx.set_block_and_update(pos, props::POWERED.with_bool(state, signal));
        }
    }
    fn use_item_on(
        &self,
        item: &crate::item::ItemStack,
        _state: BlockState,
        ctx: &mut Ctx,
        _pos: BlockPos,
        _player: usize,
        _main: bool,
        hit: &BlockHit,
    ) -> InteractionResult {
        if hit.face == Direction::Up && item_in_tag(ctx, item.item, "minecraft:note_block_top_instruments") {
            return InteractionResult::Pass;
        }
        InteractionResult::TryEmptyHandInteraction
    }
    fn use_without_item(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let note = props::NOTE.int(state);
        let next = props::NOTE.with_int(state, if note >= 24 { 0 } else { note + 1 });
        ctx.set_block_and_update(pos, next);
        play_note(ctx, Some(player), next, pos);
        InteractionResult::Success
    }
    fn attack(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize) {
        play_note(ctx, Some(player), state, pos);
    }
    fn trigger_event(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _b0: i32, _b1: i32) -> bool {
        let inst = props::INSTRUMENT.str(state).unwrap_or("harp");
        let (sound, ty) = instrument(inst);
        let pitch = if ty == 0 { 2f64.powf((props::NOTE.int(state) - 12) as f64 / 12.0) as f32 } else { 1.0 };
        if ty == 2 {
            // custom head: SkullBlockEntity.getNoteBlockSound (direct sound event) is not
            // supported by mcrs's Sound packet yet — vanilla plays nothing without one either
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: note block custom head sounds"));
            return false;
        }
        // vanilla playSeededSound(..., RECORDS, 3.0, pitch, level.getRandom().nextLong())
        let seed = ctx.level.random.next_long();
        play_seeded(
            ctx,
            Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5),
            sound,
            SOUND_SOURCE_RECORDS,
            3.0,
            pitch,
            seed,
        );
        true
    }
}

/// vanilla `Level.playSeededSound(null, x, y, z, sound, source, volume, pitch, seed)` with an
/// explicit seed (variable-range event: 16 × volume above 1).
pub fn play_seeded(ctx: &Ctx, pos: Vec3, sound: &str, source: i32, volume: f32, pitch: f32, seed: i64) {
    let Some(id) = mc_data::registries::SOUND_EVENT.id_of(sound) else { return };
    let range = if volume > 1.0 { 16.0 * volume } else { 16.0 } as f64;
    let pkt = mc_protocol::packets::play::Sound {
        sound: id as i32 + 1,
        source,
        x: (pos.x * 8.0) as i32,
        y: (pos.y * 8.0) as i32,
        z: (pos.z * 8.0) as i32,
        volume,
        pitch,
        seed,
    };
    ctx.broadcast_near(None, pos, range, &pkt);
}

// ---- lightning rod -----------------------------------------------------------------------------------------

pub struct LightningRod;
pub static LIGHTNING_ROD: LightningRod = LightningRod;

/// vanilla `LevelEvent.PARTICLES_ELECTRIC_SPARK`
const LEVEL_EVENT_ELECTRIC_SPARK: i32 = 3002;

fn rod_update_neighbours(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    let front = props::FACING.dir(state).unwrap_or(Direction::Up).opposite();
    let o = crate::block::neighbor::initial_orientation(ctx, Some(front), None);
    ctx.update_neighbors_at_except_from_facing(pos.relative(front), state.block(), None, o);
}

/// vanilla `LightningRodBlock.onLightningStrike` (called by agent A's lightning bolt).
pub fn on_lightning_strike(ctx: &mut Ctx, state: BlockState, pos: BlockPos) {
    use crate::block::shapes::DirExt;
    ctx.set_block_and_update(pos, props::POWERED.with_bool(state, true));
    rod_update_neighbours(ctx, state, pos);
    ctx.schedule_tick(pos, state.block(), 8);
    let axis = match props::FACING.dir(state).unwrap_or(Direction::Up).axis() {
        crate::physics::Axis::X => 0,
        crate::physics::Axis::Y => 1,
        crate::physics::Axis::Z => 2,
    };
    ctx.level_event(None, LEVEL_EVENT_ELECTRIC_SPARK, pos, axis);
}

impl BlockBehaviour for LightningRod {
    fn class_name(&self) -> &'static str {
        "LightningRodBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
        let water = ctx.fluid_state(place.clicked_pos()).is_source_of(crate::fluid::FluidKind::Water);
        Some(props::WATERLOGGED.with_bool(props::FACING.with_dir(block.default_state(), place.clicked_face()), water))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        crate::block::behaviours::tick_water_if_waterlogged(ctx, state, pos);
        state
    }
    fn own_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos) -> i32 {
        if props::POWERED.bool(state) { 15 } else { 0 }
    }
    fn direct_signal(&self, state: BlockState, _ctx: &Ctx, _pos: BlockPos, dir: Direction) -> i32 {
        if props::POWERED.bool(state) && props::FACING.dir(state) == Some(dir) { 15 } else { 0 }
    }
    fn tick(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        ctx.set_block_and_update(pos, props::POWERED.with_bool(state, false));
        rod_update_neighbours(ctx, state, pos);
    }
    fn affect_neighbors_after_removal(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _moved: bool) {
        if props::POWERED.bool(state) {
            rod_update_neighbours(ctx, state, pos);
        }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if state.block() != old.block() && props::POWERED.bool(state) && !ctx.has_scheduled_tick(pos, state.block()) {
            ctx.schedule_tick(pos, state.block(), 8);
        }
    }
    fn is_signal_source(&self, _state: BlockState) -> bool {
        true
    }
}
