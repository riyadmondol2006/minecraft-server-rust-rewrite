//! Play-phase packet handlers (vanilla `ServerGamePacketListenerImpl`, `ServerPlayerGameMode`).

use std::time::Instant;

use mc_data::properties::Item;
use mc_data::{Block, BlockState};
use mc_protocol::Component;
use mc_protocol::packets::play::{self, Serverbound as Sb, player_action};
use mc_protocol::types::{BlockPos, Direction, Vec3};
use tracing::{debug, info, warn};

use super::player::{HOTBAR_START, OFFHAND_SLOT, floor, wrap_degrees};
use super::{Game, commands, inventory};
use crate::config::properties::GameMode;

pub fn handle_packet(g: &mut Game, i: usize, packet: Sb) {
    match packet {
        Sb::KeepAlivePlay(k) => {
            let p = &mut g.players[i];
            // vanilla: handleKeepAlive
            if p.keepalive_pending && k.id == p.keepalive_challenge {
                let t = p.keepalive_time.elapsed().as_millis() as i32;
                p.latency = (p.latency * 3 + t) / 4;
                p.keepalive_pending = false;
            } else {
                kick(g, i, Component::translatable("disconnect.timeout", vec![]));
            }
        }
        Sb::AcceptTeleportation(a) => accept_teleport(g, i, a),
        Sb::MovePlayerPos(m) => movement(g, i, Some((m.x, m.y, m.z)), None, m.flags),
        Sb::MovePlayerPosRot(m) => movement(g, i, Some((m.x, m.y, m.z)), Some((m.y_rot, m.x_rot)), m.flags),
        Sb::MovePlayerRot(m) => movement(g, i, None, Some((m.y_rot, m.x_rot)), m.flags),
        Sb::MovePlayerStatusOnly(m) => movement(g, i, None, None, m.flags),
        Sb::PlayerLoaded(_) => g.players[i].client_loaded = true,
        Sb::ChunkBatchReceived(c) => g.players[i].sender.on_batch_received(c.desired_chunks_per_tick),
        Sb::ClientTickEnd(_) => {}
        Sb::ClientInformationPlay(c) => {
            let p = &mut g.players[i];
            let skin_changed = p.info.model_customisation != c.info.model_customisation || p.info.main_hand != c.info.main_hand;
            p.info = c.info;
            if skin_changed {
                p.sync.dirty_data = true;
            }
            g.update_view(i);
        }
        Sb::Chat(c) => chat(g, i, &c.message),
        Sb::ChatCommand(c) => command(g, i, &c.command),
        Sb::ChatCommandSigned(c) => command(g, i, &c.command),
        Sb::ChatAck(_) | Sb::ChatSessionUpdate(_) => {}
        Sb::PlayerAction(a) => player_action(g, i, a),
        Sb::UseItemOn(u) => use_item_on(g, i, u),
        Sb::UseItem(u) => {
            g.players[i].ack_sequence = g.players[i].ack_sequence.max(u.sequence);
            g.players[i].last_action = Instant::now();
        }
        Sb::SetCarriedItem(s) => {
            // vanilla: handleSetCarriedItem — 0..=8 else log and ignore
            if (0..9).contains(&s.slot) {
                g.players[i].selected = s.slot as usize;
                g.players[i].last_action = Instant::now();
                let held = g.players[i].held_item().clone();
                let id = g.players[i].entity_id;
                g.send_to_trackers(i, &play::SetEquipment { id, slots: vec![(0, held)] });
            } else {
                warn!("{} tried to set an invalid carried item", g.players[i].profile.name);
            }
        }
        Sb::SetCreativeModeSlot(s) => {
            // vanilla: handleSetCreativeModeSlot
            let p = &mut g.players[i];
            if p.game_mode != GameMode::Creative {
                return;
            }
            let valid_item = s.item.is_empty() || s.item.count <= max_stack(s.item.item);
            if (1..=45).contains(&s.slot) && valid_item {
                p.inventory[s.slot as usize] = s.item;
                let slot = s.slot as usize;
                if slot == HOTBAR_START + p.selected {
                    let held = p.inventory[slot].clone();
                    let id = p.entity_id;
                    g.send_to_trackers(i, &play::SetEquipment { id, slots: vec![(0, held)] });
                }
            }
        }
        Sb::PlayerCommand(c) => {
            let p = &mut g.players[i];
            p.last_action = Instant::now();
            match c.action {
                1 => p.sprinting = true,
                2 => p.sprinting = false,
                _ => {}
            }
            p.sync.dirty_data = true;
        }
        Sb::PlayerInput(inp) => {
            let p = &mut g.players[i];
            let shift = inp.flags & 32 != 0;
            if p.client_loaded {
                p.last_action = Instant::now();
                if p.sneaking != shift {
                    p.sneaking = shift;
                    p.sync.dirty_data = true;
                }
            }
        }
        Sb::PlayerAbilitiesS(a) => {
            // vanilla: handlePlayerAbilities — flying only if allowed
            let p = &mut g.players[i];
            p.abilities.flying = a.flags & 2 != 0 && p.abilities.may_fly;
        }
        Sb::Punch(_) => {
            g.players[i].last_action = Instant::now();
            let id = g.players[i].entity_id;
            g.send_to_trackers(
                i,
                &play::SwingAnimation { id, hand: mc_protocol::types::Hand::Main, kind: 1, duration: 6 },
            );
        }
        Sb::ContainerClose(_) => {}
        Sb::ClientCommand(_) => {}
        Sb::CommandSuggestion(_) => {}
        Sb::PickItemFromBlock(_) => {}
        Sb::PingRequestPlay(p) => g.players[i].send(&play::PongResponsePlay { time: p.time }),
        Sb::PongPlay(_) => {}
        Sb::CustomPayloadPlay(_) => {}
        Sb::ConfigurationAcknowledged(_) => {
            // We never send start_configuration, so this is a protocol violation.
            kick(g, i, Component::translatable("multiplayer.disconnect.invalid_packet", vec![]));
        }
        Sb::Attack(_) | Sb::Interact(_) | Sb::ChangeGameModeS(_) => {}
        Sb::Unhandled(id) => {
            let name = mc_data::packets::play::serverbound::NAMES.get(id as usize).copied().unwrap_or("?");
            if name == "minecraft:container_click" {
                // Survival inventory clicks are not implemented: resync the client's view.
                inventory::send_all(&mut g.players[i]);
            } else {
                debug!("unhandled packet {name} from {}", g.players[i].profile.name);
            }
        }
    }
}

