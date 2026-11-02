//! Admin integration: the handle stored in `Shared::ext` (skins service + runtime), the bridge
//! from async tasks to the tick thread, the `mcrs:players/*` management methods
//! (docs/panel-players.md) and the vanilla actions they share with console commands.
//!
//! Every action runs on the tick thread and has the effect of the equivalent vanilla command.
//! What mcrs cannot do yet (mob effects, experience, death, respawn points, other dimensions)
//! is refused with `not implemented yet: ...` — never reported as done.

use std::sync::Arc;
use std::time::Duration;

use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::Vec3;
// gameplay-architecture: inventory items are crate::item::ItemStack (same field names)
use crate::item::ItemStack;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tracing::info;
use uuid::Uuid;

use super::Game;
use super::player::{HOTBAR_START, OFFHAND_SLOT, Player, wrap_degrees};
use super::skins::Skins;
use crate::config::properties::GameMode;
use crate::shared::{GameMsg, RpcError, Shared};

/// Integration state installed once at startup (`Shared::ext`).
pub struct Ext {
    pub skins: Arc<Skins>,
    /// Runtime used for async work started on the tick thread (skin fetches).
    pub rt: tokio::runtime::Handle,
    /// Last `mcrs:notification/players/updated` payload (sent only when it changes).
    last_players: Mutex<Option<Value>>,
}

impl Ext {
    pub fn new(skins: Arc<Skins>, rt: tokio::runtime::Handle) -> Self {
        Ext { skins, rt, last_players: Mutex::new(None) }
    }
}

/// Install the integration (call once, after the tokio runtime exists).
pub fn install(shared: &Shared, rt: tokio::runtime::Handle) -> anyhow::Result<()> {
    let world_dir = super::world::world_dir(&shared.dir, &shared.props.read().level_name);
    let skins = Skins::load(&shared.dir, &world_dir)?;
    if shared.ext.set(Ext::new(Arc::new(skins), rt)).is_err() {
        anyhow::bail!("admin integration installed twice");
    }
    Ok(())
}

/// Run `f` on the tick thread and wait for its result (async side of the bridge).
pub async fn on_tick<T: Send + 'static>(shared: &Shared, f: impl FnOnce(&mut Game) -> T + Send + 'static) -> Result<T, RpcError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let task: Box<dyn FnOnce(&mut Game) + Send> = Box::new(move |g| {
        let _ = tx.send(f(g));
    });
    shared.to_game.send(GameMsg::Task(task)).map_err(|_| RpcError::internal("server is stopping"))?;
    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(v)) => Ok(v),
        _ => Err(RpcError::internal("timed out waiting for the server thread")),
    }
}

/// Queue `f` on the tick thread without waiting.
pub fn post(shared: &Shared, f: impl FnOnce(&mut Game) + Send + 'static) {
    let _ = shared.to_game.send(GameMsg::Task(Box::new(f)));
}

/// Per-tick work of the integration (hooked into `Game::tick_server`).
pub fn tick(g: &mut Game) {
    super::skins::tick(g);
    if g.tick.is_multiple_of(20) {
        notify_players(g);
    }
}

/// `mcrs:notification/players/updated`: at most once per second, only when something changed
/// and only while a management client is connected.
fn notify_players(g: &Game) {
    let Some(ext) = g.shared.ext.get() else { return };
    if g.shared.notify.receiver_count() == 0 {
        return;
    }
    let players: Vec<Value> = g.players.iter().map(|p| summary_json(g, p)).collect();
    let v = Value::Array(players);
    let mut last = ext.last_players.lock();
    if last.as_ref() == Some(&v) {
        return;
    }
    *last = Some(v.clone());
    drop(last);
    g.shared.notify("mcrs:notification/players/updated", json!({ "players": v }));
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn summary_json(g: &Game, p: &Player) -> Value {
    json!({
        "uuid": p.profile.id.to_string(),
        "name": p.profile.name,
        "op_level": p.op_level,
        "game_mode": p.game_mode.name(),
        "dimension": g.levels[p.level].name,
        "pos": { "x": round2(p.pos.x), "y": round2(p.pos.y), "z": round2(p.pos.z) },
        "health": p.health,
        "max_health": p.combat.living.max_health(),
        "food": p.food,
        "ping_ms": p.latency,
    })
}

// ---- player resolution ------------------------------------------------------------------------

/// Index of an online player given as name (case-insensitive) or UUID.
pub fn find_online(g: &Game, who: &str) -> Option<usize> {
    if let Ok(id) = Uuid::parse_str(who) {
        return g.players.iter().position(|p| p.profile.id == id);
    }
    g.find_player(who)
}

fn str_param<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Value::as_str)
}

