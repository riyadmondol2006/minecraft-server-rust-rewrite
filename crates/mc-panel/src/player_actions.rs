//! Player-management actions (docs/panel-players.md): strict input validation, then a mapping
//! to the mcrs `mcrs:players/*` RPC, to the vanilla management protocol (kick/ban/op/allowlist)
//! or to vanilla console commands for the official server.
//!
//! Every value that ends up in a console command is validated here against a whitelist
//! grammar (names `^[A-Za-z0-9_]{1,16}$`, ids from the `mc-data` registries, finite numbers in
//! vanilla ranges, messages without control characters / `§` / selectors), so a command line
//! can never be extended or split.

use serde_json::{Map, Value, json};

/// Vanilla `GameType` names.
pub const GAME_MODES: [&str; 4] = ["survival", "creative", "adventure", "spectator"];

/// Strict player name for anything that reaches a console command (vanilla Mojang names).
pub fn valid_name(s: &str) -> bool {
    (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `namespace:path` resource location (vanilla `Identifier` charset); a bare path gets
/// `minecraft:`. Returns the qualified id.
pub fn resource_location(s: &str) -> Option<String> {
    if s.is_empty() || s.len() > 128 {
        return None;
    }
    let (ns, path) = match s.split_once(':') {
        Some((n, p)) => (n, p),
        None => ("minecraft", s),
    };
    let ns_ok = !ns.is_empty() && ns.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    let path_ok = !path.is_empty() && path.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'));
    (ns_ok && path_ok).then(|| format!("{ns}:{path}"))
}

/// Item id from the static registry (`minecraft:air` is not an item you can give).
pub fn item_id(s: &str) -> Result<String, String> {
    let id = resource_location(s).ok_or_else(|| format!("invalid item id {s:?}"))?;
    if id == "minecraft:air" || mc_data::registries::ITEM.id_of(&id).is_none() {
        return Err(format!("unknown item {id}"));
    }
    Ok(id)
}

/// Mob effect id from the static registry.
pub fn effect_id(s: &str) -> Result<String, String> {
    let id = resource_location(s).ok_or_else(|| format!("invalid effect id {s:?}"))?;
    if mc_data::registries::MOB_EFFECT.id_of(&id).is_none() {
        return Err(format!("unknown effect {id}"));
    }
    Ok(id)
}

/// Largest count `/give` accepts for an item (vanilla `GiveCommand`: maxStackSize * 100).
pub fn max_give(item: &str) -> i64 {
    mc_data::Item::from_name(item).map(|i| i.max_stack_size() as i64).unwrap_or(64).max(1) * 100
}

/// Human-readable item name derived from the registry id (`minecraft:diamond_sword` →
/// "Diamond Sword").
pub fn humanize(id: &str) -> String {
    let path = id.rsplit(':').next().unwrap_or(id);
    path.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Free text that is shown to players (messages, kick/ban reasons).
fn clean_text(s: &str, what: &str, max: usize) -> Result<String, String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > max {
        return Err(format!("{what} must be 1-{max} characters"));
    }
    if t.chars().any(|c| c.is_control() || c == '§' || c == '\u{2028}' || c == '\u{2029}') {
        return Err(format!("{what} must not contain line breaks, control characters or '§'"));
    }
    Ok(t.to_string())
}

/// vanilla teleport bounds (`TeleportCommand` INVALID_POSITION): |x|,|z| ≤ 3e7, |y| ≤ 2e7.
fn coord(v: &Value, k: &str, limit: f64) -> Result<f64, String> {
    let f = v.get(k).and_then(Value::as_f64).ok_or_else(|| format!("{k} must be a number"))?;
    if !f.is_finite() || f.abs() > limit {
        return Err(format!("{k} must be a finite number within ±{limit}"));
    }
    Ok(f)
}

fn int(v: &Value, k: &str, lo: i64, hi: i64) -> Result<i64, String> {
    let n = match v.get(k) {
        Some(Value::Number(n)) => n.as_i64().ok_or_else(|| format!("{k} must be an integer"))?,
        _ => return Err(format!("{k} must be an integer")),
    };
    if !(lo..=hi).contains(&n) {
        return Err(format!("{k} must be between {lo} and {hi}"));
    }
    Ok(n)
}

fn opt_int(v: &Value, k: &str, lo: i64, hi: i64) -> Result<Option<i64>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => int(v, k, lo, hi).map(Some),
    }
}

fn opt_str<'a>(v: &'a Value, k: &str) -> Result<Option<&'a str>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{k} must be a string")),
    }
}

