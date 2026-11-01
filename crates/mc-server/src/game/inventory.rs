//! Player inventory sync helpers and player-data NBT (vanilla `ServerPlayer` save/load subset).
//!
//! Items use [`crate::item::ItemStack`]: components are kept in their persistent NBT form and
//! written back verbatim (vanilla-written `components` survive load/save); network-only values
//! a client sent that mcrs cannot convert are kept under `mcrs:network_components`.
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot / commands / advancements).

use mc_nbt::{Compound, List, Tag};

use super::player::{Abilities, HOTBAR_START, OFFHAND_SLOT, Player};
use crate::config::properties::GameMode;
use crate::item::ItemStack;

/// vanilla `inventoryMenu.sendAllDataToRemote` (ClientboundContainerSetContentPacket).
pub fn send_all(p: &mut Player) {
    let Some(reg) = crate::data::installed() else { return };
    let mut m = std::mem::replace(&mut p.inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
    m.send_all_for_player(p, reg);
    p.inventory_menu = m;
}

/// After code changed `p.inventory` directly (commands, RPC): vanilla calls
/// `containerMenu.broadcastChanges()`. Sent now for the inventory menu; an open container
/// menu picks the change up in the next tick's broadcast.
pub fn send_slot(p: &mut Player, _slot: usize) {
    if p.container_menu.is_some() {
        return;
    }
    let Some(reg) = crate::data::installed() else { return };
    let mut m = std::mem::replace(&mut p.inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
    m.broadcast_changes_for_player(p, reg);
    p.inventory_menu = m;
}

/// Equipment keys of vanilla 26.3 player data → inventory menu slots.
const EQUIPMENT: [(&str, usize); 5] = [("head", 5), ("chest", 6), ("legs", 7), ("feet", 8), ("offhand", OFFHAND_SLOT)];

/// Apply saved player data (vanilla `ServerPlayer.readAdditionalSaveData`, subset).
pub fn apply_saved(p: &mut Player, c: &Compound) {
    if let Some(Tag::List(List::Double(pos))) = c.get("Pos")
        && pos.len() == 3
        && pos.iter().all(|v| v.is_finite())
    {
        p.pos = mc_protocol::types::Vec3::new(pos[0], pos[1], pos[2]);
    }
    if let Some(Tag::List(List::Float(r))) = c.get("Rotation")
        && r.len() == 2
        && r.iter().all(|v| v.is_finite())
    {
        p.y_rot = r[0];
        p.x_rot = r[1];
    }
    if let Some(g) = c.get("playerGameType").and_then(|v| v.as_i32()).and_then(GameMode::from_id) {
        p.game_mode = g;
    }
    p.previous_game_mode = c.get("previousPlayerGameType").and_then(|v| v.as_i32()).and_then(GameMode::from_id);
    let flying = c.get("abilities").and_then(|a| a.as_compound()).and_then(|a| a.get("flying")).and_then(|v| v.as_bool()).unwrap_or(false);
    p.abilities = Abilities::for_mode(p.game_mode, flying);
    if let Some(s) = c.get("SelectedItemSlot").and_then(|v| v.as_i32())
        && (0..9).contains(&s)
    {
        p.selected = s as usize;
    }
    if let Some(h) = c.get("Health").and_then(|v| v.as_f64()) {
        p.health = (h as f32).clamp(0.0, 20.0);
    }
    if let Some(f) = c.get("foodLevel").and_then(|v| v.as_i32()) {
        p.food = f.clamp(0, 20);
    }
    if let Some(s) = c.get("foodSaturationLevel").and_then(|v| v.as_f64()) {
        p.saturation = s as f32;
    }
    // vanilla Player.readAdditionalSaveData experience
    p.experience_progress = c.get("XpP").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    p.experience_level = c.get("XpLevel").and_then(|v| v.as_i32()).unwrap_or(0);
    p.total_experience = c.get("XpTotal").and_then(|v| v.as_i32()).unwrap_or(0);
    if let Some(Tag::List(items)) = c.get("Inventory") {
        for it in items.as_compounds() {
            let Some(slot) = it.get("Slot").and_then(|v| v.as_i32()) else { continue };
            let menu = match slot & 0xFF {
                s @ 0..=8 => HOTBAR_START + s as usize,
                s @ 9..=35 => s as usize,
                _ => continue,
            };
            if let Some(s) = ItemStack::from_nbt(it) {
                p.inventory[menu] = s;
            }
        }
    }
    if let Some(Tag::Compound(eq)) = c.get("equipment") {
        for (k, slot) in EQUIPMENT {
            if let Some(Tag::Compound(it)) = eq.get(k)
                && let Some(s) = ItemStack::from_nbt(it)
            {
                p.inventory[slot] = s;
            }
        }
    }
    // vanilla ServerPlayer.readAdditionalSaveData: recipeBook
    crate::advancement::recipe_book::load(&p.profile.id, c.get("recipeBook").and_then(|t| t.as_compound()));
    // agent A: LivingEntity/Player/ServerPlayer combat keys (attributes, effects, food timers,
    // fire, air, respawn config, last death location)
    crate::combat::player::load_nbt(p, c);
}

/// Player data NBT (vanilla layout; unknown saved keys preserved).
pub fn player_nbt(p: &Player, dimension: &str) -> Compound {
    let mut c = p.saved_raw.clone();
    c.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
    let u = p.profile.id.as_u128();
    c.insert("UUID".into(), Tag::IntArray(vec![(u >> 96) as i32, (u >> 64) as i32, (u >> 32) as i32, u as i32]));
    c.insert("Pos".into(), Tag::List(List::Double(vec![p.pos.x, p.pos.y, p.pos.z])));
    c.insert("Rotation".into(), Tag::List(List::Float(vec![p.y_rot, p.x_rot])));
    c.insert("OnGround".into(), Tag::Byte(p.on_ground as i8));
    // vanilla ServerPlayer.addAdditionalSaveData: recipeBook
    c.insert("recipeBook".into(), Tag::Compound(crate::advancement::recipe_book::to_nbt(&p.profile.id)));
    c.insert("Dimension".into(), Tag::String(dimension.into()));
    c.insert("playerGameType".into(), Tag::Int(p.game_mode as i32));
    match p.previous_game_mode {
        Some(g) => {
            c.insert("previousPlayerGameType".into(), Tag::Int(g as i32));
        }
        None => {
            c.shift_remove("previousPlayerGameType");
        }
    }
    c.insert("SelectedItemSlot".into(), Tag::Int(p.selected as i32));
    c.insert("Health".into(), Tag::Float(p.health));
    c.insert("foodLevel".into(), Tag::Int(p.food));
    c.insert("foodSaturationLevel".into(), Tag::Float(p.saturation));
    c.insert("XpP".into(), Tag::Float(p.experience_progress));
    c.insert("XpLevel".into(), Tag::Int(p.experience_level));
    c.insert("XpTotal".into(), Tag::Int(p.total_experience));
    let a = &p.abilities;
    let mut ab = Compound::new();
    ab.insert("flySpeed".into(), Tag::Float(a.fly_speed));
    ab.insert("flying".into(), Tag::Byte(a.flying as i8));
    ab.insert("instabuild".into(), Tag::Byte(a.instabuild as i8));
    ab.insert("invulnerable".into(), Tag::Byte(a.invulnerable as i8));
    ab.insert("mayBuild".into(), Tag::Byte(a.may_build as i8));
    ab.insert("mayfly".into(), Tag::Byte(a.may_fly as i8));
    ab.insert("walkSpeed".into(), Tag::Float(a.walk_speed));
    c.insert("abilities".into(), Tag::Compound(ab));
    let mut inv = Vec::new();
    for slot in 0..36usize {
        let menu = if slot < 9 { HOTBAR_START + slot } else { slot };
        if let Some(mut it) = p.inventory[menu].to_nbt() {
            it.insert("Slot".into(), Tag::Byte(slot as i8));
            inv.push(it);
        }
    }
    c.insert("Inventory".into(), if inv.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(inv)) });
    let mut eq = Compound::new();
    for (k, slot) in EQUIPMENT {
        if let Some(it) = p.inventory[slot].to_nbt() {
            eq.insert(k.into(), Tag::Compound(it));
        }
    }
    if eq.is_empty() {
        c.shift_remove("equipment");
    } else {
        c.insert("equipment".into(), Tag::Compound(eq));
    }
    // agent A: LivingEntity/Player/ServerPlayer combat keys
    crate::combat::player::save_nbt(p, &mut c);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_nbt_round_trip_keeps_vanilla_components() {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String("minecraft:diamond_sword".into()));
        c.insert("count".into(), Tag::Int(1));
        let mut comps = Compound::new();
        comps.insert("minecraft:damage".into(), Tag::Int(7));
        let mut unknown = Compound::new();
        unknown.insert("x".into(), Tag::Int(1));
        comps.insert("minecraft:custom_data".into(), Tag::Compound(unknown));
        c.insert("components".into(), Tag::Compound(comps));
        let s = ItemStack::from_nbt(&c).unwrap();
        let back = s.to_nbt().unwrap();
        assert_eq!(back.get("components"), c.get("components"));
        assert_eq!(back.get("id"), c.get("id"));
        assert!(ItemStack::EMPTY.to_nbt().is_none());
    }
}