fn online_param(g: &Game, params: &Value) -> Result<usize, RpcError> {
    let who = str_param(params, "player").ok_or_else(|| RpcError::invalid_params("missing parameter 'player' (name or uuid)"))?;
    find_online(g, who).ok_or_else(|| RpcError::invalid_params(format!("player {who} is not online")))
}

fn f64_param(params: &Value, name: &str) -> Result<Option<f64>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(f) if f.is_finite() => Ok(Some(f)),
            _ => Err(RpcError::invalid_params(format!("'{name}' must be a finite number"))),
        },
    }
}

fn i64_param(params: &Value, name: &str) -> Result<Option<i64>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_i64().map(Some).ok_or_else(|| RpcError::invalid_params(format!("'{name}' must be an integer"))),
    }
}

fn not_implemented(what: &str) -> RpcError {
    RpcError::internal(format!("not implemented yet: {what}"))
}

// ---- vanilla actions (shared by commands and RPC) -----------------------------------------------

/// vanilla: Attributes.MAX_HEALTH base value (mcrs has no attribute modifiers yet).
pub const MAX_HEALTH: f32 = 20.0;

fn send_health(p: &Player) {
    p.send(&play::SetHealth { health: p.health, food: p.food, saturation: p.saturation });
}

/// vanilla: LivingEntity.heal (via instant_health amplifier 10 = 4096 HP: always to max).
/// Returns false when the player is dead (heal does nothing then).
pub fn heal(p: &mut Player, amount: f32) -> bool {
    if p.health <= 0.0 {
        return false;
    }
    p.health = (p.health + amount).clamp(0.0, MAX_HEALTH);
    send_health(p);
    true
}

/// vanilla: FoodData.eat(food, saturationModifier) → add(food, food * modifier * 2).
pub fn eat(p: &mut Player, food: i32, saturation_modifier: f32) {
    let saturation = food as f32 * saturation_modifier * 2.0;
    p.food = (food + p.food).clamp(0, 20);
    p.saturation = (saturation + p.saturation).clamp(0.0, p.food as f32);
    send_health(p);
}

/// Item of an inventory menu slot in vanilla `Inventory` numbering (0-8 hotbar, 9-35 main,
/// 36 feet, 37 legs, 38 chest, 39 head, 40 offhand). Crafting grid slots map to `None`.
pub fn vanilla_slot(menu: usize) -> Option<i32> {
    match menu {
        36..=44 => Some(menu as i32 - 36),
        9..=35 => Some(menu as i32),
        5..=8 => Some(39 - (menu as i32 - 5)),
        OFFHAND_SLOT => Some(40),
        _ => None,
    }
}

fn max_stack(item: i32) -> i32 {
    mc_data::properties::Item::from_id(item as u32).map(|i| i.max_stack_size() as i32).unwrap_or(64).max(1)
}

/// vanilla: Inventory.getSlotWithRemainingSpace + getFreeSlot order, as menu indices:
/// selected hotbar slot, offhand, then inventory 0..35 (hotbar first).
fn add_order(p: &Player) -> Vec<usize> {
    let mut v = vec![HOTBAR_START + p.selected, OFFHAND_SLOT];
    v.extend((36..45).chain(9..36));
    v
}

