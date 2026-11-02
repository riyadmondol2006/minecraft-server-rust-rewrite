//! vanilla `BeaconBlockEntity` (beam check, pyramid levels, effects every 80 ticks, sounds,
//! `construct_beacon` trigger) and `BeaconMenu` (payment slot, `updateEffects`).
//!
//! The beam colour sections are only needed by clients (they compute their own); the server
//! keeps whether the beam is unobstructed, which gates levels and effects like vanilla.
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::BlockPos;

use super::click::{move_item_stack_to, on_quick_craft, quick_move_finish};
use super::{Filter, Menu, MenuKind, Slot, SlotKind, standard_inventory_slots};
use crate::block_entity::BlockEntityLogic;
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;

/// vanilla `BeaconBlockEntity.BEACON_EFFECTS` (by required level)
pub const BEACON_EFFECTS: [&[&str]; 4] = [
    &["minecraft:speed", "minecraft:haste"],
    &["minecraft:resistance", "minecraft:jump_boost"],
    &["minecraft:strength"],
    &["minecraft:regeneration"],
];

fn is_valid_effect(e: &str) -> bool {
    BEACON_EFFECTS.iter().any(|l| l.contains(&e))
}

#[derive(Default)]
pub struct BeaconBlockEntity {
    pub levels: i32,
    pub last_check_y: i32,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    /// beam sections of the finished scan (vanilla `beamSections`; count only)
    pub beam_sections: usize,
    /// beam sections being scanned (vanilla `checkingBeamSections`)
    checking: Vec<u32>,
}

/// vanilla `BeaconBlockEntity.filterEffect` / `loadEffect` (only beacon effects are kept)
fn load_effect(nbt: &Compound, key: &str) -> Option<String> {
    let e = mc_registry::qualified(nbt.get(key)?.as_str()?);
    is_valid_effect(&e).then_some(e)
}

/// vanilla `BeaconMenu.encodeEffect` (`mob_effect` id + 1, 0 = none)
pub fn encode_effect(e: Option<&str>) -> i32 {
    e.and_then(|e| mc_data::registries::MOB_EFFECT.id_of(e)).map(|id| id as i32 + 1).unwrap_or(0)
}

/// vanilla `BeaconMenu.decodeEffect`
pub fn decode_effect(id: i32) -> Option<String> {
    if id <= 0 {
        return None;
    }
    mc_data::registries::MOB_EFFECT.name_of((id - 1) as u32).map(str::to_owned)
}

