//! Block entities (vanilla `BlockEntity`, `BlockEntityType`, `EntityBlock.newBlockEntity`).
//!
//! OWNERSHIP: agent B (containers' item logic is shared with agent C through
//! [`BlockEntityLogic::container`]).
//!
//! Storage: per loaded chunk (`LoadedChunk::block_entities`, keyed by position). Persistence:
//! the chunk's `block_entities` list; every key a type does not model is kept in
//! [`BlockEntity::raw`] and written back (unknown types are kept entirely). Client sync: the
//! chunk packet carries `update_tag()`; changes are sent as `ClientboundBlockEntityDataPacket`
//! (with the block change batch, or explicitly via [`send_update`]).

pub mod chest;
pub mod comparator;
pub mod hopper;
pub mod piston;
pub mod sign;

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::packets::play::{BlockEntityData, BlockEntityInfo};
use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// Per-type behaviour and state (vanilla `BlockEntity` subclass).
#[allow(unused_variables)]
pub trait BlockEntityLogic: Send + Sync + 'static {
    /// vanilla loadAdditional
    fn load(&mut self, nbt: &Compound) {}
    /// vanilla saveAdditional (keys written here overwrite the preserved raw compound)
    fn save(&self, out: &mut Compound) {}
    /// Keys `save` owns (removed from `raw` when they become absent, e.g. an emptied chest).
    fn owned_keys(&self) -> &'static [&'static str] {
        &[]
    }
    /// vanilla getUpdateTag for chunk packets / BlockEntityData (`None` = empty tag).
    fn update_tag(&self, be_raw: &Compound) -> Option<Compound> {
        None
    }
    /// vanilla getUpdatePacket != null
    fn sends_update_packet(&self) -> bool {
        false
    }
    /// Ticking block entity (vanilla `getTicker`).
    fn ticks(&self, state: BlockState) -> bool {
        false
    }
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {}
    /// Item storage if this is a `Container` (chests, furnaces, ...).
    fn container(&mut self) -> Option<&mut Vec<ItemStack>> {
        None
    }
    fn container_ref(&self) -> Option<&Vec<ItemStack>> {
        None
    }
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// A block entity of a type mcrs does not model: data kept verbatim, never ticked.
#[derive(Default)]
pub struct GenericBlockEntity {
    /// Types whose vanilla update tag is their saved data (sent to clients from `raw`).
    sends_data: bool,
}

impl BlockEntityLogic for GenericBlockEntity {
    fn update_tag(&self, raw: &Compound) -> Option<Compound> {
        self.sends_data.then(|| raw.clone()).filter(|c| !c.is_empty())
    }
    fn sends_update_packet(&self) -> bool {
        self.sends_data
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

pub struct BlockEntity {
    /// Creation order (vanilla registers a block entity's ticker when it is created or loaded;
    /// tickers run in registration order).
    pub seq: u64,
    /// `minecraft:block_entity_type` registry id
    pub kind: i32,
    pub pos: BlockPos,
    pub state: BlockState,
    /// Saved data without `id/x/y/z` (unknown keys preserved).
    pub raw: Compound,
    pub logic: Box<dyn BlockEntityLogic>,
}

impl BlockEntity {
    pub fn type_name(&self) -> &'static str {
        mc_data::registries::BLOCK_ENTITY_TYPE.name_of(self.kind as u32).unwrap_or("?")
    }
    pub fn logic_as<T: 'static>(&self) -> Option<&T> {
        self.logic.as_any().downcast_ref::<T>()
    }
    pub fn logic_as_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.logic.as_any_mut().downcast_mut::<T>()
    }
    /// vanilla saveWithoutMetadata (raw + typed keys)
    pub fn save_without_metadata(&self) -> Compound {
        let mut c = self.raw.clone();
        for k in self.logic.owned_keys() {
            c.shift_remove(*k);
        }
        self.logic.save(&mut c);
        c
    }
    /// vanilla saveWithFullMetadata (`id`, `x`, `y`, `z` + data) for chunk storage.
    pub fn save_full(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(self.type_name().into()));
        c.insert("x".into(), Tag::Int(self.pos.x));
        c.insert("y".into(), Tag::Int(self.pos.y));
        c.insert("z".into(), Tag::Int(self.pos.z));
        for (k, v) in self.save_without_metadata() {
            c.insert(k, v);
        }
        c
    }
    /// vanilla getUpdateTag
    pub fn update_tag(&self) -> Option<Compound> {
        let raw = self.save_without_metadata();
        self.logic.update_tag(&raw)
    }
    /// Chunk packet entry (vanilla `BlockEntityInfo.create`).
    pub fn chunk_info(&self) -> BlockEntityInfo {
        BlockEntityInfo {
            packed_xz: (((self.pos.x & 15) << 4) | (self.pos.z & 15)) as u8,
            y: self.pos.y as i16,
            kind: self.kind,
            tag: self.update_tag().map(Tag::Compound),
        }
    }
}