/// How many plain `item`s fit into the inventory (vanilla `Inventory.add` capacity).
pub fn capacity(p: &Player, item: i32) -> i64 {
    let max = max_stack(item) as i64;
    let mut n = 0i64;
    for slot in (36..45).chain(9..36).chain(std::iter::once(OFFHAND_SLOT)) {
        let s = &p.inventory[slot];
        if s.is_empty() {
            if slot != OFFHAND_SLOT {
                n += max;
            }
        } else if s.item == item && s.added.is_empty() && s.removed.is_empty() {
            n += (max - s.count as i64).max(0);
        }
    }
    n
}

/// vanilla: GiveCommand loop over `Inventory.add` for `count` plain items: chunks of the max
/// stack size; each chunk goes to a slot with remaining space (selected, offhand, 0..35) else the
/// first free slot (0..35). Returns how many were added (callers check [`capacity`] first;
/// vanilla would drop the rest as an item entity).
pub fn add_items(p: &mut Player, item: i32, count: i32) -> i32 {
    let max = max_stack(item);
    let mut left = count;
    while left > 0 {
        let mut stack = left.min(max);
        left -= stack;
        loop {
            let before = stack;
            let space = add_order(p).into_iter().find(|&s| {
                let st = &p.inventory[s];
                !st.is_empty() && st.item == item && st.added.is_empty() && st.removed.is_empty() && st.count < max
            });
            let Some(slot) = space.or_else(|| (36..45).chain(9..36).find(|&s| p.inventory[s].is_empty())) else { break };
            if p.inventory[slot].is_empty() {
                p.inventory[slot] = ItemStack::new(item, 0);
            }
            let n = (max - p.inventory[slot].count).min(stack);
            p.inventory[slot].count += n;
            stack -= n;
            super::inventory::send_slot(p, slot);
            if stack == 0 || stack >= before {
                break;
            }
        }
        if stack > 0 {
            return count - left - stack;
        }
    }
    count
}

/// vanilla: Inventory.clearOrCountMatchingItems (inventory, then the 2x2 crafting grid).
/// `max < 0` = unlimited, `max == 0` = count only. Returns the number of matching items.
pub fn clear_items(p: &mut Player, item: Option<i32>, max: i32) -> i32 {
    let counting = max == 0;
    let mut total = 0;
    // inventory order: items 0..35 (hotbar = menu 36..44, main = 9..35), equipment 36..40, crafting 1..4
    let order: Vec<usize> = (36..45).chain(9..36).chain([8, 7, 6, 5, OFFHAND_SLOT]).chain(1..5).collect();
    for slot in order {
        let s = &p.inventory[slot];
        if s.is_empty() || item.is_some_and(|i| i != s.item) {
            continue;
        }
        if counting {
            total += s.count;
            continue;
        }
        let take = if max < 0 { s.count } else { s.count.min(max - total) };
        if take <= 0 {
            break;
        }
        total += take;
        let s = &mut p.inventory[slot];
        s.count -= take;
        if s.count <= 0 {
            *s = ItemStack::EMPTY;
        }
        super::inventory::send_slot(p, slot);
        if max >= 0 && total >= max {
            break;
        }
    }
    total
}

/// `/tell` from `from` (vanilla MsgCommand: `msg_command_incoming` to the target).
pub fn whisper(g: &Game, i: usize, from: &str, msg: &str) {
    let incoming = g.shared.data.id("minecraft:chat_type", "minecraft:msg_command_incoming").unwrap_or(0);
    g.players[i].send(&play::DisguisedChat {
        message: Component::text(msg.to_owned()),
        chat_type: play::ChatTypeBound { chat_type: incoming, name: Component::text(from.to_owned()), target: None },
    });
}

