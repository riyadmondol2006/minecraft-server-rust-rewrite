//! vanilla `ChestBlockEntity` (27 slots, `Items` list, custom name, lock and loot table kept,
//! opener counting with the lid block event).
//!
//! OWNERSHIP: agent B (block entity); its item list is agent C's through `BlockEntityLogic::container`.

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};
use mc_protocol::types::BlockPos;

use super::BlockEntityLogic;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

pub const CHEST_SIZE: usize = 27;

pub struct ChestBlockEntity {
    pub items: Vec<ItemStack>,
    /// vanilla ContainerOpenersCounter.openCount
    pub open_count: i32,
    /// vanilla ContainerOpenersCounter.maxInteractionRange
    pub max_interaction_range: f64,
}

impl Default for ChestBlockEntity {
    fn default() -> Self {
        ChestBlockEntity { items: vec![ItemStack::EMPTY; CHEST_SIZE], open_count: 0, max_interaction_range: 0.0 }
    }
}

/// vanilla ContainerHelper.loadAllItems
pub fn load_items(nbt: &Compound, items: &mut [ItemStack]) {
    if let Some(Tag::List(l)) = nbt.get("Items") {
        for it in l.as_compounds() {
            let Some(slot) = it.get("Slot").and_then(|v| v.as_i32()) else { continue };
            let slot = slot & 0xFF; // stored as a byte, read as unsigned
            if (slot as usize) < items.len()
                && let Some(s) = ItemStack::from_nbt(it)
            {
                items[slot as usize] = s;
            }
        }
    }
}

/// vanilla ContainerHelper.saveAllItems(output, items, true)
pub fn save_items(items: &[ItemStack], out: &mut Compound) {
    let mut list = Vec::new();
    for (i, s) in items.iter().enumerate() {
        if let Some(mut c) = s.to_nbt() {
            c.insert("Slot".into(), Tag::Byte(i as i8));
            list.push(c);
        }
    }
    out.insert("Items".into(), if list.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(list)) });
}

impl BlockEntityLogic for ChestBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.items = vec![ItemStack::EMPTY; CHEST_SIZE];
        // vanilla: unpacked only when no LootTable is set (loot is agent C's)
        load_items(nbt, &mut self.items);
    }
    fn save(&self, out: &mut Compound) {
        save_items(&self.items, out);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Items"]
    }
    fn container(&mut self) -> Option<&mut Vec<ItemStack>> {
        Some(&mut self.items)
    }
    fn container_ref(&self) -> Option<&Vec<ItemStack>> {
        Some(&self.items)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

fn chest_mut<'a>(ctx: &'a mut Ctx, pos: BlockPos) -> Option<&'a mut ChestBlockEntity> {
    ctx.level.block_entity_mut(pos)?.logic_as_mut::<ChestBlockEntity>()
}

/// vanilla ChestBlockEntity.playSound (from the right half / single chest only)
fn play_sound(ctx: &mut Ctx, pos: BlockPos, state: BlockState, open: bool) {
    let ty = state.get("type").unwrap_or("single");
    if ty == "left" {
        return;
    }
    let (mut x, y, mut z) = (pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
    if ty == "right" {
        let (dx, _, dz) = crate::block::behaviours::chest::connected_direction(state).offset();
        x += dx as f64 * 0.5;
        z += dz as f64 * 0.5;
    }
    let pitch = crate::block::behaviours::random_pitch(ctx);
    if let Some((o, c, _)) = crate::block::behaviours::interaction_sounds(state) {
        let snd = if open { o } else { c };
        ctx.play_sound(None, mc_protocol::types::Vec3::new(x, y, z), snd, crate::game::ctx::sound_source::BLOCKS, 0.5, pitch);
    }
}

/// vanilla ChestBlockEntity.startOpen → ContainerOpenersCounter.incrementOpeners.
pub fn start_open(ctx: &mut Ctx, pos: BlockPos, player: usize) {
    if ctx.players[player].is_spectator() {
        return;
    }
    let range = ctx.players[player].block_interaction_range();
    let Some(c) = chest_mut(ctx, pos) else { return };
    let prev = c.open_count;
    c.open_count = prev + 1;
    let count = c.open_count;
    c.max_interaction_range = c.max_interaction_range.max(range);
    let state = ctx.block_state(pos);
    if prev == 0 {
        play_sound(ctx, pos, state, true);
        // vanilla scheduleRecheck
        ctx.schedule_tick(pos, state.block(), 5);
    }
    signal_open_count(ctx, pos, state, count);
}

/// vanilla ChestBlockEntity.stopOpen → decrementOpeners (no clamping, like vanilla).
pub fn stop_open(ctx: &mut Ctx, pos: BlockPos, player: usize) {
    if ctx.players[player].is_spectator() {
        return;
    }
    let Some(c) = chest_mut(ctx, pos) else { return };
    c.open_count -= 1;
    let count = c.open_count;
    if count == 0 {
        c.max_interaction_range = 0.0;
    }
    let state = ctx.block_state(pos);
    if count == 0 {
        play_sound(ctx, pos, state, false);
    }
    signal_open_count(ctx, pos, state, count);
}

/// vanilla ChestBlockEntity.signalOpenCount → level.blockEvent(pos, block, 1, count)
fn signal_open_count(ctx: &mut Ctx, pos: BlockPos, state: BlockState, count: i32) {
    ctx.block_event(pos, state.block(), 1, count);
}

/// vanilla ContainerOpenersCounter.recheckOpeners: players within the opener range whose open
/// menu shows this chest.
pub fn recheck_openers(ctx: &mut Ctx, pos: BlockPos) {
    let Some(c) = ctx.level.block_entity(pos).and_then(|be| be.logic_as::<ChestBlockEntity>()) else { return };
    let range = c.max_interaction_range + 4.0;
    let prev = c.open_count;
    let search =
        crate::physics::Aabb::new(pos.x as f64, pos.y as f64, pos.z as f64, pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0)
            .inflate(range, range, range);
    let li = ctx.li;
    let users: Vec<f64> = ctx
        .players
        .iter()
        .filter(|p| p.level == li && !p.removed && !p.is_spectator())
        .filter(|p| p.bounding_box().intersects(&search))
        .filter(|p| p.container_menu.as_ref().is_some_and(|m| m.uses_block_entity(pos)))
        .map(|p| p.block_interaction_range())
        .collect();
    let count = users.len() as i32;
    let state = ctx.block_state(pos);
    if let Some(c) = chest_mut(ctx, pos) {
        c.max_interaction_range = users.iter().copied().fold(0.0, f64::max);
        if prev != count {
            c.open_count = count;
        }
    }
    if prev != count {
        if count != 0 && prev == 0 {
            play_sound(ctx, pos, state, true);
        } else if count == 0 {
            play_sound(ctx, pos, state, false);
        }
    }
    signal_open_count(ctx, pos, state, count);
    if count > 0 {
        ctx.schedule_tick(pos, state.block(), 5);
    }
}