/// Logic for a block entity type name (implemented types) or generic preservation.
fn logic_for(type_name: &str) -> Box<dyn BlockEntityLogic> {
    // agent C hook: furnaces, brewing stand, beacon, barrel/shulker/hopper/dispenser/dropper,
    // crafter, lectern (crate::menu::container::logic_for)
    if let Some(l) = crate::menu::container::logic_for(type_name) {
        return l;
    }
    match type_name {
        "minecraft:chest" | "minecraft:trapped_chest" => Box::new(chest::ChestBlockEntity::default()),
        "minecraft:sign" | "minecraft:hanging_sign" => Box::new(sign::SignBlockEntity::default()),
        "minecraft:comparator" => Box::new(comparator::ComparatorBlockEntity::default()),
        "minecraft:piston" => Box::new(piston::PistonMovingBlockEntity::default()),
        "minecraft:banner" | "minecraft:skull" | "minecraft:decorated_pot" | "minecraft:beacon" | "minecraft:jigsaw" => {
            Box::new(GenericBlockEntity { sends_data: true })
        }
        _ => Box::new(GenericBlockEntity::default()),
    }
}

/// vanilla `BlockEntity.loadStatic` (type from `id`; unknown types are skipped like vanilla).
pub fn load(nbt: &Compound, pos: BlockPos, state: BlockState) -> Option<BlockEntity> {
    let id = mc_registry::qualified(nbt.get("id")?.as_str()?);
    let Some(kind) = mc_data::registries::BLOCK_ENTITY_TYPE.id_of(&id) else {
        tracing::error!("Skipping block entity with invalid type: {id}");
        return None;
    };
    let mut raw = nbt.clone();
    for k in ["id", "x", "y", "z", "keepPacked"] {
        raw.shift_remove(k);
    }
    let mut logic = logic_for(&id);
    logic.load(&raw);
    Some(BlockEntity { seq: next_seq(), kind: kind as i32, pos, state, raw, logic })
}

/// Global block-entity creation counter (see [`BlockEntity::seq`]).
fn next_seq() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// vanilla `EntityBlock.newBlockEntity` for the state's block entity type (`None` for
/// `MovingPistonBlock`, whose block entity is installed explicitly by the piston code).
pub fn create_for_state(state: BlockState, pos: BlockPos) -> Option<BlockEntity> {
    if state.block() == crate::block::ids::MOVING_PISTON {
        return None;
    }
    let name = state.physical().block_entity_type?;
    let kind = mc_data::registries::BLOCK_ENTITY_TYPE.id_of(name)? as i32;
    Some(BlockEntity { seq: next_seq(), kind, pos, state, raw: Compound::new(), logic: logic_for(name) })
}

/// A block entity of `type_name` with the given logic (vanilla `new XBlockEntity(...)` +
/// `level.setBlockEntity`).
pub fn new_block_entity(type_name: &str, pos: BlockPos, state: BlockState, logic: Box<dyn BlockEntityLogic>) -> Option<BlockEntity> {
    let kind = mc_data::registries::BLOCK_ENTITY_TYPE.id_of(type_name)? as i32;
    Some(BlockEntity { seq: next_seq(), kind, pos, state, raw: Compound::new(), logic })
}

/// vanilla `BlockEntityType.isValid(state)`: the state's block uses this type.
fn valid_for(be: &BlockEntity, state: BlockState) -> bool {
    state.physical().block_entity_type.and_then(|n| mc_data::registries::BLOCK_ENTITY_TYPE.id_of(n)) == Some(be.kind as u32)
}