/// vanilla: PlayerList.sendLevelInfo (border, clocks, default spawn, chunk-load start, tick
/// rate). Same values as the join sequence (mcrs has no world border state or weather yet).
pub fn send_level_info(g: &Game, i: usize) {
    let p = &g.players[i];
    let max_world_size = g.shared.props.read().max_world_size;
    p.send(&play::InitializeBorder {
        center_x: 0.0,
        center_z: 0.0,
        old_size: 59_999_968.0,
        new_size: 59_999_968.0,
        lerp_time: 0,
        absolute_max_size: max_world_size,
        warning_blocks: 5,
        warning_time: 300,
    });
    p.send(&g.time_packet());
    let s = g.world.spawn;
    p.send(&play::SetDefaultSpawnPosition {
        pos: play::GlobalPos { dimension: "minecraft:overworld".into(), pos: mc_protocol::types::BlockPos::new(s.0, s.1, s.2) },
        yaw: g.world.spawn_yaw,
        pitch: g.world.spawn_pitch,
    });
    p.send(&play::GameEvent { event: play::game_event::LEVEL_CHUNKS_LOAD_START, param: 0.0 });
    p.send(&play::TickingState { tick_rate: 20.0, frozen: false });
    p.send(&play::TickingStep { steps: 0 });
}

/// vanilla teleport bounds (`TeleportCommand.performTeleport` → INVALID_POSITION).
pub fn valid_position(x: f64, y: f64, z: f64) -> bool {
    x.abs() <= 3.0E7 && y.abs() <= 2.0E7 && z.abs() <= 3.0E7
}

// ---- mcrs:players/* --------------------------------------------------------------------------

