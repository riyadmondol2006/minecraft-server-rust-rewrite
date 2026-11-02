//! Player NBT (26.3 `players/data/<uuid>.dat` and `/data get entity` replies of the official
//! server) converted to the JSON shape of `mcrs:players/details`, so the UI renders both
//! server types the same way. Fields that are missing are `null`, never invented.
//! vanilla: Entity.saveWithoutId, LivingEntity/Player/ServerPlayer.addAdditionalSaveData.

use std::path::Path;

use mc_nbt::{Compound, CompoundExt, List, Tag};
use serde_json::{Value, json};

use crate::player_actions::GAME_MODES;

fn f64_of(c: &Compound, k: &str) -> Option<f64> {
    c.get(k)?.as_f64().filter(|v| v.is_finite())
}

fn doubles(c: &Compound, k: &str) -> Option<Vec<f64>> {
    match c.get(k)? {
        Tag::List(List::Double(v)) => Some(v.clone()),
        Tag::List(List::Float(v)) => Some(v.iter().map(|&f| f as f64).collect()),
        _ => None,
    }
}

fn int_array(t: &Tag) -> Option<[i32; 3]> {
    match t {
        Tag::IntArray(v) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        Tag::List(List::Int(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn game_mode_name(id: i32) -> Option<&'static str> {
    usize::try_from(id).ok().and_then(|i| GAME_MODES.get(i).copied())
}

/// Plain text of a text component stored in NBT (string or compound with `text`/`extra`).
fn plain_text(t: &Tag) -> Option<String> {
    let mut out = String::new();
    fn walk(t: &Tag, out: &mut String, depth: u32) {
        if depth > 16 || out.len() > 256 {
            return;
        }
        match t {
            Tag::String(s) => out.push_str(s),
            Tag::Compound(c) => {
                if let Some(s) = c.get_str("text") {
                    out.push_str(s);
                } else if let Some(s) = c.get_str("translate") {
                    out.push_str(s);
                }
                if let Some(Tag::List(l)) = c.get("extra") {
                    for e in l.iter() {
                        walk(&e, out, depth + 1);
                    }
                }
            }
            Tag::List(l) => {
                for e in l.iter() {
                    walk(&e, out, depth + 1);
                }
            }
            _ => {}
        }
    }
    walk(t, &mut out, 0);
    let s: String = out.chars().take(128).collect();
    (!s.is_empty()).then_some(s)
}

/// One item stack (`{id, count, components}`) in the details shape.
pub fn item_json(slot: i32, c: &Compound) -> Option<Value> {
    let id = c.get_str("id")?;
    let count = c.get("count").or_else(|| c.get("Count")).and_then(Tag::as_i32).unwrap_or(1);
    let mut v = json!({"slot": slot, "id": id, "count": count, "components": []});
    if let Some(Tag::Compound(comps)) = c.get("components") {
        let mut types = Vec::new();
        let mut removed = Vec::new();
        for (k, t) in comps.iter().take(128) {
            match k.strip_prefix('!') {
                Some(r) => removed.push(r.to_string()),
                None => types.push(k.clone()),
            }
            match k.as_str() {
                "minecraft:custom_name" | "minecraft:item_name" => {
                    if v.get("custom_name").is_none_or(Value::is_null)
                        && let Some(n) = plain_text(t)
                    {
                        v["custom_name"] = json!(n);
                    }
                }
                "minecraft:damage" => v["damage"] = json!(t.as_i32()),
                "minecraft:enchantments" | "minecraft:stored_enchantments" => {
                    // 1.21.5+: {"minecraft:sharpness": 5}; older: {levels: {...}}
                    let map = t.as_compound().map(|m| m.get_compound("levels").unwrap_or(m));
                    if let Some(m) = map {
                        let list: Vec<Value> =
                            m.iter().take(64).filter_map(|(e, l)| Some(json!({"id": e, "level": l.as_i32()?}))).collect();
                        let key = if k == "minecraft:enchantments" { "enchantments" } else { "stored_enchantments" };
                        v[key] = json!(list);
                    }
                }
                _ => {}
            }
        }
        v["components"] = json!(types);
        v["removed_components"] = json!(removed);
    }
    Some(v)
}

/// vanilla `Inventory` numbering for the 26.3 `equipment` compound (and the pre-1.21.5
/// Inventory slots 100-103 / -106).
fn equipment_slot(name: &str) -> Option<i32> {
    Some(match name {
        "feet" => 36,
        "legs" => 37,
        "chest" => 38,
        "head" => 39,
        "offhand" => 40,
        _ => return None,
    })
}

fn slot_items(c: &Compound, key: &str, legacy_equipment: bool) -> Option<Vec<Value>> {
    let Tag::List(l) = c.get(key)? else { return None };
    let mut out = Vec::new();
    for item in l.as_compounds().iter().take(256) {
        let Some(raw) = item.get("Slot").and_then(Tag::as_i32) else { continue };
        let slot = match (legacy_equipment, raw) {
            (true, 100..=103) => raw - 64,
            (true, -106) => 40,
            _ => raw,
        };
        if let Some(v) = item_json(slot, item) {
            out.push(v);
        }
    }
    Some(out)
}

/// vanilla `AttributeInstance.calculateValue` (add_value, add_multiplied_base,
/// add_multiplied_total) clamped to the max_health range [1, 1024].
fn max_health(c: &Compound) -> Option<f64> {
    let Tag::List(l) = c.get("attributes")? else { return None };
    // vanilla AttributeMap.pack only saves instances that were created; an absent max_health
    // has the player default (Player.createAttributes → Attributes.MAX_HEALTH = 20).
    let Some(a) = l.as_compounds().iter().find(|a| a.get_str("id") == Some("minecraft:max_health")) else { return Some(20.0) };
    let base = f64_of(a, "base")?;
    let mods = match a.get("modifiers") {
        Some(Tag::List(m)) => m.as_compounds().to_vec(),
        _ => Vec::new(),
    };
    let amount = |m: &Compound| f64_of(m, "amount").unwrap_or(0.0);
    let op = |m: &Compound| m.get_str("operation").unwrap_or("add_value").to_string();
    let mut v = base + mods.iter().filter(|m| op(m) == "add_value").map(amount).sum::<f64>();
    let mut r = v;
    for m in mods.iter().filter(|m| op(m) == "add_multiplied_base") {
        r += v * amount(m);
    }
    for m in mods.iter().filter(|m| op(m) == "add_multiplied_total") {
        r *= 1.0 + amount(m);
    }
    v = r;
    Some(v.clamp(1.0, 1024.0))
}

/// Details JSON (mcrs:players/details shape) from a player compound.
pub fn details_from_nbt(c: &Compound) -> Value {
    let pos = doubles(c, "Pos").filter(|v| v.len() == 3).map(|v| json!({"x": round2(v[0]), "y": round2(v[1]), "z": round2(v[2])}));
    let rot = doubles(c, "Rotation").filter(|v| v.len() == 2).map(|v| json!({"yaw": v[0], "pitch": v[1]}));
    let mut inventory = slot_items(c, "Inventory", true).unwrap_or_default();
    if let Some(eq) = c.get_compound("equipment") {
        for (k, t) in eq.iter() {
            if let (Some(slot), Some(item)) = (equipment_slot(k), t.as_compound())
                && let Some(v) = item_json(slot, item)
            {
                inventory.push(v);
            }
        }
    }
    inventory.sort_by_key(|v| v["slot"].as_i64().unwrap_or(0));
    let effects: Option<Vec<Value>> = match c.get("active_effects") {
        Some(Tag::List(l)) => Some(
            l.as_compounds()
                .iter()
                .take(64)
                .map(|e| {
                    json!({
                        "effect": e.get_str("id"),
                        "amplifier": e.get("amplifier").and_then(Tag::as_i32).unwrap_or(0),
                        "duration": e.get("duration").and_then(Tag::as_i32).unwrap_or(0),
                        "ambient": e.get_bool("ambient").unwrap_or(false),
                        "particles": e.get_bool("show_particles").unwrap_or(true),
                    })
                })
                .collect(),
        ),
        _ => Some(Vec::new()),
    };
    let spawn = c.get_compound("respawn").map(|r| {
        let p = r.get("pos").and_then(int_array);
        json!({"dimension": r.get_str("dimension"), "x": p.map(|p| p[0]), "y": p.map(|p| p[1]), "z": p.map(|p| p[2]),
               "yaw": f64_of(r, "yaw"), "pitch": f64_of(r, "pitch"), "forced": r.get_bool("forced").unwrap_or(false)})
    });
    let last_death = c.get_compound("LastDeathLocation").map(|r| {
        let p = r.get("pos").and_then(int_array);
        json!({"dimension": r.get_str("dimension"), "x": p.map(|p| p[0]), "y": p.map(|p| p[1]), "z": p.map(|p| p[2])})
    });
    json!({
        "game_mode": c.get("playerGameType").and_then(Tag::as_i32).and_then(game_mode_name),
        "dimension": c.get_str("Dimension"),
        "pos": pos,
        "rot": rot,
        "health": f64_of(c, "Health"),
        "max_health": max_health(c),
        "absorption": f64_of(c, "AbsorptionAmount"),
        "food": c.get("foodLevel").and_then(Tag::as_i32),
        "saturation": f64_of(c, "foodSaturationLevel"),
        "xp_level": c.get("XpLevel").and_then(Tag::as_i32),
        "xp_progress": f64_of(c, "XpP"),
        "xp_total": c.get("XpTotal").and_then(Tag::as_i32),
        "air": c.get("Air").and_then(Tag::as_i32),
        "selected_slot": c.get("SelectedItemSlot").and_then(Tag::as_i32),
        "effects": effects,
        "inventory": inventory,
        "ender_chest": slot_items(c, "EnderItems", false),
        "spawn": spawn,
        "last_death": last_death,
        "data_version": c.get("DataVersion").and_then(Tag::as_i32),
    })
}

/// World spawn from `level.dat` (26.3 `Data.spawn`, else legacy `SpawnX/Y/Z`).
pub fn world_spawn(world: &Path) -> Option<(String, [i32; 3])> {
    let root = crate::world::read_nbt_file(&world.join("level.dat"), 64 << 20).ok()?;
    let data = root.get_compound("Data")?;
    if let Some(s) = data.get_compound("spawn").and_then(|c| mc_anvil::RespawnData::from_nbt(c).ok()) {
        return Some((s.dimension, s.pos));
    }
    Some(("minecraft:overworld".into(), [data.get_i32("SpawnX")?, data.get_i32("SpawnY")?, data.get_i32("SpawnZ")?]))
}

/// usercache.json: uuid → name.
pub fn usercache(dir: &Path) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    let Ok(b) = std::fs::read(dir.join("usercache.json")) else { return m };
    if b.len() > 16 << 20 {
        return m;
    }
    if let Ok(Value::Array(a)) = serde_json::from_slice::<Value>(&b) {
        for e in a.iter().take(100_000) {
            if let (Some(u), Some(n)) = (e["uuid"].as_str(), e["name"].as_str()) {
                m.insert(u.to_ascii_lowercase(), n.to_string());
            }
        }
    }
    m
}

/// Largest player file read (vanilla files are a few KiB; bounded against hostile input).
const MAX_PLAYER_FILE: u64 = 8 << 20;
/// Most player files listed.
pub const MAX_OFFLINE: usize = 5000;

/// Read one player file (`players/data/<uuid>.dat`, falling back to `.dat_old`) without
/// writing anything (unlike mc-anvil's loader, which copies corrupted files aside).
pub fn read_player(world: &Path, uuid: &str) -> Result<Compound, String> {
    let path = mc_anvil::player_data_path(world, uuid).map_err(|e| e.to_string())?;
    let read = |p: &Path| crate::world::read_nbt_file(p, MAX_PLAYER_FILE).map_err(|e| e.to_string());
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_PLAYER_FILE => read(&path).or_else(|e| read(&path.with_extension("dat_old")).map_err(|_| e)),
        Ok(m) if m.is_file() => Err("player file is too large".into()),
        Ok(_) => Err("player file is not a regular file".into()),
        Err(_) => Err(format!("no player data for {uuid}")),
    }
}

/// Summaries of every `players/data/*.dat` in a world (newest first).
pub fn list_offline(world: &Path, names: &std::collections::HashMap<String, String>) -> (Vec<Value>, bool) {
    let dir = world.join(mc_anvil::PLAYER_DATA_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else { return (Vec::new(), false) };
    let mut files: Vec<(String, i64)> = Vec::new();
    let mut truncated = false;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(uuid) = name.strip_suffix(".dat") else { continue };
        if uuid::Uuid::parse_str(uuid).is_err() || uuid.len() != 36 {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let mtime =
            meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        if files.len() >= MAX_OFFLINE {
            truncated = true;
            break;
        }
        files.push((uuid.to_ascii_lowercase(), mtime));
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let out = files
        .into_iter()
        .map(|(uuid, mtime)| {
            let name = names.get(&uuid).cloned();
            match read_player(world, &uuid) {
                Ok(c) => {
                    let d = details_from_nbt(&c);
                    json!({"uuid": uuid, "name": name, "last_saved": mtime, "game_mode": d["game_mode"], "dimension": d["dimension"],
                           "pos": d["pos"], "health": d["health"], "xp_level": d["xp_level"], "data_version": d["data_version"]})
                }
                Err(e) => json!({"uuid": uuid, "name": name, "last_saved": mtime, "error": e}),
            }
        })
        .collect();
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_a_26_3_player() {
        // Shape of a real 26.3 `/data get entity` reply (trimmed).
        let snbt = r#"{Pos: [1.5d, 64.0d, -2.25d], Rotation: [90.0f, -10.0f], Dimension: "minecraft:overworld", Health: 17.5f,
            AbsorptionAmount: 0.0f, foodLevel: 18, foodSaturationLevel: 2.5f, XpLevel: 3, XpP: 0.25f, XpTotal: 30, Air: 300s,
            playerGameType: 1, SelectedItemSlot: 2,
            attributes: [{id: "minecraft:max_health", base: 20.0d, modifiers: [{id: "minecraft:x", amount: 4.0d, operation: "add_value"}]}],
            Inventory: [{Slot: 0b, id: "minecraft:diamond_sword", count: 1, components: {"minecraft:damage": 12, "minecraft:enchantments": {"minecraft:sharpness": 5}, "minecraft:custom_name": "Blade"}},
                        {Slot: 9b, id: "minecraft:dirt", count: 64}],
            equipment: {head: {id: "minecraft:iron_helmet", count: 1}, offhand: {id: "minecraft:shield", count: 1}},
            EnderItems: [{Slot: 26b, id: "minecraft:stone", count: 3}],
            active_effects: [{id: "minecraft:speed", amplifier: 1b, duration: 600, ambient: 0b, show_particles: 1b, show_icon: 1b}],
            respawn: {pos: [I; 1, 2, 3], dimension: "minecraft:overworld", yaw: 0.0f, pitch: 0.0f, forced: 1b},
            LastDeathLocation: {pos: [I; -4, 70, 9], dimension: "minecraft:the_nether"}}"#;
        let Tag::Compound(c) = mc_nbt::parse_snbt(snbt).unwrap() else { panic!() };
        let d = details_from_nbt(&c);
        assert_eq!(d["pos"], json!({"x": 1.5, "y": 64.0, "z": -2.25}));
        assert_eq!(d["game_mode"], "creative");
        assert_eq!(d["health"], 17.5);
        assert_eq!(d["max_health"], 24.0);
        assert_eq!(d["food"], 18);
        assert_eq!(d["xp_level"], 3);
        let inv = d["inventory"].as_array().unwrap();
        assert_eq!(inv.len(), 4);
        assert_eq!(inv[0]["id"], "minecraft:diamond_sword");
        assert_eq!(inv[0]["damage"], 12);
        assert_eq!(inv[0]["custom_name"], "Blade");
        assert_eq!(inv[0]["enchantments"][0], json!({"id": "minecraft:sharpness", "level": 5}));
        assert_eq!(inv[2]["slot"], 39, "head = 39");
        assert_eq!(inv[3]["slot"], 40, "offhand = 40");
        assert_eq!(d["ender_chest"][0]["slot"], 26);
        assert_eq!(
            d["effects"][0],
            json!({"effect": "minecraft:speed", "amplifier": 1, "duration": 600, "ambient": false, "particles": true})
        );
        assert_eq!(d["spawn"]["x"], 1);
        assert_eq!(d["spawn"]["forced"], true);
        assert_eq!(d["last_death"]["dimension"], "minecraft:the_nether");
    }

    #[test]
    fn missing_values_are_null_not_invented() {
        let d = details_from_nbt(&Compound::new());
        let Tag::Compound(only_speed) = mc_nbt::parse_snbt(r#"{attributes: [{id: "minecraft:movement_speed", base: 0.1d}]}"#).unwrap()
        else {
            panic!()
        };
        assert_eq!(details_from_nbt(&only_speed)["max_health"], 20.0, "absent attribute = player default");
        for k in ["pos", "health", "food", "game_mode", "max_health", "spawn", "ender_chest"] {
            assert!(d[k].is_null(), "{k}");
        }
    }

    #[test]
    fn legacy_equipment_slots() {
        let Tag::Compound(c) = mc_nbt::parse_snbt(
            r#"{Inventory: [{Slot: 103b, id: "minecraft:iron_helmet", Count: 1b}, {Slot: -106b, id: "minecraft:shield", Count: 1b}]}"#,
        )
        .unwrap() else {
            panic!()
        };
        let d = details_from_nbt(&c);
        assert_eq!(d["inventory"][0]["slot"], 39);
        assert_eq!(d["inventory"][1]["slot"], 40);
    }

    #[test]
    fn offline_listing_reads_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let world = dir.path().join("world");
        let pd = world.join("players/data");
        std::fs::create_dir_all(&pd).unwrap();
        let mut c = Compound::new();
        c.insert("DataVersion".into(), Tag::Int(5023));
        c.insert("playerGameType".into(), Tag::Int(2));
        c.insert("Pos".into(), Tag::List(List::Double(vec![1.0, 2.0, 3.0])));
        let u = "b50ad385-829d-3141-a216-7e7d7539ba7f";
        let mut buf = Vec::new();
        mc_nbt::write_named(&mut buf, "", &Tag::Compound(c));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &buf).unwrap();
        std::fs::write(pd.join(format!("{u}.dat")), gz.finish().unwrap()).unwrap();
        std::fs::write(pd.join("not-a-uuid.dat"), b"x").unwrap();
        std::fs::write(pd.join("0000.dat"), b"x").unwrap();
        let mut names = std::collections::HashMap::new();
        names.insert(u.to_string(), "Notch".to_string());
        let (list, truncated) = list_offline(&world, &names);
        assert!(!truncated);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], "Notch");
        assert_eq!(list[0]["game_mode"], "adventure");
        assert!(read_player(&world, "../../etc/passwd").is_err());
        let before: Vec<_> = std::fs::read_dir(&pd).unwrap().collect();
        // a corrupted file is reported, never copied aside or rewritten
        std::fs::write(pd.join("11111111-1111-1111-1111-111111111111.dat"), b"garbage").unwrap();
        let (list, _) = list_offline(&world, &names);
        assert!(list.iter().any(|v| v["error"].is_string()));
        assert_eq!(std::fs::read_dir(&pd).unwrap().count(), before.len() + 1);
    }
}