/// The block-entity part of `LevelChunk.setBlockState` for a state that has one.
pub fn ensure_for_state(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let valid = ctx.level.block_entity(pos).map(|be| valid_for(be, state));
    match valid {
        Some(true) => {
            if let Some(be) = ctx.level.block_entity_mut(pos) {
                be.state = state;
            }
        }
        Some(false) => {
            tracing::warn!("Found mismatched block entity @ {pos:?}: state = {state}");
            ctx.level.remove_block_entity(pos);
            if let Some(be) = create_for_state(state, pos) {
                ctx.level.set_block_entity(be);
            }
        }
        None => {
            if let Some(be) = create_for_state(state, pos) {
                ctx.level.set_block_entity(be);
            }
        }
    }
}

/// vanilla `BlockEntity.preRemoveSideEffects`: containers drop their contents; moving pistons
/// finish their move (`PistonMovingBlockEntity.finalTick`).
pub fn pre_remove_side_effects(ctx: &mut Ctx, pos: BlockPos, _old: BlockState) {
    let piston = ctx
        .level
        .block_entity(pos)
        .and_then(|be| be.logic_as::<piston::PistonMovingBlockEntity>())
        .copied();
    if let Some(p) = piston {
        crate::redstone::piston::pre_remove_final_tick(ctx, pos, &p);
        return;
    }
    // agent C hook: furnace experience pop; shulker boxes keep their contents (dropped as item)
    if crate::menu::container::pre_remove(ctx, pos) {
        return;
    }
    // Containers.dropContents → getItem → RandomizableContainer.unpackLootTable(null)
    crate::loot::world::unpack_container(ctx, pos, None);
    let items: Vec<ItemStack> = match ctx.level.block_entity_mut(pos).and_then(|be| be.logic.container()) {
        Some(c) => c.drain(..).filter(|s| !s.is_empty()).collect(),
        None => return,
    };
    for s in items {
        drop_item_stack(ctx, pos, s);
    }
}

/// vanilla `Containers.dropItemStack(level, x, y, z, stack)`
pub fn drop_item_stack(ctx: &mut Ctx, pos: BlockPos, mut stack: ItemStack) {
    let size = crate::entity::types::kind("minecraft:item").dimensions()[0] as f64;
    let spawn_range = 1.0 - size;
    let half = size / 2.0;
    let r = &mut ctx.level.random;
    let x = (pos.x as f64).floor() + r.next_double() * spawn_range + half;
    let y = (pos.y as f64).floor() + r.next_double() * spawn_range;
    let z = (pos.z as f64).floor() + r.next_double() * spawn_range + half;
    while !stack.is_empty() {
        let n = (ctx.level.random.next_int_bound(21) + 10).min(stack.count);
        let part = stack.split(n);
        let mut e = crate::entity::types::item::new_item_entity(ctx, mc_protocol::types::Vec3::new(x, y, z), part);
        let r = &mut ctx.level.random;
        // vanilla: nextTriangle(0, 0.11485000171139836) for x/z, nextTriangle(0.2, ...) for y
        let tri = |r: &mut mc_worldgen::random::LegacyRandom, mean: f64| mean + 0.11485000171139836 * (r.next_double() - r.next_double());
        e.base.delta = mc_protocol::types::Vec3::new(tri(r, 0.0), tri(r, 0.2), tri(r, 0.0));
        ctx.add_fresh_entity(e);
    }
}

/// vanilla `getUpdatePacket` for the block entity at `pos`.
pub fn update_packet(ctx: &Ctx, pos: BlockPos) -> Option<BlockEntityData> {
    let be = ctx.level.block_entity(pos)?;
    if !be.logic.sends_update_packet() {
        return None;
    }
    Some(BlockEntityData { pos, kind: be.kind, tag: be.update_tag().unwrap_or_default() })
}

/// Send the update packet of `pos` to every player that has its chunk (vanilla
/// `level.sendBlockUpdated(pos, state, state, 3)` after BE data changes).
pub fn send_update(ctx: &mut Ctx, pos: BlockPos) {
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    if let Some(p) = update_packet(ctx, pos) {
        ctx.send_to_chunk(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &p);
    }
}