pub fn rpc(g: &mut Game, method: &str, params: &Value) -> Result<Value, RpcError> {
    let ok = || Ok(json!({ "ok": true }));
    match method {
        "mcrs:players/details" => {
            let filter = str_param(params, "player");
            let list: Vec<Value> = match filter {
                Some(who) => {
                    let i = find_online(g, who).ok_or_else(|| RpcError::invalid_params(format!("player {who} is not online")))?;
                    vec![details_json(g, i)]
                }
                None => (0..g.players.len()).map(|i| details_json(g, i)).collect(),
            };
            Ok(Value::Array(list))
        }
        "mcrs:players/teleport" => teleport(g, params),
        "mcrs:players/heal" => {
            let i = online_param(g, params)?;
            if !heal(&mut g.players[i], 4096.0) {
                return Err(RpcError::invalid_params(format!("{} is dead", g.players[i].profile.name)));
            }
            log_action(g, i, "healed");
            ok()
        }
        "mcrs:players/feed" => {
            let i = online_param(g, params)?;
            // vanilla saturation effect amplifier 20: FoodData.eat(21, 1.0) every tick → full
            eat(&mut g.players[i], 21, 1.0);
            log_action(g, i, "fed");
            ok()
        }
        "mcrs:players/gamemode" => {
            let i = online_param(g, params)?;
            let m = str_param(params, "mode").ok_or_else(|| RpcError::invalid_params("missing parameter 'mode'"))?;
            let mode = ["survival", "creative", "adventure", "spectator"]
                .iter()
                .position(|n| n.eq_ignore_ascii_case(m))
                .and_then(|id| GameMode::from_id(id as i32))
                .ok_or_else(|| RpcError::invalid_params("mode must be survival, creative, adventure or spectator"))?;
            let changed = super::commands::set_game_mode(g, i, mode);
            if changed {
                let mode_c = Component::translatable(format!("gameMode.{}", mode.name()), vec![]);
                g.players[i].system_message(Component::translatable("gameMode.changed", vec![mode_c]));
                log_action(g, i, &format!("game mode set to {}", mode.name()));
            }
            Ok(json!({ "ok": true, "changed": changed }))
        }
        "mcrs:players/give" => give(g, params),
        "mcrs:players/clear" => {
            let i = online_param(g, params)?;
            let item = match str_param(params, "item") {
                Some(s) => Some(item_id(s)?),
                None => None,
            };
            let max = match i64_param(params, "max_count")? {
                Some(m) if !(0..=i32::MAX as i64).contains(&m) => {
                    return Err(RpcError::invalid_params("max_count must be >= 0"));
                }
                Some(m) => m as i32,
                None => -1,
            };
            let n = clear_items(&mut g.players[i], item, max);
            if n == 0 {
                // vanilla: clear.failed.single
                return Err(RpcError::invalid_params(format!("No items were found on player {}", g.players[i].profile.name)));
            }
            log_action(g, i, &format!("cleared {n} items"));
            Ok(json!({ "ok": true, "count": n }))
        }
        "mcrs:players/message" => {
            let i = online_param(g, params)?;
            let text = str_param(params, "text").ok_or_else(|| RpcError::invalid_params("missing parameter 'text'"))?;
            let text = text.trim();
            if text.is_empty() || text.chars().count() > 4096 {
                return Err(RpcError::invalid_params("text must be 1..4096 characters"));
            }
            if text.chars().any(|c| c.is_control() || c == '§') {
                return Err(RpcError::invalid_params("text must not contain control characters or '§'"));
            }
            whisper(g, i, "Server", text);
            info!("You whisper to {}: {text}", g.players[i].profile.name);
            ok()
        }
        // agent A: combat/admin.rs (vanilla command semantics)
        "mcrs:players/effects/give" => {
            let i = online_param(g, params)?;
            let effect = str_param(params, "effect").ok_or_else(|| RpcError::invalid_params("missing parameter 'effect'"))?.to_owned();
            let seconds = i64_param(params, "seconds")?;
            let amplifier = i64_param(params, "amplifier")?.unwrap_or(0);
            let particles = params.get("particles").and_then(Value::as_bool).unwrap_or(true);
            crate::combat::admin::give_effect(g, i, &effect, seconds, amplifier, particles).map_err(RpcError::invalid_params)?;
            log_action(g, i, &format!("given effect {effect}"));
            ok()
        }
        "mcrs:players/effects/clear" => {
            let i = online_param(g, params)?;
            if !crate::combat::admin::clear_effects(g, i) {
                return Err(RpcError::invalid_params(format!("{} has no effects to remove", g.players[i].profile.name)));
            }
            log_action(g, i, "cleared effects");
            ok()
        }
        "mcrs:players/xp" => {
            let i = online_param(g, params)?;
            let set = match str_param(params, "mode") {
                Some("set") => true,
                Some("add") => false,
                _ => return Err(RpcError::invalid_params("'mode' must be set or add")),
            };
            let levels = match str_param(params, "unit") {
                Some("levels") => true,
                Some("points") | None => false,
                _ => return Err(RpcError::invalid_params("'unit' must be levels or points")),
            };
            let amount = i64_param(params, "amount")?.ok_or_else(|| RpcError::invalid_params("missing parameter 'amount'"))?;
            crate::combat::admin::xp(g, i, set, amount, levels).map_err(RpcError::invalid_params)?;
            log_action(g, i, &format!("xp {} {amount} {}", if set { "set" } else { "add" }, if levels { "levels" } else { "points" }));
            ok()
        }
        "mcrs:players/spawnpoint" => {
            let i = online_param(g, params)?;
            let dim = str_param(params, "dimension").unwrap_or("minecraft:overworld").to_owned();
            let c = |k: &str| -> Result<i32, RpcError> {
                i64_param(params, k)?
                    .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                    .ok_or_else(|| RpcError::invalid_params(format!("missing parameter '{k}'")))
            };
            let (x, y, z) = (c("x")?, c("y")?, c("z")?);
            crate::combat::admin::spawnpoint(g, i, &dim, x, y, z).map_err(RpcError::invalid_params)?;
            log_action(g, i, &format!("spawn point set to {x}, {y}, {z} in {dim}"));
            ok()
        }
        "mcrs:players/kill" => {
            let i = online_param(g, params)?;
            crate::combat::admin::kill(g, i).map_err(RpcError::invalid_params)?;
            if i < g.players.len() {
                log_action(g, i, "killed");
            }
            ok()
        }
        _ => Err(RpcError::not_found(format!("Method not found: {method}"))),
    }
}