impl BlockEntityLogic for BeaconBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.primary = load_effect(nbt, "primary_effect");
        self.secondary = load_effect(nbt, "secondary_effect");
    }
    fn save(&self, out: &mut Compound) {
        if let Some(p) = &self.primary {
            out.insert("primary_effect".into(), Tag::String(p.clone()));
        }
        if let Some(s) = &self.secondary {
            out.insert("secondary_effect".into(), Tag::String(s.clone()));
        }
        out.insert("Levels".into(), Tag::Int(self.levels));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["primary_effect", "secondary_effect", "Levels"]
    }
    /// vanilla getUpdateTag = saveCustomOnly
    fn update_tag(&self, raw: &Compound) -> Option<Compound> {
        Some(raw.clone())
    }
    fn sends_update_packet(&self) -> bool {
        true
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, _state: BlockState) {
        tick(self, ctx, pos);
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

fn is_beam_block(s: BlockState) -> bool {
    let b = s.block();
    ["BeaconBlock", "StainedGlassBlock", "StainedGlassPaneBlock"].iter().any(|c| crate::block::registry::is_instance(b, c))
}

/// vanilla `BeaconBlockEntity.tick`
fn tick(be: &mut BeaconBlockEntity, ctx: &mut Ctx, pos: BlockPos) {
    let (x, y, z) = (pos.x, pos.y, pos.z);
    let mut check = if be.last_check_y < y {
        be.checking.clear();
        be.last_check_y = y - 1;
        pos
    } else {
        BlockPos::new(x, be.last_check_y + 1, z)
    };
    let last_set = ctx.heightmap_height(mc_world::HeightmapType::WorldSurface, x, z);
    let mut i = 0;
    while i < 10 && check.y <= last_set {
        let state = ctx.block_state(check);
        if !is_beam_block(state) {
            let dampening = state.physical().light_block;
            if !be.checking.is_empty() && (dampening < 15 || state.block().name() == "minecraft:bedrock") {
                // vanilla lastBeamSection.increaseHeight()
            } else {
                be.checking.clear();
                be.last_check_y = last_set;
                break;
            }
        } else {
            let color = state.block().0 as u32;
            // vanilla: a new section for the first block or a colour change (else increaseHeight)
            if be.checking.len() <= 1 || be.checking.last() != Some(&color) {
                be.checking.push(color);
            }
        }
        check = BlockPos::new(x, check.y + 1, z);
        be.last_check_y += 1;
        i += 1;
    }
    let previous = be.levels;
    if ctx.game_time() % 80 == 0 {
        if be.beam_sections > 0 {
            be.levels = update_base(ctx, x, y, z);
        }
        if be.levels > 0 && be.beam_sections > 0 {
            apply_effects(ctx, pos, be.levels, be.primary.as_deref(), be.secondary.as_deref());
            ctx.play_block_sound(None, pos, "minecraft:block.beacon.ambient", sound_source::BLOCKS, 1.0, 1.0);
        }
    }
    if be.last_check_y >= last_set {
        be.last_check_y = ctx.level.dim.min_y - 1;
        let was_active = previous > 0;
        be.beam_sections = be.checking.len();
        let active = be.levels > 0;
        if !was_active && active {
            ctx.play_block_sound(None, pos, "minecraft:block.beacon.activate", sound_source::BLOCKS, 1.0, 1.0);
            // vanilla: players in AABB(x, y, z, x, y - 4, z).inflate(10, 5, 10)
            let (min, max) = ((x as f64 - 10.0, y as f64 - 4.0 - 5.0, z as f64 - 10.0), (x as f64 + 10.0, y as f64 + 5.0, z as f64 + 10.0));
            let players: Vec<usize> = ctx.level_players().filter(|&p| player_in_box(ctx, p, min, max)).collect();
            for p in players {
                crate::advancement::triggers::construct_beacon(ctx, p, be.levels);
            }
        } else if was_active && !active {
            ctx.play_block_sound(None, pos, "minecraft:block.beacon.deactivate", sound_source::BLOCKS, 1.0, 1.0);
        }
    }
}

/// Player bounding box intersection (vanilla `getEntitiesOfClass(Player.class, box)`).
fn player_in_box(ctx: &Ctx, p: usize, min: (f64, f64, f64), max: (f64, f64, f64)) -> bool {
    let pl = &ctx.players[p];
    let h = pl.height() as f64;
    let (px, py, pz) = (pl.pos.x, pl.pos.y, pl.pos.z);
    px + 0.3 > min.0 && px - 0.3 < max.0 && py + h > min.1 && py < max.1 && pz + 0.3 > min.2 && pz - 0.3 < max.2
}

/// vanilla `updateBase`
fn update_base(ctx: &Ctx, x: i32, y: i32, z: i32) -> i32 {
    let mut levels = 0;
    for step in 1..=4 {
        let ly = y - step;
        if ly < ctx.level.dim.min_y {
            break;
        }
        let mut ok = true;
        'outer: for lx in x - step..=x + step {
            for lz in z - step..=z + step {
                if !ctx.block_in_tag("minecraft:beacon_base_blocks", ctx.block_state(BlockPos::new(lx, ly, lz)).block()) {
                    ok = false;
                    break 'outer;
                }
            }
        }
        if !ok {
            break;
        }
        levels = step;
    }
    levels
}

/// vanilla `applyEffects`
fn apply_effects(ctx: &mut Ctx, pos: BlockPos, levels: i32, primary: Option<&str>, secondary: Option<&str>) {
    let Some(primary) = primary else { return };
    let range = (levels * 10 + 10) as f64;
    let base_amp = if levels >= 4 && Some(primary) == secondary { 1 } else { 0 };
    let duration = (9 + levels * 2) * 20;
    let height = ctx.level.dim.height as f64;
    let min = (pos.x as f64 - range, pos.y as f64 - range, pos.z as f64 - range);
    let max = (pos.x as f64 + 1.0 + range, pos.y as f64 + 1.0 + range + height, pos.z as f64 + 1.0 + range);
    let players: Vec<usize> = ctx.level_players().filter(|&p| player_in_box(ctx, p, min, max)).collect();
    let id = |e: &str| mc_data::registries::MOB_EFFECT.id_of(e).map(|i| i as u8);
    if let Some(e) = id(primary) {
        for &p in &players {
            let inst = crate::entity::effects::EffectInstance::new(e, duration, base_amp, true, true, true);
            crate::combat::add_effect_to(ctx, crate::combat::Target::Player(p), inst, None);
        }
    }
    if levels >= 4
        && Some(primary) != secondary
        && let Some(e) = secondary.and_then(id)
    {
        for &p in &players {
            let inst = crate::entity::effects::EffectInstance::new(e, duration, 0, true, true, true);
            crate::combat::add_effect_to(ctx, crate::combat::Target::Player(p), inst, None);
        }
    }
}

/// vanilla `BeaconBlockEntity.validateEffects`
pub fn validate_effects(primary: Option<&str>, secondary: Option<&str>, levels: i32) -> bool {
    if secondary.is_some() && levels < 4 {
        return false;
    }
    let required = |e: Option<&str>| -> i32 {
        match e {
            None => 0,
            Some(e) => BEACON_EFFECTS.iter().position(|l| l.contains(&e)).map(|i| i as i32 + 1).unwrap_or(i32::MAX),
        }
    };
    let (pl, sl) = (required(primary), required(secondary));
    if pl > levels || sl > levels || pl >= 4 {
        return false;
    }
    if sl != 0 && sl < 4 && primary != secondary {
        return false;
    }
    true
}

// ---- menu ------------------------------------------------------------------------------------------