fn kick(g: &mut Game, i: usize, reason: Component) {
    g.players[i].out.disconnect(reason.clone());
    g.remove_player(i, &reason.to_plain());
}

fn max_stack(item: i32) -> i32 {
    Item::from_id(item as u32).map(|i| i.max_stack_size() as i32).unwrap_or(64).max(1)
}

// ---- movement ------------------------------------------------------------------------------

fn accept_teleport(g: &mut Game, i: usize, a: play::AcceptTeleportation) {
    let p = &mut g.players[i];
    if a.id != p.teleport_id {
        return;
    }
    let Some(target) = p.awaiting_teleport else {
        kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
        return;
    };
    if a.x.is_nan() || a.y.is_nan() || a.z.is_nan() || !a.y_rot.is_finite() || !a.x_rot.is_finite() {
        kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
        return;
    }
    p.pos = target;
    p.last_good = target;
    p.first_good = target;
    p.awaiting_teleport = None;
    p.y_rot = wrap_degrees(a.y_rot);
    p.x_rot = wrap_degrees(a.x_rot);
}

/// vanilla: handleMovePlayer / handlePlayerPositionChange. Collision checks against the world
/// are not implemented ("moved wrongly"); speed and validity checks are.
fn movement(g: &mut Game, i: usize, pos: Option<(f64, f64, f64)>, rot: Option<(f32, f32)>, flags: u8) {
    let check_movement = g.world.rules.bool("minecraft:player_movement_check");
    let p = &mut g.players[i];
    let (x, y, z) = pos.unwrap_or((p.pos.x, p.pos.y, p.pos.z));
    let (yr, xr) = rot.unwrap_or((p.y_rot, p.x_rot));
    if x.is_nan() || y.is_nan() || z.is_nan() || !yr.is_finite() || !xr.is_finite() {
        kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
        return;
    }
    if pos.is_some() {
        if p.received_position_this_tick {
            kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
            return;
        }
        p.received_position_this_tick = true;
    }
    if !p.client_loaded {
        return;
    }
    if p.awaiting_teleport.is_some() {
        p.y_rot = wrap_degrees(yr);
        p.x_rot = wrap_degrees(xr);
        return;
    }
    let tx = x.clamp(-3.0E7, 3.0E7);
    let ty = y.clamp(-2.0E7, 2.0E7);
    let tz = z.clamp(-3.0E7, 3.0E7);
    p.move_packets += 1;
    let mut delta_packets = p.move_packets - p.known_move_packets;
    if delta_packets > 5 {
        delta_packets = 1;
    }
    let (dx, dy, dz) = (tx - p.first_good.x, ty - p.first_good.y, tz - p.first_good.z);
    let moved = dx * dx + dy * dy + dz * dz;
    // vanilla: "moved too quickly" (expected delta movement is ~0 for a server without physics)
    let limit = if p.game_mode == GameMode::Spectator || !check_movement { f64::INFINITY } else { 100.0 * delta_packets as f64 };
    if moved > limit {
        warn!("{} moved too quickly! {dx},{dy},{dz}", p.profile.name);
        let (pp, a, b) = (p.pos, p.y_rot, p.x_rot);
        let tick = g.tick;
        g.players[i].teleport(tick, pp, a, b);
        return;
    }
    let old_chunk = p.chunk_pos();
    p.pos = Vec3::new(tx, ty, tz);
    p.y_rot = wrap_degrees(yr);
    p.x_rot = wrap_degrees(xr);
    p.on_ground = flags & 1 != 0;
    p.last_good = p.pos;
    p.first_good = p.pos;
    if pos.is_some() {
        p.last_action = Instant::now();
    }
    if p.chunk_pos() != old_chunk {
        g.update_view(i);
    }
}