fn log_action(g: &Game, i: usize, what: &str) {
    info!("[management] {} {what}", g.players[i].profile.name);
}

fn item_id(s: &str) -> Result<i32, RpcError> {
    let name = if s.contains(':') { s.to_owned() } else { format!("minecraft:{s}") };
    let id = mc_data::registries::ITEM.id_of(&name).ok_or_else(|| RpcError::invalid_params(format!("unknown item {s}")))?;
    if name == "minecraft:air" {
        return Err(RpcError::invalid_params("cannot give air"));
    }
    Ok(id as i32)
}

fn give(g: &mut Game, params: &Value) -> Result<Value, RpcError> {
    let i = online_param(g, params)?;
    let item_s = str_param(params, "item").ok_or_else(|| RpcError::invalid_params("missing parameter 'item'"))?;
    let item = item_id(item_s)?;
    match params.get("components") {
        None | Some(Value::Null) => {}
        Some(Value::Object(o)) if o.is_empty() => {}
        Some(Value::Array(a)) if a.is_empty() => {}
        Some(_) => return Err(not_implemented("item components in give")),
    }
    let count = i64_param(params, "count")?.unwrap_or(1);
    let max_allowed = max_stack(item) as i64 * 100;
    if count < 1 {
        return Err(RpcError::invalid_params("count must be >= 1"));
    }
    if count > max_allowed {
        // vanilla: commands.give.failed.toomanyitems
        return Err(RpcError::invalid_params(format!("Can't give more than {max_allowed} of {item_s}")));
    }
    if capacity(&g.players[i], item) < count {
        // vanilla drops what does not fit as an item entity; mcrs has no item entities yet
        return Err(not_implemented("dropping items that do not fit into the inventory (inventory too full)"));
    }
    let added = add_items(&mut g.players[i], item, count as i32);
    log_action(g, i, &format!("was given {added} [{item_s}]"));
    Ok(json!({ "ok": true, "count": added }))
}

fn teleport(g: &mut Game, params: &Value) -> Result<Value, RpcError> {
    let i = online_param(g, params)?;
    let cur_level = g.players[i].level;
    let (yaw, pitch) = (f64_param(params, "yaw")?, f64_param(params, "pitch")?);
    let (pos, mut yr, mut xr, dest_level) = if let Some(to) = str_param(params, "to_player") {
        let t = find_online(g, to).ok_or_else(|| RpcError::invalid_params(format!("player {to} is not online")))?;
        let tp = &g.players[t];
        (tp.pos, tp.y_rot, tp.x_rot, tp.level)
    } else if params.get("spawn").and_then(Value::as_bool) == Some(true) {
        let s = g.world.spawn;
        (Vec3::new(s.0 as f64 + 0.5, s.1 as f64, s.2 as f64 + 0.5), g.world.spawn_yaw, g.world.spawn_pitch, 0)
    } else {
        let (x, y, z) = (f64_param(params, "x")?, f64_param(params, "y")?, f64_param(params, "z")?);
        let (Some(x), Some(y), Some(z)) = (x, y, z) else {
            return Err(RpcError::invalid_params("give x, y and z, or to_player, or spawn: true"));
        };
        let level = match str_param(params, "dimension") {
            None => cur_level,
            Some(d) => {
                let d = if d.contains(':') { d.to_owned() } else { format!("minecraft:{d}") };
                g.levels.iter().position(|l| l.name == d).ok_or_else(|| {
                    if g.shared.data.dimension_types.contains_key(&d) {
                        not_implemented(&format!("dimension {d} (only loaded dimensions are available)"))
                    } else {
                        RpcError::invalid_params(format!("unknown dimension {d}"))
                    }
                })?
            }
        };
        let p = &g.players[i];
        (Vec3::new(x, y, z), p.y_rot, p.x_rot, level)
    };
    if let Some(y) = yaw {
        yr = wrap_degrees(y as f32);
    }
    if let Some(p) = pitch {
        xr = wrap_degrees(p as f32).clamp(-90.0, 90.0);
    }
    if !valid_position(pos.x, pos.y, pos.z) {
        return Err(RpcError::invalid_params("Invalid position for teleport"));
    }
    if dest_level != cur_level {
        // same path as `/execute in <dimension> run tp` (vanilla ServerPlayer.teleport(TeleportTransition))
        if crate::entity::riding::player_vehicle(&g.ctx(cur_level), i).is_some() {
            crate::entity::riding::player_stop_riding(&mut g.ctx(cur_level), i);
        }
        g.change_dimension(i, dest_level, pos, yr, xr);
    } else {
        let tick = g.tick;
        g.players[i].teleport(tick, pos, yr, xr);
        g.update_view(i);
    }
    let dim = g.levels[dest_level].name.clone();
    log_action(g, i, &format!("teleported to {:.2}, {:.2}, {:.2} in {dim}", pos.x, pos.y, pos.z));
    Ok(json!({ "ok": true }))
}