fn dimension(v: &Value) -> Result<Option<String>, String> {
    match opt_str(v, "dimension")? {
        None => Ok(None),
        Some(d) => resource_location(d).map(Some).ok_or_else(|| format!("invalid dimension {d:?}")),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Teleport {
    Coords { dimension: Option<String>, x: f64, y: f64, z: f64, rot: Option<(f32, f32)> },
    ToPlayer(String),
    Spawn,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Teleport(Teleport),
    Heal,
    Feed,
    GameMode(&'static str),
    Give {
        item: String,
        count: i64,
    },
    Clear {
        item: Option<String>,
        max_count: Option<i64>,
    },
    /// `seconds = None` = infinite.
    EffectGive {
        effect: String,
        seconds: Option<i64>,
        amplifier: i64,
        particles: bool,
    },
    EffectClear,
    Xp {
        set: bool,
        amount: i64,
        levels: bool,
    },
    SpawnPoint {
        dimension: Option<String>,
        x: i64,
        y: i64,
        z: i64,
    },
    Kill,
    Message(String),
    Kick(String),
    Ban {
        reason: Option<String>,
        expires: Option<String>,
    },
    IpBan {
        reason: Option<String>,
    },
    Pardon,
    Op {
        level: i64,
        bypass: bool,
    },
    Deop,
    AllowlistAdd,
    AllowlistRemove,
}

/// Where an action is executed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `mcrs:players/*` (mcrs) or console commands (official server).
    Gameplay,
    /// Vanilla management protocol methods (both server types).
    Management,
}

impl Action {
    /// Parse and validate `{action, params}` from the API.
    pub fn parse(action: &str, p: &Value) -> Result<Action, String> {
        if !(p.is_object() || p.is_null()) {
            return Err("params must be an object".into());
        }
        Ok(match action {
            "teleport" => Action::Teleport(match opt_str(p, "mode")?.unwrap_or("coords") {
                "coords" => {
                    let (x, y, z) = (coord(p, "x", 3.0e7)?, coord(p, "y", 2.0e7)?, coord(p, "z", 3.0e7)?);
                    let rot = match (p.get("yaw").filter(|v| !v.is_null()), p.get("pitch").filter(|v| !v.is_null())) {
                        (None, None) => None,
                        (Some(_), Some(_)) => {
                            let yaw = coord(p, "yaw", 1.0e6)? as f32;
                            let pitch = coord(p, "pitch", 90.0)? as f32;
                            Some((yaw, pitch))
                        }
                        _ => return Err("give both yaw and pitch, or neither".into()),
                    };
                    Teleport::Coords { dimension: dimension(p)?, x, y, z, rot }
                }
                "player" => {
                    let t = opt_str(p, "target")?.ok_or("target player is required")?;
                    if !valid_name(t) {
                        return Err(format!("invalid target player name {t:?}"));
                    }
                    Teleport::ToPlayer(t.to_string())
                }
                "spawn" => Teleport::Spawn,
                m => return Err(format!("unknown teleport mode {m:?} (coords, player, spawn)")),
            }),
            "heal" => Action::Heal,
            "feed" => Action::Feed,
            "gamemode" => {
                let m = opt_str(p, "mode")?.ok_or("mode is required")?;
                let mode = GAME_MODES
                    .iter()
                    .find(|g| g.eq_ignore_ascii_case(m))
                    .ok_or("mode must be survival, creative, adventure or spectator")?;
                Action::GameMode(mode)
            }
            "give" => {
                let item = item_id(opt_str(p, "item")?.ok_or("item is required")?)?;
                let count = opt_int(p, "count", 1, i32::MAX as i64)?.unwrap_or(1);
                let max = max_give(&item);
                if count > max {
                    return Err(format!("count must be between 1 and {max} for {item}"));
                }
                Action::Give { item, count }
            }
            "clear" => {
                let item = opt_str(p, "item")?.map(item_id).transpose()?;
                let max_count = opt_int(p, "max_count", 0, i32::MAX as i64)?;
                Action::Clear { item, max_count }
            }
            "effect_give" => {
                let effect = effect_id(opt_str(p, "effect")?.ok_or("effect is required")?)?;
                let seconds = if p.get("infinite").and_then(Value::as_bool) == Some(true) {
                    None
                } else {
                    Some(opt_int(p, "seconds", 1, 1_000_000)?.unwrap_or(30))
                };
                let amplifier = opt_int(p, "amplifier", 0, 255)?.unwrap_or(0);
                let particles = match p.get("particles") {
                    None | Some(Value::Null) => true,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err("particles must be true or false".into()),
                };
                Action::EffectGive { effect, seconds, amplifier, particles }
            }
            "effect_clear" => Action::EffectClear,
            "xp" => {
                let set = match opt_str(p, "mode")?.unwrap_or("add") {
                    "set" => true,
                    "add" => false,
                    _ => return Err("mode must be set or add".into()),
                };
                let levels = match opt_str(p, "unit")?.unwrap_or("levels") {
                    "levels" => true,
                    "points" => false,
                    _ => return Err("unit must be levels or points".into()),
                };
                let lo = if set { 0 } else { i32::MIN as i64 };
                let amount = int(p, "amount", lo, i32::MAX as i64)?;
                Action::Xp { set, amount, levels }
            }
            "spawnpoint" => {
                let b = |k: &str, lim: i64| int(p, k, -lim, lim);
                Action::SpawnPoint { dimension: dimension(p)?, x: b("x", 30_000_000)?, y: b("y", 20_000_000)?, z: b("z", 30_000_000)? }
            }
            "kill" => Action::Kill,
            "message" => Action::Message(clean_text(opt_str(p, "text")?.unwrap_or(""), "message", 256)?),
            "kick" => Action::Kick(match opt_str(p, "message")? {
                Some(m) => clean_text(m, "kick message", 256)?,
                None => "Kicked by an operator".into(),
            }),
            "ban" => {
                let reason = opt_str(p, "reason")?.map(|r| clean_text(r, "reason", 256)).transpose()?;
                let expires = match opt_str(p, "expires")? {
                    None => None,
                    Some(e) => {
                        let t = chrono::DateTime::parse_from_rfc3339(e)
                            .map_err(|_| "expires must be an ISO-8601 instant, e.g. 2026-12-31T23:59:00Z")?;
                        Some(t.to_rfc3339())
                    }
                };
                Action::Ban { reason, expires }
            }
            "ip_ban" => Action::IpBan { reason: opt_str(p, "reason")?.map(|r| clean_text(r, "reason", 256)).transpose()? },
            "pardon" => Action::Pardon,
            "op" => Action::Op {
                level: opt_int(p, "level", 1, 4)?.unwrap_or(4),
                bypass: p.get("bypass_player_limit").and_then(Value::as_bool).unwrap_or(false),
            },
            "deop" => Action::Deop,
            "allowlist_add" => Action::AllowlistAdd,
            "allowlist_remove" => Action::AllowlistRemove,
            other => return Err(format!("unknown action {other:?}")),
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Action::Teleport(_) => "teleport",
            Action::Heal => "heal",
            Action::Feed => "feed",
            Action::GameMode(_) => "gamemode",
            Action::Give { .. } => "give",
            Action::Clear { .. } => "clear",
            Action::EffectGive { .. } => "effect_give",
            Action::EffectClear => "effect_clear",
            Action::Xp { .. } => "xp",
            Action::SpawnPoint { .. } => "spawnpoint",
            Action::Kill => "kill",
            Action::Message(_) => "message",
            Action::Kick(_) => "kick",
            Action::Ban { .. } => "ban",
            Action::IpBan { .. } => "ip_ban",
            Action::Pardon => "pardon",
            Action::Op { .. } => "op",
            Action::Deop => "deop",
            Action::AllowlistAdd => "allowlist_add",
            Action::AllowlistRemove => "allowlist_remove",
        }
    }

    /// Actions that need an explicit `confirm: true` (also confirmed in the UI).
    pub fn destructive(&self) -> bool {
        matches!(self, Action::Kill | Action::Clear { .. } | Action::Kick(_) | Action::Ban { .. } | Action::IpBan { .. } | Action::Deop)
    }

    pub fn route(&self) -> Route {
        match self {
            Action::Kick(_)
            | Action::Ban { .. }
            | Action::IpBan { .. }
            | Action::Pardon
            | Action::Op { .. }
            | Action::Deop
            | Action::AllowlistAdd
            | Action::AllowlistRemove => Route::Management,
            _ => Route::Gameplay,
        }
    }

    /// Actions the target must be online for.
    pub fn needs_online(&self) -> bool {
        self.route() == Route::Gameplay || matches!(self, Action::Kick(_) | Action::IpBan { .. })
    }

    /// Details recorded in the audit log.
    pub fn audit_details(&self) -> Value {
        match self {
            Action::Teleport(Teleport::Coords { dimension, x, y, z, rot }) => {
                json!({"dimension": dimension, "x": x, "y": y, "z": z, "rot": rot})
            }
            Action::Teleport(Teleport::ToPlayer(t)) => json!({"to_player": t}),
            Action::Teleport(Teleport::Spawn) => json!({"to": "spawn"}),
            Action::GameMode(m) => json!({"mode": m}),
            Action::Give { item, count } => json!({"item": item, "count": count}),
            Action::Clear { item, max_count } => json!({"item": item, "max_count": max_count}),
            Action::EffectGive { effect, seconds, amplifier, particles } => {
                json!({"effect": effect, "seconds": seconds, "amplifier": amplifier, "particles": particles})
            }
            Action::Xp { set, amount, levels } => {
                json!({"mode": if *set {"set"} else {"add"}, "amount": amount, "unit": if *levels {"levels"} else {"points"}})
            }
            Action::SpawnPoint { dimension, x, y, z } => json!({"dimension": dimension, "x": x, "y": y, "z": z}),
            Action::Message(t) => json!({"text": t}),
            Action::Kick(m) => json!({"message": m}),
            Action::Ban { reason, expires } => json!({"reason": reason, "expires": expires}),
            Action::IpBan { reason } => json!({"reason": reason}),
            Action::Op { level, bypass } => json!({"level": level, "bypass_player_limit": bypass}),
            _ => json!({}),
        }
    }

    /// `mcrs:players/*` method and params (gameplay route on mcrs).
    pub fn mcrs_rpc(&self, player: &str) -> Option<(&'static str, Value)> {
        let mut p = Map::new();
        p.insert("player".into(), json!(player));
        let mut put = |k: &str, v: Value| {
            p.insert(k.into(), v);
        };
        let method = match self {
            Action::Teleport(t) => {
                match t {
                    Teleport::Coords { dimension, x, y, z, rot } => {
                        put("x", json!(x));
                        put("y", json!(y));
                        put("z", json!(z));
                        if let Some(d) = dimension {
                            put("dimension", json!(d));
                        }
                        if let Some((yaw, pitch)) = rot {
                            put("yaw", json!(yaw));
                            put("pitch", json!(pitch));
                        }
                    }
                    Teleport::ToPlayer(to) => put("to_player", json!(to)),
                    Teleport::Spawn => put("spawn", json!(true)),
                }
                "mcrs:players/teleport"
            }
            Action::Heal => "mcrs:players/heal",
            Action::Feed => "mcrs:players/feed",
            Action::GameMode(m) => {
                put("mode", json!(m));
                "mcrs:players/gamemode"
            }
            Action::Give { item, count } => {
                put("item", json!(item));
                put("count", json!(count));
                "mcrs:players/give"
            }
            Action::Clear { item, max_count } => {
                if let Some(i) = item {
                    put("item", json!(i));
                }
                if let Some(m) = max_count {
                    put("max_count", json!(m));
                }
                "mcrs:players/clear"
            }
            Action::EffectGive { effect, seconds, amplifier, particles } => {
                put("effect", json!(effect));
                put("seconds", json!(seconds.unwrap_or(-1)));
                put("amplifier", json!(amplifier));
                put("particles", json!(particles));
                "mcrs:players/effects/give"
            }
            Action::EffectClear => "mcrs:players/effects/clear",
            Action::Xp { set, amount, levels } => {
                put("mode", json!(if *set { "set" } else { "add" }));
                put("amount", json!(amount));
                put("unit", json!(if *levels { "levels" } else { "points" }));
                "mcrs:players/xp"
            }
            Action::SpawnPoint { dimension, x, y, z } => {
                put("dimension", json!(dimension.clone().unwrap_or_else(|| "minecraft:overworld".into())));
                put("x", json!(x));
                put("y", json!(y));
                put("z", json!(z));
                "mcrs:players/spawnpoint"
            }
            Action::Kill => "mcrs:players/kill",
            Action::Message(t) => {
                put("text", json!(t));
                "mcrs:players/message"
            }
            _ => return None,
        };
        Some((method, Value::Object(p)))
    }

    /// Vanilla management-protocol call for the management route. `ip` is the player's address
    /// (only needed for IP bans, which the protocol resolves itself from `player`).
    pub fn management_call(&self, player: &Value, source: &str) -> Option<(&'static str, &'static str, Value)> {
        Some(match self {
            Action::Kick(m) => ("minecraft:players/kick", "kick", json!([{"player": player, "message": {"literal": m}}])),
            Action::Ban { reason, expires } => {
                let mut e = json!({"player": player, "source": source});
                if let Some(r) = reason {
                    e["reason"] = json!(r);
                }
                if let Some(x) = expires {
                    e["expires"] = json!(x);
                }
                ("minecraft:bans/add", "add", json!([e]))
            }
            Action::IpBan { reason } => {
                let mut e = json!({"player": player, "source": source});
                if let Some(r) = reason {
                    e["reason"] = json!(r);
                }
                ("minecraft:ip_bans/add", "add", json!([e]))
            }
            Action::Pardon => ("minecraft:bans/remove", "remove", json!([player])),
            Action::Op { level, bypass } => {
                ("minecraft:operators/add", "add", json!([{"player": player, "permissionLevel": level, "bypassesPlayerLimit": bypass}]))
            }
            Action::Deop => ("minecraft:operators/remove", "remove", json!([player])),
            Action::AllowlistAdd => ("minecraft:allowlist/add", "add", json!([player])),
            Action::AllowlistRemove => ("minecraft:allowlist/remove", "remove", json!([player])),
            _ => return None,
        })
    }

    /// Console commands for the official server (gameplay route). `spawn` = world spawn
    /// (dimension, x, y, z) read from level.dat, needed for [`Teleport::Spawn`].
    pub fn java_commands(&self, player: &str, spawn: Option<(&str, [i32; 3])>) -> Result<Vec<JavaCommand>, String> {
        if !valid_name(player) {
            return Err(format!("invalid player name {player:?}"));
        }
        let p = player;
        let one = |command: String, ok: Vec<Expect>, fail: Vec<&'static str>| Ok(vec![JavaCommand { command, ok, fail }]);
        let teleported = |p: &str| vec![Expect::Prefix(format!("Teleported {p} to "))];
        match self {
            Action::Teleport(Teleport::Coords { dimension, x, y, z, rot }) => {
                let dim = dimension.clone().unwrap_or_else(|| "minecraft:overworld".into());
                let mut c = format!("execute in {dim} run tp {p} {} {} {}", num(*x), num(*y), num(*z));
                if let Some((yaw, pitch)) = rot {
                    c.push_str(&format!(" {} {}", num(*yaw as f64), num(*pitch as f64)));
                }
                one(c, teleported(p), vec![])
            }
            Action::Teleport(Teleport::ToPlayer(t)) => {
                if !valid_name(t) {
                    return Err(format!("invalid target player name {t:?}"));
                }
                one(format!("tp {p} {t}"), teleported(p), vec![])
            }
            Action::Teleport(Teleport::Spawn) => {
                let (dim, [x, y, z]) = spawn.ok_or("the world spawn could not be read from level.dat")?;
                let dim = resource_location(dim).ok_or("level.dat has an invalid spawn dimension")?;
                one(format!("execute in {dim} run tp {p} {} {y} {}", num(x as f64 + 0.5), num(z as f64 + 0.5)), teleported(p), vec![])
            }
            // vanilla HealOrHarmMobEffect: heals max(4 << amplifier, 0); amplifier 10 = 4096 HP.
            Action::Heal => one(
                format!("effect give {p} minecraft:instant_health 1 10 true"),
                vec![Expect::Contains(format!(" to {p}"), "Applied effect ")],
                vec!["Unable to apply this effect"],
            ),
            Action::Feed => one(
                format!("effect give {p} minecraft:saturation 1 20 true"),
                vec![Expect::Contains(format!(" to {p}"), "Applied effect ")],
                vec!["Unable to apply this effect"],
            ),
            Action::GameMode(m) => one(format!("gamemode {m} {p}"), vec![Expect::Prefix(format!("Set {p}'s game mode to "))], vec![]),
            Action::Give { item, count } => {
                one(format!("give {p} {item} {count}"), vec![Expect::Contains(format!(" to {p}"), "Gave ")], vec!["Can't give more than"])
            }
            Action::Clear { item, max_count } => {
                let mut c = format!("clear {p}");
                match (item, max_count) {
                    (Some(i), Some(m)) => c.push_str(&format!(" {i} {m}")),
                    (Some(i), None) => c.push_str(&format!(" {i}")),
                    (None, Some(m)) => c.push_str(&format!(" * {m}")),
                    (None, None) => {}
                }
                one(
                    c,
                    vec![Expect::Contains(format!(" from player {p}"), "Removed "), Expect::Contains(format!(" on player {p}"), "Found ")],
                    vec!["No items were found on player"],
                )
            }
            Action::EffectGive { effect, seconds, amplifier, particles } => {
                let secs = seconds.map(|s| s.to_string()).unwrap_or_else(|| "infinite".into());
                one(
                    format!("effect give {p} {effect} {secs} {amplifier} {}", !particles),
                    vec![Expect::Contains(format!(" to {p}"), "Applied effect ")],
                    vec!["Unable to apply this effect"],
                )
            }
            Action::EffectClear => one(
                format!("effect clear {p}"),
                vec![Expect::Prefix(format!("Removed every effect from {p}"))],
                vec!["Target has no effects to remove"],
            ),
            Action::Xp { set, amount, levels } => {
                let c = format!("xp {} {p} {amount} {}", if *set { "set" } else { "add" }, if *levels { "levels" } else { "points" });
                let ok = if *set { Expect::Contains(format!(" on {p}"), "Set ") } else { Expect::Contains(format!(" to {p}"), "Gave ") };
                one(c, vec![ok], vec!["Cannot set experience points above"])
            }
            Action::SpawnPoint { dimension, x, y, z } => {
                let dim = dimension.clone().unwrap_or_else(|| "minecraft:overworld".into());
                one(
                    format!("execute in {dim} run spawnpoint {p} {x} {y} {z}"),
                    vec![Expect::Contains(format!(" for {p}"), "Set spawn point to ")],
                    vec![],
                )
            }
            Action::Kill => one(format!("kill {p}"), vec![Expect::Prefix(format!("Killed {p}"))], vec![]),
            Action::Message(t) => {
                // MessageArgument resolves selectors in console-sent messages: refuse them.
                if has_selector(t) {
                    return Err("message must not contain target selectors (@a, @p, @e, @r, @s, @n) on the official server".into());
                }
                one(format!("tell {p} {t}"), vec![Expect::Prefix(format!("You whisper to {p}: "))], vec![])
            }
            _ => Err("this action is not a console action".into()),
        }
    }
}

/// `@a`, `@p`, `@e`, `@r`, `@s`, `@n` (vanilla `EntitySelectorParser` kinds).
pub fn has_selector(s: &str) -> bool {
    let b = s.as_bytes();
    b.windows(2).any(|w| w[0] == b'@' && matches!(w[1], b'a' | b'p' | b'e' | b'r' | b's' | b'n'))
}

/// Decimal text Brigadier's `DoubleArgumentType` reads back exactly (Rust prints finite f64
/// without exponent and with the shortest round-trip digits).
pub fn num(v: f64) -> String {
    if v == 0.0 { "0".into() } else { format!("{v}") }
}

/// Expected console feedback for a command (matched against the message part of a line).
#[derive(Clone, Debug, PartialEq)]
pub enum Expect {
    /// The message starts with this text.
    Prefix(String),
    /// The message starts with `.1` and contains `.0`.
    Contains(String, &'static str),
}

impl Expect {
    pub fn matches(&self, msg: &str) -> bool {
        match self {
            Expect::Prefix(p) => msg.starts_with(p.as_str()),
            Expect::Contains(c, start) => msg.starts_with(start) && msg.contains(c.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JavaCommand {
    pub command: String,
    pub ok: Vec<Expect>,
    /// Command-specific failure messages (generic ones are in [`GENERIC_FAILURES`]).
    pub fail: Vec<&'static str>,
}

/// vanilla error messages (en_us) that mean the command failed.
pub const GENERIC_FAILURES: &[&str] = &[
    "No player was found",
    "No entity was found",
    "Unknown or incomplete command",
    "Incorrect argument for command",
    "Invalid position for teleport",
    "Unknown dimension",
    "Expected whitespace to end one argument",
    "Invalid ID",
    "Unknown item",
    "Unknown effect",
    "<--[HERE]",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &str, p: Value) -> Result<Action, String> {
        Action::parse(a, &p)
    }

    #[test]
    fn names() {
        assert!(valid_name("Steve"));
        assert!(valid_name("a_b_9"));
        for bad in ["", "Steve Smith", "x;stop", "a\nstop", "abcdefghijklmnopq", "@a", "Ünï", "a-b", "a\u{0}"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn resource_locations() {
        assert_eq!(resource_location("overworld").as_deref(), Some("minecraft:overworld"));
        assert_eq!(resource_location("my_pack:dims/a").as_deref(), Some("my_pack:dims/a"));
        for bad in ["", "Minecraft:x", "a b", "x:y z", "x:y\nstop", ":x", "x:", "x:y;z", "a:b:c"] {
            assert!(resource_location(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn coordinates_must_be_finite_and_in_range() {
        let ok = parse("teleport", json!({"x": 1.5, "y": 64, "z": -3e7})).unwrap();
        assert_eq!(ok, Action::Teleport(Teleport::Coords { dimension: None, x: 1.5, y: 64.0, z: -3e7, rot: None }));
        // serde_json cannot carry NaN/inf as numbers; they arrive as strings or null.
        for bad in [
            json!({"x": "NaN", "y": 0, "z": 0}),
            json!({"x": null, "y": 0, "z": 0}),
            json!({"x": 1, "y": 2.1e7, "z": 0}),
            json!({"x": 3.1e7, "y": 0, "z": 0}),
            json!({"x": "1; stop", "y": 0, "z": 0}),
            json!({"y": 0, "z": 0}),
        ] {
            assert!(parse("teleport", bad.clone()).is_err(), "{bad}");
        }
        assert!(parse("teleport", json!({"x": 0, "y": 0, "z": 0, "yaw": 10})).is_err(), "yaw without pitch");
        assert!(parse("teleport", json!({"x": 0, "y": 0, "z": 0, "yaw": 10, "pitch": 91})).is_err());
        assert!(parse("teleport", json!({"x": 0, "y": 0, "z": 0, "dimension": "minecraft:the_nether run stop"})).is_err());
    }

    #[test]
    fn injection_attempts_are_rejected() {
        assert!(parse("teleport", json!({"mode": "player", "target": "Alex\nstop"})).is_err());
        assert!(parse("teleport", json!({"mode": "player", "target": "@a"})).is_err());
        assert!(parse("give", json!({"item": "minecraft:stone 64\nop Mallory"})).is_err());
        assert!(parse("give", json!({"item": "minecraft:stone{display:{}}"})).is_err());
        assert!(parse("give", json!({"item": "minecraft:not_an_item"})).is_err());
        assert!(parse("give", json!({"item": "minecraft:air"})).is_err());
        assert!(parse("give", json!({"item": "minecraft:diamond", "count": 6401})).is_err(), "64*100 is the vanilla limit");
        assert!(parse("give", json!({"item": "minecraft:diamond_sword", "count": 101})).is_err(), "swords stack to 1");
        assert!(parse("give", json!({"item": "minecraft:diamond", "count": 0})).is_err());
        assert!(parse("give", json!({"item": "minecraft:diamond", "count": 1.5})).is_err());
        assert!(parse("effect_give", json!({"effect": "minecraft:speed 1 1\nstop"})).is_err());
        assert!(parse("effect_give", json!({"effect": "minecraft:speed", "amplifier": 256})).is_err());
        assert!(parse("effect_give", json!({"effect": "minecraft:speed", "seconds": 0})).is_err());
        assert!(parse("gamemode", json!({"mode": "creative survival"})).is_err());
        assert!(parse("message", json!({"text": "hi\nstop"})).is_err());
        assert!(parse("message", json!({"text": "§kmagic"})).is_err());
        assert!(parse("message", json!({"text": "a\u{2028}b"})).is_err());
        assert!(parse("message", json!({"text": ""})).is_err());
        assert!(parse("message", json!({"text": "x".repeat(257)})).is_err());
        assert!(parse("kick", json!({"message": "bye\r\nstop"})).is_err());
        assert!(parse("ban", json!({"expires": "tomorrow"})).is_err());
        assert!(parse("op", json!({"level": 5})).is_err());
        assert!(parse("xp", json!({"mode": "set", "amount": -1})).is_err());
        assert!(parse("spawnpoint", json!({"x": 0.5, "y": 0, "z": 0})).is_err());
        assert!(parse("rm -rf", json!({})).is_err());
        assert!(parse("heal", json!([1])).is_err());
    }

    #[test]
    fn java_commands_are_exact() {
        let cmd = |a: Action| a.java_commands("Steve", Some(("minecraft:overworld", [10, 70, -5]))).unwrap()[0].command.clone();
        assert_eq!(cmd(parse("heal", json!({})).unwrap()), "effect give Steve minecraft:instant_health 1 10 true");
        assert_eq!(cmd(parse("feed", json!({})).unwrap()), "effect give Steve minecraft:saturation 1 20 true");
        assert_eq!(cmd(parse("gamemode", json!({"mode": "Creative"})).unwrap()), "gamemode creative Steve");
        assert_eq!(
            cmd(parse("teleport", json!({"x": 1.5, "y": 64, "z": -0.25, "dimension": "the_nether"})).unwrap()),
            "execute in minecraft:the_nether run tp Steve 1.5 64 -0.25"
        );
        assert_eq!(
            cmd(parse("teleport", json!({"x": 0, "y": 0, "z": 0, "yaw": 90, "pitch": -45.5})).unwrap()),
            "execute in minecraft:overworld run tp Steve 0 0 0 90 -45.5"
        );
        assert_eq!(cmd(parse("teleport", json!({"mode": "player", "target": "Alex"})).unwrap()), "tp Steve Alex");
        assert_eq!(cmd(parse("teleport", json!({"mode": "spawn"})).unwrap()), "execute in minecraft:overworld run tp Steve 10.5 70 -4.5");
        assert_eq!(cmd(parse("give", json!({"item": "diamond", "count": 3})).unwrap()), "give Steve minecraft:diamond 3");
        assert_eq!(cmd(parse("clear", json!({})).unwrap()), "clear Steve");
        assert_eq!(cmd(parse("clear", json!({"max_count": 5})).unwrap()), "clear Steve * 5");
        assert_eq!(cmd(parse("clear", json!({"item": "minecraft:dirt"})).unwrap()), "clear Steve minecraft:dirt");
        assert_eq!(
            cmd(parse("effect_give", json!({"effect": "speed", "seconds": 60, "amplifier": 1, "particles": false})).unwrap()),
            "effect give Steve minecraft:speed 60 1 true"
        );
        assert_eq!(
            cmd(parse("effect_give", json!({"effect": "speed", "infinite": true})).unwrap()),
            "effect give Steve minecraft:speed infinite 0 false"
        );
        assert_eq!(cmd(parse("effect_clear", json!({})).unwrap()), "effect clear Steve");
        assert_eq!(cmd(parse("xp", json!({"mode": "add", "amount": 5, "unit": "levels"})).unwrap()), "xp add Steve 5 levels");
        assert_eq!(cmd(parse("xp", json!({"mode": "set", "amount": 0, "unit": "points"})).unwrap()), "xp set Steve 0 points");
        assert_eq!(
            cmd(parse("spawnpoint", json!({"x": 1, "y": 2, "z": 3})).unwrap()),
            "execute in minecraft:overworld run spawnpoint Steve 1 2 3"
        );
        assert_eq!(cmd(parse("kill", json!({})).unwrap()), "kill Steve");
        assert_eq!(cmd(parse("message", json!({"text": " hello there "})).unwrap()), "tell Steve hello there");
        // selectors in console messages and bad names are refused at command-building time
        assert!(parse("message", json!({"text": "hi @a"})).unwrap().java_commands("Steve", None).is_err());
        assert!(parse("heal", json!({})).unwrap().java_commands("Steve\nstop", None).is_err());
        assert!(parse("teleport", json!({"mode": "spawn"})).unwrap().java_commands("Steve", None).is_err());
        assert!(parse("kick", json!({})).unwrap().java_commands("Steve", None).is_err());
        for a in [
            parse("give", json!({"item": "stone", "count": 64})).unwrap(),
            parse("teleport", json!({"x": -29999999.999, "y": 1e-7, "z": 3e7})).unwrap(),
        ] {
            let c = cmd(a);
            assert!(!c.contains(['\n', '\r', '§']) && !c.contains("e-") && !c.contains("e+"), "{c}");
        }
    }

    #[test]
    fn reply_matching() {
        let a = parse("heal", json!({})).unwrap();
        let c = &a.java_commands("Steve", None).unwrap()[0];
        assert!(c.ok.iter().any(|e| e.matches("Applied effect Instant Health to Steve")));
        assert!(!c.ok.iter().any(|e| e.matches("<Steve> Applied effect Instant Health to Steve")), "chat must not spoof");
        let t = parse("teleport", json!({"mode": "player", "target": "Alex"})).unwrap();
        assert!(t.java_commands("Steve", None).unwrap()[0].ok[0].matches("Teleported Steve to Alex"));
        assert!(!t.java_commands("Steve", None).unwrap()[0].ok[0].matches("Teleported Steven to Alex"));
    }

    #[test]
    fn rpc_shapes() {
        let (m, p) = parse("teleport", json!({"mode": "spawn"})).unwrap().mcrs_rpc("Steve").unwrap();
        assert_eq!(m, "mcrs:players/teleport");
        assert_eq!(p, json!({"player": "Steve", "spawn": true}));
        let (m, p) = parse("effect_give", json!({"effect": "speed", "infinite": true, "amplifier": 2})).unwrap().mcrs_rpc("Steve").unwrap();
        assert_eq!(m, "mcrs:players/effects/give");
        assert_eq!(p["seconds"], -1);
        assert_eq!(p["amplifier"], 2);
        assert!(parse("kick", json!({})).unwrap().mcrs_rpc("Steve").is_none());
        let (m, n, p) = parse("op", json!({"level": 2})).unwrap().management_call(&json!({"name": "Steve"}), "panel:owner").unwrap();
        assert_eq!((m, n), ("minecraft:operators/add", "add"));
        assert_eq!(p[0]["permissionLevel"], 2);
        assert!(parse("kill", json!({})).unwrap().destructive());
        assert!(!parse("heal", json!({})).unwrap().destructive());
    }

    #[test]
    fn humanized_names() {
        assert_eq!(humanize("minecraft:diamond_sword"), "Diamond Sword");
        assert_eq!(humanize("minecraft:tnt"), "Tnt");
        assert!(
            max_give("minecraft:diamond_sword") == 100 && max_give("minecraft:dirt") == 6400 && max_give("minecraft:ender_pearl") == 1600
        );
    }
}