// ---- digging -----------------------------------------------------------------------------

/// Tool component of an item (vanilla `minecraft:tool`) parsed from the extracted JSON.
struct ToolRule {
    blocks: serde_json::Value,
    speed: Option<f32>,
    correct: Option<bool>,
}

fn tool_rules(item: i32) -> Option<(Vec<ToolRule>, f32, bool)> {
    let props = Item::from_id(item as u32)?.properties();
    let v: serde_json::Value = serde_json::from_str(props.components_json).ok()?;
    let tool = v.get("minecraft:tool")?;
    let rules = tool
        .get("rules")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .map(|r| ToolRule {
                    blocks: r.get("blocks").cloned().unwrap_or(serde_json::Value::Null),
                    speed: r.get("speed").and_then(|s| s.as_f64()).map(|s| s as f32),
                    correct: r.get("correct_for_drops").and_then(|c| c.as_bool()),
                })
                .collect()
        })
        .unwrap_or_default();
    let default_speed = tool.get("default_mining_speed").and_then(|s| s.as_f64()).unwrap_or(1.0) as f32;
    let creative_ok = tool.get("can_destroy_blocks_in_creative").and_then(|c| c.as_bool()).unwrap_or(true);
    Some((rules, default_speed, creative_ok))
}

fn rule_matches(g: &Game, blocks: &serde_json::Value, b: Block) -> bool {
    let name = b.name();
    match blocks {
        serde_json::Value::String(s) if s.starts_with('#') => g.shared.data.block_in_tag(s, b.0),
        serde_json::Value::String(s) => mc_registry::qualified(s) == name,
        serde_json::Value::Array(a) => a.iter().any(|e| e.as_str().is_some_and(|s| mc_registry::qualified(s) == name)),
        _ => false,
    }
}

/// vanilla: BlockBehaviour.getDestroyProgress (without enchantments/effects/attributes).
fn destroy_progress(g: &Game, i: usize, state: BlockState) -> f32 {
    let hardness = state.hardness();
    if hardness < 0.0 {
        return 0.0;
    }
    let p = &g.players[i];
    let held = p.held_item();
    let (mut speed, mut correct) = (1.0f32, !state.physical().correct_tool);
    if !held.is_empty()
        && let Some((rules, default_speed, _)) = tool_rules(held.item) {
            speed = default_speed;
            let b = state.block();
            if let Some(r) = rules.iter().find(|r| r.speed.is_some() && rule_matches(g, &r.blocks, b)) {
                speed = r.speed.unwrap_or(1.0);
            }
            if state.physical().correct_tool
                && let Some(r) = rules.iter().find(|r| r.correct.is_some() && rule_matches(g, &r.blocks, b)) {
                    correct = r.correct.unwrap_or(false);
                }
        }
    // vanilla: Player.getDestroySpeed — airborne miners are 5x slower
    if !p.on_ground {
        speed /= 5.0;
    }
    if hardness == 0.0 {
        return 1.0;
    }
    speed / hardness / if correct { 30.0 } else { 100.0 }
}

