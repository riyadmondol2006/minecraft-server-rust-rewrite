//! Player inventory (vanilla `InventoryMenu` slot numbering) and player-data NBT.
//!
//! Item components arrive from clients as opaque network bytes. They are kept and echoed back
//! verbatim, and saved under `mcrs:components` (vanilla ignores the key). Vanilla-written
//! `components` NBT cannot be converted to network form yet, so such components are dropped on
//! load (logged).

use mc_nbt::{Compound, List, Tag};
use mc_protocol::packets::play;
use mc_protocol::types::{ItemStack, RawComponent};
use tracing::debug;

use super::player::{Abilities, HOTBAR_START, OFFHAND_SLOT, Player};
use crate::config::properties::GameMode;

/// Send the whole inventory menu (vanilla `InventoryMenu.sendAllDataToRemote`).
pub fn send_all(p: &mut Player) {
    p.state_id = p.state_id.wrapping_add(1) & 0x7FFF;
    p.send(&play::ContainerSetContent {
        container_id: 0,
        state_id: p.state_id,
        items: p.inventory.clone(),
        carried: ItemStack::EMPTY,
    });
}

pub fn send_slot(p: &mut Player, slot: usize) {
    p.state_id = p.state_id.wrapping_add(1) & 0x7FFF;
    p.send(&play::ContainerSetSlot {
        container_id: 0,
        state_id: p.state_id,
        slot: slot as i16,
        item: p.inventory[slot].clone(),
    });
}

fn item_from_nbt(c: &Compound) -> Option<ItemStack> {
    let id = c.get("id")?.as_str()?;
    let item = mc_data::registries::ITEM.id_of(id)? as i32;
    let count = c.get("count").and_then(|v| v.as_i32()).unwrap_or(1);
    let mut stack = ItemStack::new(item, count);
    if let Some(Tag::List(List::Compound(comps))) = c.get("mcrs:components") {
        for cc in comps {
            if let (Some(t), Some(Tag::ByteArray(d))) = (cc.get("type").and_then(|v| v.as_i32()), cc.get("data")) {
                stack.added.push(RawComponent { type_id: t, data: d.iter().map(|b| *b as u8).collect() });
            }
        }
    } else if c.get("components").is_some() {
        debug!("dropping NBT item components for {id} (not convertible to network form yet)");
    }
    (!stack.is_empty()).then_some(stack)
}

fn item_to_nbt(s: &ItemStack) -> Option<Compound> {
    if s.is_empty() {
        return None;
    }
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(mc_data::registries::ITEM.name_of(s.item as u32)?.into()));
    c.insert("count".into(), Tag::Int(s.count));
    if !s.added.is_empty() {
        let comps = s
            .added
            .iter()
            .map(|rc| {
                let mut cc = Compound::new();
                cc.insert("type".into(), Tag::Int(rc.type_id));
                cc.insert("data".into(), Tag::ByteArray(rc.data.iter().map(|b| *b as i8).collect()));
                cc
            })
            .collect();
        c.insert("mcrs:components".into(), Tag::List(List::Compound(comps)));
    }
    Some(c)
}

/// Equipment keys of vanilla 26.3 player data → inventory menu slots.
const EQUIPMENT: [(&str, usize); 5] = [("head", 5), ("chest", 6), ("legs", 7), ("feet", 8), ("offhand", OFFHAND_SLOT)];

/// Apply saved player data (vanilla `ServerPlayer.readAdditionalSaveData`, subset).
pub fn apply_saved(p: &mut Player, c: &Compound) {
    if let Some(Tag::List(List::Double(pos))) = c.get("Pos")
        && pos.len() == 3 && pos.iter().all(|v| v.is_finite()) {
            p.pos = mc_protocol::types::Vec3::new(pos[0], pos[1], pos[2]);
        }
    if let Some(Tag::List(List::Float(r))) = c.get("Rotation")
        && r.len() == 2 && r.iter().all(|v| v.is_finite()) {
            p.y_rot = r[0];
            p.x_rot = r[1];
        }
    if let Some(g) = c.get("playerGameType").and_then(|v| v.as_i32()).and_then(GameMode::from_id) {
        p.game_mode = g;
    }
    p.previous_game_mode = c.get("previousPlayerGameType").and_then(|v| v.as_i32()).and_then(GameMode::from_id);
    let flying = c
        .get("abilities")
        .and_then(|a| a.as_compound())
        .and_then(|a| a.get("flying"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    p.abilities = Abilities::for_mode(p.game_mode, flying);
    if let Some(s) = c.get("SelectedItemSlot").and_then(|v| v.as_i32())
        && (0..9).contains(&s) {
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
    if let Some(Tag::List(List::Compound(items))) = c.get("Inventory") {
        for it in items {
            let Some(slot) = it.get("Slot").and_then(|v| v.as_i32()) else { continue };
            let menu = match slot {
                0..=8 => HOTBAR_START + slot as usize,
                9..=35 => slot as usize,
                _ => continue,
            };
            if let Some(s) = item_from_nbt(it) {
                p.inventory[menu] = s;
            }
        }
    }
    if let Some(Tag::Compound(eq)) = c.get("equipment") {
        for (k, slot) in EQUIPMENT {
            if let Some(Tag::Compound(it)) = eq.get(k)
                && let Some(s) = item_from_nbt(it) {
                    p.inventory[slot] = s;
                }
        }
    }
}

/// Player data NBT (vanilla layout; unknown saved keys preserved).
pub fn player_nbt(p: &Player, dimension: &str) -> Compound {
    let mut c = p.saved_raw.clone();
    c.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
    let u = p.profile.id.as_u128();
    c.insert(
        "UUID".into(),
        Tag::IntArray(vec![(u >> 96) as i32, (u >> 64) as i32, (u >> 32) as i32, u as i32]),
    );
    c.insert("Pos".into(), Tag::List(List::Double(vec![p.pos.x, p.pos.y, p.pos.z])));
    c.insert("Rotation".into(), Tag::List(List::Float(vec![p.y_rot, p.x_rot])));
    c.insert("OnGround".into(), Tag::Byte(p.on_ground as i8));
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
        if let Some(mut it) = item_to_nbt(&p.inventory[menu]) {
            it.insert("Slot".into(), Tag::Byte(slot as i8));
            inv.push(it);
        }
    }
    c.insert("Inventory".into(), if inv.is_empty() { Tag::List(List::Empty) } else { Tag::List(List::Compound(inv)) });
    let mut eq = Compound::new();
    for (k, slot) in EQUIPMENT {
        if let Some(it) = item_to_nbt(&p.inventory[slot]) {
            eq.insert(k.into(), Tag::Compound(it));
        }
    }
    if eq.is_empty() {
        c.shift_remove("equipment");
    } else {
        c.insert("equipment".into(), Tag::Compound(eq));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_nbt_round_trip() {
        let stone = mc_data::registries::ITEM.id_of("minecraft:stone").unwrap() as i32;
        let mut s = ItemStack::new(stone, 12);
        s.added.push(RawComponent { type_id: 3, data: vec![9, 8, 7] });
        let c = item_to_nbt(&s).unwrap();
        assert_eq!(c.get("id").and_then(|v| v.as_str()), Some("minecraft:stone"));
        assert_eq!(item_from_nbt(&c).unwrap(), s);
        assert!(item_to_nbt(&ItemStack::EMPTY).is_none());
    }
}