fn details_json(g: &Game, i: usize) -> Value {
    let p = &g.players[i];
    let mut v = summary_json(g, p);
    let o = v.as_object_mut().expect("object");
    o.insert("rot".into(), json!({ "yaw": p.y_rot, "pitch": p.x_rot }));
    o.insert("saturation".into(), json!(p.saturation));
    o.insert("session_seconds".into(), json!(p.joined_at.elapsed().as_secs()));
    let inv: Vec<Value> = (0..p.inventory.len())
        .filter_map(|m| {
            let s = &p.inventory[m];
            let slot = vanilla_slot(m)?;
            (!s.is_empty()).then(|| item_json(slot, s))
        })
        .collect();
    o.insert("inventory".into(), Value::Array(inv));
    o.insert("selected_slot".into(), json!(p.selected));
    // What mcrs does not model yet is reported as null and listed in `unsupported`
    // (never as invented values).
    // agent A: xp, effects, respawn point, last death location, max health, absorption, air
    for (k, val) in crate::combat::admin::details(g, i) {
        o.insert(k.into(), val);
    }
    o.insert("ender_chest".into(), Value::Null);
    o.insert("unsupported".into(), json!(["ender_chest"]));
    let skin = super::skins::current_textures(&p.profile)
        .and_then(|t| mc_skins::decode_textures(&t))
        .map(|t| json!({ "url": t.skin_url, "model": t.model.as_str() }));
    o.insert("skin".into(), skin.unwrap_or(Value::Null));
    v
}

fn item_json(slot: i32, s: &ItemStack) -> Value {
    let id = mc_data::registries::ITEM.name_of(s.item as u32).unwrap_or("minecraft:air");
    let comp = |t: i32| mc_data::registries::DATA_COMPONENT_TYPE.name_of(t as u32).unwrap_or("?").to_owned();
    // Component values are kept as opaque network bytes; only their types are reported.
    let components: Vec<String> = s.added.iter().map(|c| comp(c.type_id)).collect();
    let removed: Vec<String> = s.removed.iter().map(|t| comp(*t)).collect();
    json!({ "slot": slot, "id": id, "count": s.count, "components": components, "removed_components": removed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_mapping_matches_vanilla_inventory() {
        assert_eq!(vanilla_slot(36), Some(0));
        assert_eq!(vanilla_slot(44), Some(8));
        assert_eq!(vanilla_slot(9), Some(9));
        assert_eq!(vanilla_slot(35), Some(35));
        assert_eq!(vanilla_slot(8), Some(36)); // feet
        assert_eq!(vanilla_slot(5), Some(39)); // head
        assert_eq!(vanilla_slot(45), Some(40)); // offhand
        assert_eq!(vanilla_slot(0), None);
        assert_eq!(vanilla_slot(1), None);
    }

    #[test]
    fn positions() {
        assert!(valid_position(3.0E7, -2.0E7, 0.0));
        assert!(!valid_position(3.0E7 + 1.0, 0.0, 0.0));
    }
}