/// vanilla: DedicatedServer.isUnderSpawnProtection
fn under_spawn_protection(g: &Game, i: usize, pos: BlockPos) -> bool {
    let radius = g.shared.props.read().spawn_protection;
    let lists = g.shared.lists.lock();
    if g.players[i].level != 0 || lists.ops.entries.is_empty() || lists.ops.get(&g.players[i].profile.id).is_some() || radius <= 0 {
        return false;
    }
    let (sx, _, sz) = g.world.spawn;
    (pos.x - sx).abs().max((pos.z - sz).abs()) <= radius
}

fn may_build(g: &Game, i: usize, pos: BlockPos) -> bool {
    let p = &g.players[i];
    p.abilities.may_build && !under_spawn_protection(g, i, pos)
}

fn resync_block(g: &Game, i: usize, pos: BlockPos) {
    let li = g.players[i].level;
    if let Some(s) = g.levels[li].get_block(pos.x, pos.y, pos.z) {
        g.players[i].send(&play::BlockUpdate { pos, state: s.0 as i32 });
    }
}

/// vanilla: ServerPlayerGameMode.handleBlockBreakAction (+ drops: not implemented).
fn player_action(g: &mut Game, i: usize, a: play::PlayerAction) {
    if !g.players[i].client_loaded {
        return;
    }
    g.players[i].last_action = Instant::now();
    match a.action {
        player_action::START_DESTROY_BLOCK | player_action::ABORT_DESTROY_BLOCK | player_action::STOP_DESTROY_BLOCK => {}
        player_action::SWAP_ITEM_WITH_OFFHAND => {
            let p = &mut g.players[i];
            let held = HOTBAR_START + p.selected;
            p.inventory.swap(held, OFFHAND_SLOT);
            inventory::send_slot(p, held);
            inventory::send_slot(p, OFFHAND_SLOT);
            return;
        }
        player_action::DROP_ITEM | player_action::DROP_ALL_ITEMS => {
            // Item entities are not implemented: keep the item and resync the client.
            inventory::send_all(&mut g.players[i]);
            return;
        }
        _ => return,
    }
    let pos = a.pos;
    g.players[i].ack_sequence = g.players[i].ack_sequence.max(a.sequence);
    let li = g.players[i].level;
    let Some(state) = g.levels[li].get_block(pos.x, pos.y, pos.z) else { return };
    // vanilla: isWithinBlockInteractionRange(pos, 1.0)
    if !g.players[i].within_block_range(pos.x, pos.y, pos.z, 1.0) {
        resync_block(g, i, pos);
        return;
    }
    match a.action {
        player_action::START_DESTROY_BLOCK => {
            if !may_build(g, i, pos) || g.players[i].game_mode == GameMode::Spectator {
                resync_block(g, i, pos);
                return;
            }
            if g.players[i].game_mode == GameMode::Creative {
                let held = g.players[i].held_item().clone();
                let ok = held.is_empty() || tool_rules(held.item).map(|(_, _, c)| c).unwrap_or(true);
                if ok {
                    destroy_block(g, i, pos, state);
                } else {
                    resync_block(g, i, pos);
                }
                return;
            }
            if state.is_air() {
                return;
            }
            let progress = destroy_progress(g, i, state);
            if progress >= 1.0 {
                destroy_block(g, i, pos, state);
            } else {
                let tick = g.tick;
                g.players[i].digging = Some(super::player::Digging { pos, start_tick: tick });
            }
        }
        player_action::STOP_DESTROY_BLOCK => {
            let Some(d) = g.players[i].digging.take() else {
                resync_block(g, i, pos);
                return;
            };
            if d.pos != pos || state.is_air() {
                resync_block(g, i, pos);
                return;
            }
            let ticks = (g.tick - d.start_tick) as f32;
            // vanilla: progress * (ticksSpentDestroying + 1) >= 0.7
            if destroy_progress(g, i, state) * (ticks + 1.0) >= 0.7 {
                destroy_block(g, i, pos, state);
            } else {
                resync_block(g, i, pos);
            }
        }
        player_action::ABORT_DESTROY_BLOCK => {
            g.players[i].digging = None;
        }
        _ => {}
    }
}