/// vanilla `BlockEntity.loadWithComponents` from command NBT (`/setblock`, `/fill`): the tag
/// replaces the saved data (keys `id`/`x`/`y`/`z` ignored). Returns whether the saved form
/// changed (vanilla compares `saveWithoutMetadata` before and after).
pub fn load_with_components(ctx: &mut Ctx, pos: BlockPos, tag: &Compound) -> bool {
    let Some(be) = ctx.level.block_entity_mut(pos) else { return false };
    let before = be.save_without_metadata();
    let mut raw = tag.clone();
    for k in ["id", "x", "y", "z"] {
        raw.shift_remove(k);
    }
    be.logic.load(&raw);
    be.raw = raw;
    let changed = be.save_without_metadata() != before;
    if changed {
        ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    }
    changed
}

/// vanilla FallingBlockEntity landing: merge `TileEntityData` into the new block entity.
pub fn merge_falling_data(ctx: &mut Ctx, pos: BlockPos, data: &Compound) {
    let Some(be) = ctx.level.block_entity_mut(pos) else { return };
    let mut merged = be.save_without_metadata();
    for (k, v) in data {
        merged.insert(k.clone(), v.clone());
    }
    be.logic.load(&merged);
    be.raw = merged;
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
}

/// vanilla BlockState.CODEC (`{Name, Properties}`)
pub fn state_to_nbt(s: BlockState) -> Compound {
    let mut c = Compound::new();
    c.insert("Name".into(), Tag::String(s.block().name().into()));
    let props: Compound = s.properties().map(|(k, v)| (k.to_owned(), Tag::String(v.to_owned()))).collect();
    if !props.is_empty() {
        c.insert("Properties".into(), Tag::Compound(props));
    }
    c
}

pub fn state_from_nbt(c: &Compound) -> Option<BlockState> {
    let block = mc_data::Block::from_name(c.get("Name")?.as_str()?)?;
    let mut s = block.default_state();
    if let Some(Tag::Compound(p)) = c.get("Properties") {
        for (k, v) in p {
            if let Some(v) = v.as_str() {
                s = s.with(k, v).unwrap_or(s);
            }
        }
    }
    Some(s)
}

/// vanilla `ServerLevel.tickBlockEntities`: tickers in registration order (block entities
/// created during this phase tick from the next tick on, like vanilla's pending tickers), only
/// in block-ticking chunks (`shouldTickBlocksAt`).
pub fn tick_block_entities(ctx: &mut Ctx) {
    let mut order: Vec<(u64, BlockPos)> = Vec::new();
    for (cp, c) in ctx.level.chunks.iter() {
        if !ctx.level.is_block_ticking(*cp) {
            continue;
        }
        for be in c.block_entities.values() {
            if be.logic.ticks(be.state) {
                order.push((be.seq, be.pos));
            }
        }
    }
    order.sort_unstable_by_key(|e| e.0);
    for (_, pos) in order {
        let Some(mut be) = ctx.level.take_block_entity(pos) else { continue };
        let state = ctx.block_state(pos);
        if state.block() == be.state.block() && be.logic.ticks(state) {
            be.logic.tick(ctx, pos, state);
        }
        ctx.level.put_back_block_entity(be);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_block_entities_round_trip() {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:beehive".into()));
        c.insert("x".into(), Tag::Int(1));
        c.insert("y".into(), Tag::Int(64));
        c.insert("z".into(), Tag::Int(-3));
        c.insert("bees".into(), Tag::List(mc_nbt::List::Empty));
        c.insert("flower_pos".into(), Tag::IntArray(vec![1, 2, 3]));
        let state = BlockState::parse("minecraft:beehive").unwrap();
        let be = load(&c, BlockPos::new(1, 64, -3), state).unwrap();
        assert_eq!(be.save_full(), c);
        assert!(be.update_tag().is_none());
    }

    #[test]
    fn state_codec() {
        let s = BlockState::parse("minecraft:oak_stairs[facing=east,half=top]").unwrap();
        assert_eq!(state_from_nbt(&state_to_nbt(s)), Some(s));
    }
}