/// vanilla `BeaconMenu(containerId, inventory, beaconData, access)`
pub fn beacon_menu(container_id: i32, pos: BlockPos) -> Menu {
    let mut slots = vec![Slot::local(0, SlotKind::Filter(Filter::BeaconPayment))];
    standard_inventory_slots(&mut slots);
    Menu::new(container_id, MenuKind::Beacon { pos }, slots)
}

fn beacon<'a>(ctx: &'a Ctx, pos: BlockPos) -> Option<&'a BeaconBlockEntity> {
    ctx.level.block_entity(pos)?.logic_as::<BeaconBlockEntity>()
}

/// Data slots: levels, primary, secondary
pub fn data(ctx: &Ctx, pos: BlockPos) -> [i32; 3] {
    match beacon(ctx, pos) {
        Some(b) => [b.levels, encode_effect(b.primary.as_deref()), encode_effect(b.secondary.as_deref())],
        None => [0; 3],
    }
}

/// vanilla `BeaconMenu.updateEffects` (ServerboundSetBeaconPacket); `false` = invalid effects
/// (the player is disconnected by the handler).
pub fn update_effects(m: &Menu, ctx: &mut Ctx, player: usize, primary: Option<i32>, secondary: Option<i32>) -> bool {
    let MenuKind::Beacon { pos } = m.kind else { return true };
    if m.local_item(0).is_empty() {
        return true;
    }
    let decode = |v: Option<i32>| v.and_then(|i| mc_data::registries::MOB_EFFECT.name_of(i as u32)).map(str::to_owned);
    let (p, s) = (decode(primary), decode(secondary));
    let levels = data(ctx, pos)[0];
    if !validate_effects(p.as_deref(), s.as_deref(), levels) {
        return false;
    }
    let had_beam = beacon(ctx, pos).is_some_and(|b| b.beam_sections > 0);
    if let Some(b) = ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<BeaconBlockEntity>()) {
        // vanilla ContainerData.set(1/2): filterEffect + BEACON_POWER_SELECT when the beam is up
        b.primary = p.filter(|e| is_valid_effect(e));
        b.secondary = s.filter(|e| is_valid_effect(e));
    }
    if had_beam {
        ctx.play_block_sound(None, pos, "minecraft:block.beacon.power_select", sound_source::BLOCKS, 1.0, 1.0);
    }
    // vanilla paymentSlot.remove(1)
    let mut pay = m.local_item(0);
    pay.shrink(1);
    m.set(ctx, player, 0, pay);
    // vanilla access.execute(Level::blockEntityChanged)
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    // vanilla BeaconMenu.setData → broadcastChanges
    m.broadcast_ref(ctx, player);
    true
}

/// vanilla `BeaconMenu.removed`: the payment item is dropped (`player.drop`)
pub fn removed(m: &Menu, ctx: &mut Ctx, player: usize) {
    let s = std::mem::replace(&mut m.local.borrow_mut()[0], ItemStack::EMPTY);
    if !s.is_empty() {
        crate::entity::types::item::drop_from_player(ctx, player, s, false, false);
    }
}

/// vanilla `BeaconMenu.quickMoveStack`
pub fn quick_move(m: &mut Menu, ctx: &mut Ctx, player: usize, s: usize) -> ItemStack {
    let mut stack = m.get(ctx, player, s);
    if stack.is_empty() {
        return ItemStack::EMPTY;
    }
    let clicked = stack.clone();
    let ok = if s == 0 {
        let ok = move_item_stack_to(m, ctx, player, &mut stack, 1, 37, true);
        if ok {
            on_quick_craft(m, ctx, player, s, &stack, &clicked);
        }
        ok
    } else if m.get(ctx, player, 0).is_empty() && m.may_place(0, &stack) && stack.count == 1 {
        move_item_stack_to(m, ctx, player, &mut stack, 0, 1, false)
    } else if (1..28).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 28, 37, false)
    } else if (28..37).contains(&s) {
        move_item_stack_to(m, ctx, player, &mut stack, 1, 28, false)
    } else {
        move_item_stack_to(m, ctx, player, &mut stack, 1, 37, false)
    };
    if !ok {
        return ItemStack::EMPTY;
    }
    quick_move_finish(m, ctx, player, s, stack, clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_validation() {
        assert!(validate_effects(Some("minecraft:speed"), None, 1));
        assert!(!validate_effects(Some("minecraft:strength"), None, 2));
        assert!(validate_effects(Some("minecraft:strength"), Some("minecraft:regeneration"), 4));
        assert!(validate_effects(Some("minecraft:haste"), Some("minecraft:haste"), 4));
        // secondary needs 4 levels; regeneration is never a primary
        assert!(!validate_effects(Some("minecraft:speed"), Some("minecraft:regeneration"), 3));
        assert!(!validate_effects(Some("minecraft:regeneration"), None, 4));
        assert!(!validate_effects(Some("minecraft:speed"), Some("minecraft:haste"), 4));
        assert!(!validate_effects(Some("minecraft:poison"), None, 4));
    }
}