fn destroy_block(g: &mut Game, i: usize, pos: BlockPos, state: BlockState) {
    let li = g.players[i].level;
    // Double blocks (doors, tall plants, beds) take their other half with them.
    let other = double_block_other_half(pos, state);
    if g.set_block(li, pos.x, pos.y, pos.z, BlockState::AIR).is_none() {
        return;
    }
    if let Some(o) = other
        && let Some(os) = g.levels[li].get_block(o.x, o.y, o.z)
            && os.block() == state.block() {
                g.set_block(li, o.x, o.y, o.z, BlockState::AIR);
            }
    // vanilla: level.levelEvent(player, 2001, pos, Block.getId(state)) → everyone else nearby
    let ev = play::LevelEvent { kind: 2001, pos, data: state.0 as i32, global: false };
    for v in g.chunk_viewers(li, mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4)) {
        if v != i {
            g.players[v].send(&ev);
        }
    }
}

fn double_block_other_half(pos: BlockPos, s: BlockState) -> Option<BlockPos> {
    match s.get("half") {
        Some("lower") if s.get("hinge").is_some() || s.block().name().starts_with("minecraft:tall") || is_double_plant(s) => {
            Some(BlockPos::new(pos.x, pos.y + 1, pos.z))
        }
        Some("upper") => Some(BlockPos::new(pos.x, pos.y - 1, pos.z)),
        _ => None,
    }
}

fn is_double_plant(s: BlockState) -> bool {
    s.block().properties().any(|p| p.name == "half") && s.get("half").is_some_and(|h| h == "lower" || h == "upper")
}

// ---- placing / using -----------------------------------------------------------------------

fn horizontal_facing(y_rot: f32) -> Direction {
    // vanilla: Direction.fromYRot — 2D data value floor(yRot/90 + 0.5) & 3 (S, W, N, E)
    match (floor((y_rot as f64) / 90.0 + 0.5) & 3) as u8 {
        0 => Direction::South,
        1 => Direction::West,
        2 => Direction::North,
        _ => Direction::East,
    }
}

/// vanilla: Direction.orderedByNearest(entity)[0]
fn nearest_looking(y_rot: f32, x_rot: f32) -> Direction {
    let (yr, xr) = ((y_rot as f64).to_radians(), (x_rot as f64).to_radians());
    let x = -yr.sin() * xr.cos();
    let y = -xr.sin();
    let z = yr.cos() * xr.cos();
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    if ax >= ay && ax >= az {
        if x > 0.0 { Direction::East } else { Direction::West }
    } else if ay >= az {
        if y > 0.0 { Direction::Up } else { Direction::Down }
    } else if z > 0.0 {
        Direction::South
    } else {
        Direction::North
    }
}

/// Placement state for a block item (common vanilla `getStateForPlacement` rules: axis, facing,
/// half/type, waterlogged; doors/tall plants also place their upper half).
fn placement_state(block: Block, face: Direction, cursor_y: f32, y_rot: f32, x_rot: f32, replacing: BlockState) -> BlockState {
    let mut s = block.default_state();
    let name = block.name();
    let has = |p: &str| block.properties().any(|d| d.name == p);
    if has("axis") {
        let axis = match face {
            Direction::Up | Direction::Down => "y",
            Direction::North | Direction::South => "z",
            _ => "x",
        };
        s = s.with("axis", axis).unwrap_or(s);
    }
    if has("facing") {
        let six = block.properties().find(|d| d.name == "facing").is_some_and(|d| d.values.contains(&"up"));
        let dir = if six {
            if name == "minecraft:observer" { nearest_looking(y_rot, x_rot) } else { nearest_looking(y_rot, x_rot).opposite() }
        } else if name.ends_with("_stairs") || name.ends_with("_door") || name.ends_with("_fence_gate") || name.ends_with("_trapdoor") {
            horizontal_facing(y_rot)
        } else {
            horizontal_facing(y_rot).opposite()
        };
        s = s.with("facing", dir.name()).unwrap_or(s);
    }
    let top = face == Direction::Down || (face != Direction::Up && cursor_y > 0.5);
    if has("half") && (name.ends_with("_stairs") || name.ends_with("_trapdoor")) {
        s = s.with("half", if top { "top" } else { "bottom" }).unwrap_or(s);
    }
    if name.ends_with("_slab") {
        s = s.with("type", if top { "top" } else { "bottom" }).unwrap_or(s);
    }
    if has("waterlogged") {
        let water = replacing.block().name() == "minecraft:water" && replacing.get("level") == Some("0");
        s = s.with("waterlogged", if water { "true" } else { "false" }).unwrap_or(s);
    }
    s
}

/// Toggle simple interactive blocks (doors, trapdoors, fence gates, levers). Returns true if used.
fn try_use_block(g: &mut Game, i: usize, pos: BlockPos, state: BlockState) -> bool {
    let name = state.block().name();
    let li = g.players[i].level;
    let toggles_open = (name.ends_with("_door") || name.ends_with("_trapdoor") || name.ends_with("_fence_gate"))
        && !name.contains("iron");
    if toggles_open {
        let open = if state.get("open") == Some("true") { "false" } else { "true" };
        let Some(ns) = state.with("open", open) else { return false };
        g.set_block(li, pos.x, pos.y, pos.z, ns);
        if let Some(o) = double_block_other_half(pos, state)
            && let Some(os) = g.levels[li].get_block(o.x, o.y, o.z)
                && os.block() == state.block()
                    && let Some(on) = os.with("open", open) {
                        g.set_block(li, o.x, o.y, o.z, on);
                    }
        return true;
    }
    if name == "minecraft:lever" {
        let powered = if state.get("powered") == Some("true") { "false" } else { "true" };
        if let Some(ns) = state.with("powered", powered) {
            g.set_block(li, pos.x, pos.y, pos.z, ns);
            return true;
        }
    }
    false
}

/// vanilla: handleUseItemOn → ServerPlayerGameMode.useItemOn → BlockItem.place
fn use_item_on(g: &mut Game, i: usize, u: play::UseItemOn) {
    g.players[i].ack_sequence = g.players[i].ack_sequence.max(u.sequence);
    if !g.players[i].client_loaded || g.players[i].game_mode == GameMode::Spectator {
        return;
    }
    g.players[i].last_action = Instant::now();
    let pos = u.hit.pos;
    let face = u.hit.face;
    let li = g.players[i].level;
    let within = g.players[i].within_block_range(pos.x, pos.y, pos.z, 1.0);
    let (cx, cy, cz) = u.hit.cursor;
    // vanilla: location must be within 1.0000001 of the block centre on each axis
    let near = [cx, cy, cz].iter().all(|c| ((*c as f64) - 0.5).abs() < 1.0000001);
    if within && near {
        place_or_use(g, i, u.hand, pos, face, cy);
    } else if within {
        warn!("Rejecting UseItemOnPacket from {}: location too far away from hit block", g.players[i].profile.name);
    }
    // vanilla always resends both positions afterwards
    resync_block(g, i, pos);
    let other = pos.relative(face);
    resync_block(g, i, other);
    let _ = li;
}

fn place_or_use(g: &mut Game, i: usize, hand: mc_protocol::types::Hand, pos: BlockPos, face: Direction, cursor_y: f32) {
    let li = g.players[i].level;
    let Some(clicked) = g.levels[li].get_block(pos.x, pos.y, pos.z) else { return };
    let slot = match hand {
        mc_protocol::types::Hand::Main => HOTBAR_START + g.players[i].selected,
        mc_protocol::types::Hand::Off => OFFHAND_SLOT,
    };
    let stack = g.players[i].inventory[slot].clone();
    let sneaking_with_item = g.players[i].sneaking && !stack.is_empty();
    if !sneaking_with_item && g.players[i].game_mode != GameMode::Adventure && try_use_block(g, i, pos, clicked) {
        return;
    }
    if stack.is_empty() {
        return;
    }
    let Some(block) = Item::from_id(stack.item as u32).and_then(|it| it.block()) else { return };
    let target = if clicked.is_replaceable() { pos } else { pos.relative(face) };
    if !may_build(g, i, target) {
        return;
    }
    let Some(replacing) = g.levels[li].get_block(target.x, target.y, target.z) else { return };
    if !replacing.is_replaceable() {
        return;
    }
    let (yr, xr) = (g.players[i].y_rot, g.players[i].x_rot);
    let state = placement_state(block, face, cursor_y, yr, xr, replacing);
    // vanilla: BlockItem.canPlace → no entity collision with the new state's shape
    if g.players.iter().any(|p| p.level == li && super::player_intersects_block(p, target.x, target.y, target.z, state)) {
        return;
    }
    let upper = if state.get("half") == Some("lower") {
        let above = BlockPos::new(target.x, target.y + 1, target.z);
        match g.levels[li].get_block(above.x, above.y, above.z) {
            Some(a) if a.is_replaceable() => state.with("half", "upper").map(|u| (above, u)),
            _ => return,
        }
    } else {
        None
    };
    if g.set_block(li, target.x, target.y, target.z, state).is_none() {
        return;
    }
    if let Some((ap, us)) = upper {
        g.set_block(li, ap.x, ap.y, ap.z, us);
    }
    if g.players[i].game_mode != GameMode::Creative {
        let p = &mut g.players[i];
        p.inventory[slot].count -= 1;
        if p.inventory[slot].count <= 0 {
            p.inventory[slot] = mc_protocol::types::ItemStack::EMPTY;
        }
        inventory::send_slot(p, slot);
    }
}

// ---- chat ---------------------------------------------------------------------------------

/// vanilla: StringUtil.isAllowedChatCharacter
fn allowed_chat_char(c: char) -> bool {
    !(c == '§' || (c as u32) < 32 || c as u32 == 127)
}

fn spam_check(g: &mut Game, i: usize, threshold_secs: i32) -> bool {
    let p = &mut g.players[i];
    p.chat_spam += 20;
    if threshold_secs > 0 && p.chat_spam > threshold_secs * 20 && p.op_level < 2 {
        kick(g, i, Component::translatable("disconnect.spam", vec![]));
        return false;
    }
    true
}

/// vanilla: handleChat → broadcastChatMessage. Secure chat is not implemented: messages are
/// relayed as `disguised_chat` with the `minecraft:chat` type.
fn chat(g: &mut Game, i: usize, msg: &str) {
    if msg.chars().any(|c| !allowed_chat_char(c)) {
        kick(g, i, Component::translatable("multiplayer.disconnect.illegal_characters", vec![]));
        return;
    }
    let threshold = g.shared.props.read().chat_spam_threshold_seconds;
    if !spam_check(g, i, threshold) {
        return;
    }
    let name = g.players[i].profile.name.clone();
    g.players[i].last_action = Instant::now();
    info!("<{name}> {msg}");
    let chat_type = g.shared.data.id("minecraft:chat_type", "minecraft:chat").unwrap_or(0);
    let pkt = play::DisguisedChat {
        message: Component::text(msg.to_owned()),
        chat_type: play::ChatTypeBound { chat_type, name: Component::text(name), target: None },
    };
    g.broadcast(&pkt);
}

fn command(g: &mut Game, i: usize, cmd: &str) {
    if cmd.chars().any(|c| !allowed_chat_char(c)) {
        kick(g, i, Component::translatable("multiplayer.disconnect.illegal_characters", vec![]));
        return;
    }
    let threshold = g.shared.props.read().command_spam_threshold_seconds;
    if !spam_check(g, i, threshold) {
        return;
    }
    g.players[i].last_action = Instant::now();
    info!("{} issued server command: /{cmd}", g.players[i].profile.name);
    commands::execute_player(g, i, cmd);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facing_from_yaw() {
        assert_eq!(horizontal_facing(0.0), Direction::South);
        assert_eq!(horizontal_facing(90.0), Direction::West);
        assert_eq!(horizontal_facing(180.0), Direction::North);
        assert_eq!(horizontal_facing(-90.0), Direction::East);
        assert_eq!(nearest_looking(0.0, 90.0), Direction::Down);
    }

    #[test]
    fn placement_rules() {
        let log = Block::from_name("oak_log").unwrap();
        let s = placement_state(log, Direction::East, 0.5, 0.0, 0.0, BlockState::AIR);
        assert_eq!(s.get("axis"), Some("x"));
        let stairs = Block::from_name("oak_stairs").unwrap();
        let s = placement_state(stairs, Direction::North, 0.8, 180.0, 0.0, BlockState::AIR);
        assert_eq!(s.get("half"), Some("top"));
        assert_eq!(s.get("facing"), Some("north"));
        let furnace = Block::from_name("furnace").unwrap();
        let s = placement_state(furnace, Direction::Up, 0.0, 180.0, 0.0, BlockState::AIR);
        assert_eq!(s.get("facing"), Some("south"));
    }
}
