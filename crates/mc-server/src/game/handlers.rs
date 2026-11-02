//! Play-phase packet handlers (vanilla `ServerGamePacketListenerImpl`). Gameplay logic lives in
//! `movement`, `gamemode`, `menu` and `block`; this file validates and dispatches.
//!
//! OWNERSHIP: architect (core dispatch); agents add packet arms for their systems with a STATUS.md note.

use std::time::Instant;

use mc_protocol::Component;
use mc_protocol::packets::play::{self, Serverbound as Sb, player_action};
use tracing::{debug, info, warn};

use super::player::{HOTBAR_START, OFFHAND_SLOT};
use super::{Game, commands};
use crate::item::ItemStack;
use crate::menu::inventory;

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
        Sb::MovePlayerPos(m) => super::movement::handle_move_player(g, i, Some((m.x, m.y, m.z)), None, m.flags),
        Sb::MovePlayerPosRot(m) => super::movement::handle_move_player(g, i, Some((m.x, m.y, m.z)), Some((m.y_rot, m.x_rot)), m.flags),
        Sb::MovePlayerRot(m) => super::movement::handle_move_player(g, i, None, Some((m.y_rot, m.x_rot)), m.flags),
        Sb::MovePlayerStatusOnly(m) => super::movement::handle_move_player(g, i, None, None, m.flags),
        Sb::PlayerLoaded(_) => g.players[i].client_loaded = true,
        Sb::ChunkBatchReceived(c) => g.players[i].sender.on_batch_received(c.desired_chunks_per_tick),
        // vanilla handleClientTickEnd: a new client tick may move again
        Sb::ClientTickEnd(_) => g.players[i].received_position_this_tick = false,
        Sb::ClientInformationPlay(c) => {
            let p = &mut g.players[i];
            let skin_changed = p.info.model_customisation != c.info.model_customisation || p.info.main_hand != c.info.main_hand;
            p.info = c.info;
            if skin_changed {
                p.entity_data_dirty = true;
            }
            g.update_view(i);
        }
        Sb::Chat(c) => chat(g, i, &c.message),
        Sb::ChatCommand(c) => command(g, i, &c.command),
        Sb::ChatCommandSigned(c) => command(g, i, &c.command),
        Sb::ChatAck(_) | Sb::ChatSessionUpdate(_) => {}
        Sb::PlayerAction(a) => handle_player_action(g, i, a),
        Sb::UseItemOn(u) => use_item_on(g, i, u),
        Sb::UseItem(u) => {
            // vanilla handleUseItem (agent C hook: crate::item::use_item)
            ack(g, i, u.sequence);
            g.players[i].last_action = Instant::now();
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            crate::item::use_item::handle_use_item(&mut ctx, i, u.hand == mc_protocol::types::Hand::Main, u.y_rot, u.x_rot);
            g.apply_deferred();
        }
        Sb::SetCarriedItem(s) => {
            // vanilla handleSetCarriedItem — 0..=8 else log and ignore
            // (the held item reaches trackers through detectEquipmentUpdates next tick)
            if (0..9).contains(&s.slot) {
                g.players[i].selected = s.slot as usize;
                g.players[i].last_action = Instant::now();
            } else {
                warn!("{} tried to set an invalid carried item", g.players[i].profile.name);
            }
        }
        Sb::SetCreativeModeSlot(s) => creative_slot(g, i, s),
        Sb::PlayerCommand(c) => {
            let p = &mut g.players[i];
            p.last_action = Instant::now();
            match c.action {
                // vanilla setSprinting (agent A: sprint speed modifier)
                1 => crate::combat::player::set_sprinting(p, true),
                2 => crate::combat::player::set_sprinting(p, false),
                // vanilla START_FALL_FLYING: tryToStartFallFlying, else stopFallFlying
                6 => {
                    let started = crate::combat::player::try_start_fall_flying(p);
                    if !started {
                        p.combat.fall_flying = false;
                    }
                }
                _ => {}
            }
            p.entity_data_dirty = true;
        }
        Sb::PlayerInput(inp) => {
            let p = &mut g.players[i];
            // agent A2: vanilla setLastClientInput (vehicle steering / minecart pushes)
            p.combat.last_input = inp.flags;
            let shift = inp.flags & 32 != 0;
            if p.client_loaded {
                p.last_action = Instant::now();
                if p.sneaking != shift {
                    p.sneaking = shift;
                    p.entity_data_dirty = true;
                }
            }
        }
        Sb::PlayerAbilitiesS(a) => {
            // vanilla: handlePlayerAbilities — flying only if allowed
            let p = &mut g.players[i];
            p.abilities.flying = a.flags & 2 != 0 && p.abilities.may_fly;
        }
        Sb::Punch(_) => {
            // vanilla handleAnimate → resetLastActionTime + swing(hand) (not to self)
            g.players[i].last_action = Instant::now();
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            super::gamemode::swing(&mut ctx, i, true, false);
        }
        Sb::ContainerClose(c) => {
            // vanilla handleContainerClose → doCloseContainer (container id not checked)
            let _ = c;
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            crate::menu::chest::do_close_container(&mut ctx, i);
        }
        Sb::ContainerClick(c) => container_click(g, i, c),
        // agent C hook: menu buttons, anvil names, beacon, crafter slots, recipe book, advancements
        p @ (Sb::ContainerButtonClick(_)
        | Sb::RenameItem(_)
        | Sb::SelectTrade(_)
        | Sb::SetBeacon(_)
        | Sb::PlaceRecipe(_)
        | Sb::RecipeBookChangeSettings(_)
        | Sb::RecipeBookSeenRecipe(_)
        | Sb::ContainerSlotStateChanged(_)
        | Sb::SelectBundleItem(_)
        | Sb::SeenAdvancements(_)
        | Sb::EditBook(_)) => crate::menu::packets::handle(g, i, p),
        Sb::PickItemFromBlock(p) => pick_item_from_block(g, i, p),
        Sb::PickItemFromEntity(_) => debug!("unimplemented: pick item from entity (spawn eggs etc.)"),
        Sb::SignUpdate(s) => {
            g.players[i].last_action = Instant::now();
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            crate::block::behaviours::sign::update_sign_text(&mut ctx, i, s.pos, s.slot == 0, &s.lines);
        }
        Sb::ClientCommand(c) => crate::combat::player::handle_client_command(g, i, c.action),
        // agent C hook: tab completion over the vanilla command tree
        Sb::CommandSuggestion(c) => crate::command::suggest::handle(g, i, c.id, &c.command),
        Sb::PingRequestPlay(p) => g.players[i].send(&play::PongResponsePlay { time: p.time }),
        Sb::PongPlay(_) => {}
        // vanilla: handleCustomPayload ignores every payload (modded clients' `minecraft:register`,
        // `c:*`, `fabric:*` channels included)
        Sb::CustomPayloadPlay(p) => debug!("{} custom payload {} ({} bytes) ignored", g.players[i].profile.name, p.channel, p.data.len()),
        Sb::ConfigurationAcknowledged(_) => {
            // We never send start_configuration, so this is a protocol violation.
            kick(g, i, Component::translatable("multiplayer.disconnect.invalid_packet", vec![]));
        }
        Sb::Attack(a) => crate::combat::attack::handle_attack(g, i, a.entity_id),
        Sb::Interact(it) => {
            crate::combat::attack::handle_interact(g, i, it.entity_id, it.hand == mc_protocol::types::Hand::Main, it.sneaking)
        }
        Sb::ChangeGameModeS(_) => {}
        // vanilla: handleCookieResponse — mcrs never sends cookie requests
        Sb::Unhandled(id) if id == mc_data::packets::play::serverbound::COOKIE_RESPONSE => {
            kick(g, i, Component::translatable("multiplayer.disconnect.unexpected_query_response", vec![]));
        }
        Sb::Unhandled(id) => {
            let name = mc_data::packets::play::serverbound::NAMES.get(id as usize).copied().unwrap_or("?");
            debug!("unhandled packet {name} from {}", g.players[i].profile.name);
        }
    }
}

pub fn kick(g: &mut Game, i: usize, reason: Component) {
    g.players[i].out.disconnect(reason.clone());
    g.remove_player(i, &reason.to_plain());
}

/// vanilla ackBlockChangesUpTo
fn ack(g: &mut Game, i: usize, sequence: i32) {
    let p = &mut g.players[i];
    p.ack_sequence = p.ack_sequence.max(sequence);
}

// ---- movement ------------------------------------------------------------------------------

/// vanilla handleAcceptTeleportPacket
fn accept_teleport(g: &mut Game, i: usize, a: play::AcceptTeleportation) {
    let p = &mut g.players[i];
    if a.id != p.teleport_id {
        return;
    }
    let Some(target) = p.awaiting_teleport else {
        kick(g, i, Component::translatable("multiplayer.disconnect.invalid_player_movement", vec![]));
        return;
    };
    // vanilla: player.absSnapTo(awaitingPosition, yRot, xRot) + resetPosition
    p.pos = target;
    p.last_good = target;
    p.first_good = target;
    p.awaiting_teleport = None;
    p.tracking_dirty = true;
}

// ---- actions -------------------------------------------------------------------------------

/// vanilla handlePlayerAction
fn handle_player_action(g: &mut Game, i: usize, a: play::PlayerAction) {
    if !g.players[i].client_loaded {
        return;
    }
    g.players[i].last_action = Instant::now();
    let li = g.players[i].level;
    match a.action {
        player_action::SWAP_ITEM_WITH_OFFHAND => {
            if g.players[i].is_spectator() {
                return;
            }
            // vanilla setItemInHand ×2: clients learn it from broadcastChanges/equipment updates
            let p = &mut g.players[i];
            let held = HOTBAR_START + p.selected;
            p.inventory.swap(held, OFFHAND_SLOT);
        }
        player_action::DROP_ITEM | player_action::DROP_ALL_ITEMS => {
            if g.players[i].is_spectator() {
                return;
            }
            let all = a.action == player_action::DROP_ALL_ITEMS;
            let mut ctx = g.ctx(li);
            drop_selected(&mut ctx, i, all);
        }
        player_action::RELEASE_USE_ITEM => {
            // vanilla releaseUsingItem (agent C hook)
            let mut ctx = g.ctx(li);
            crate::item::use_item::release_using(&mut ctx, i);
        }
        player_action::START_DESTROY_BLOCK
        | player_action::CHANGE_DESTROY_DIRECTION
        | player_action::ABORT_DESTROY_BLOCK
        | player_action::STOP_DESTROY_BLOCK => {
            {
                let mut ctx = g.ctx(li);
                super::gamemode::handle_block_break_action(&mut ctx, i, a.pos, a.action, a.direction, a.sequence);
            }
            g.apply_deferred();
            ack(g, i, a.sequence);
        }
        player_action::STAB => debug!("unimplemented: piercing weapon stab (agent A)"),
        _ => {
            // vanilla: IllegalArgumentException("Invalid player action") → packet error, suppressed
            tracing::error!("Failed to handle packet ServerboundPlayerActionPacket, suppressing error: Invalid player action");
        }
    }
}

/// vanilla `ServerPlayer.drop(boolean all)` (Q / ctrl+Q).
pub fn drop_selected(ctx: &mut super::ctx::Ctx, i: usize, all: bool) {
    let removed = inventory::remove_from_selected(&mut ctx.players[i], all);
    // vanilla containerMenu.findSlot(inventory, selected).ifPresent(setRemoteSlot(…, item))
    let sel = ctx.players[i].selected_storage_slot();
    let now = ctx.players[i].inventory[sel].clone();
    let m = ctx.players[i].take_menu();
    if let Some(idx) = m.slots.iter().position(|s| s.source == crate::menu::Source::Player(sel)) {
        m.set_remote_slot(idx, now);
    }
    ctx.players[i].put_menu(m);
    crate::entity::types::item::drop_from_player(ctx, i, removed, false, true);
}

fn use_item_on(g: &mut Game, i: usize, u: play::UseItemOn) {
    // vanilla handleUseItemOn
    if !g.players[i].client_loaded {
        return;
    }
    ack(g, i, u.sequence);
    let hit = super::gamemode::hit_of(&u.hit);
    let pos = hit.pos;
    if !g.players[i].within_block_range(pos.x, pos.y, pos.z, 1.0) {
        return;
    }
    let c = hit.location;
    let (dx, dy, dz) = (c.x - (pos.x as f64 + 0.5), c.y - (pos.y as f64 + 0.5), c.z - (pos.z as f64 + 0.5));
    if dx.abs() >= 1.0000001 || dy.abs() >= 1.0000001 || dz.abs() >= 1.0000001 {
        warn!("Rejecting UseItemOnPacket from {}: Location {:?} too far away from hit block {:?}.", g.players[i].profile.name, c, pos);
        return;
    }
    g.players[i].last_action = Instant::now();
    let li = g.players[i].level;
    let (max_y, min_y) = (g.levels[li].max_y(), g.levels[li].dim.min_y);
    let build_limit = |g: &Game, high: bool| {
        let y = if high { max_y } else { min_y };
        let key = if high { "build.tooHigh" } else { "build.tooLow" };
        g.players[i].send(&play::SystemChat {
            content: Component::translatable(key, vec![Component::text(y.to_string())]).color("red"),
            overlay: true,
        });
    };
    if pos.y > max_y {
        build_limit(g, true);
        return;
    }
    if pos.y < min_y {
        build_limit(g, false);
        return;
    }
    let main_hand = u.hand == mc_protocol::types::Hand::Main;
    let face = hit.face;
    let under_protection = {
        let ctx = g.ctx(li);
        super::gamemode::under_spawn_protection(&ctx, i, pos)
    };
    if under_protection {
        g.players[i]
            .send(&play::SystemChat { content: Component::translatable("build.spawn_protection", vec![]).color("red"), overlay: true });
    } else if g.players[i].awaiting_teleport.is_none() {
        let may = {
            let ctx = g.ctx(li);
            super::gamemode::may_interact(&ctx, i, pos)
        };
        if may {
            let item = g.players[i].item_in_hand(main_hand).clone();
            let r = {
                let mut ctx = g.ctx(li);
                let r = super::gamemode::use_item_on(&mut ctx, i, main_hand, hit);
                if r.consumes_action() && i < ctx.players.len() {
                    // vanilla: CriteriaTriggers.ANY_BLOCK_USE with the hand's stack after the use
                    let after = ctx.players[i].item_in_hand(main_hand).clone();
                    crate::advancement::triggers::any_block_use(&mut ctx, i, pos, &after);
                }
                if matches!(r, crate::block::InteractionResult::Success | crate::block::InteractionResult::SuccessServer) {
                    // vanilla: Success swings (SUCCESS_SERVER also tells the swinging client)
                    let to_self = r == crate::block::InteractionResult::SuccessServer;
                    super::gamemode::swing(&mut ctx, i, main_hand, to_self);
                }
                r
            };
            g.apply_deferred();
            if !r.consumes_action() && crate::block::place::item_block(&item).is_some() {
                if face == mc_protocol::types::Direction::Up && pos.y >= max_y {
                    build_limit(g, true);
                } else if face == mc_protocol::types::Direction::Down && pos.y <= min_y {
                    build_limit(g, false);
                }
            }
        }
    }
    // vanilla always resends both positions afterwards
    if i < g.players.len() {
        let l = &g.levels[li];
        for p in [pos, pos.relative(face)] {
            if let Some(s) = l.get_block(p.x, p.y, p.z) {
                g.players[i].send(&play::BlockUpdate { pos: p, state: s.0 as i32 });
            }
        }
    }
}

/// vanilla handleSetCreativeModeSlot
fn creative_slot(g: &mut Game, i: usize, s: play::SetCreativeModeSlot) {
    if !g.players[i].has_infinite_materials() {
        return;
    }
    let item = match ItemStack::from_network(s.item.clone(), &*g.shared.data) {
        Ok(it) => it,
        Err(e) => {
            warn!("{} sent an invalid creative item: {e}", g.players[i].profile.name);
            return;
        }
    };
    let drop = s.slot < 0;
    let valid_slot = (1..=45).contains(&s.slot);
    let valid_data = item.is_empty() || item.count <= item.max_stack_size();
    let li = g.players[i].level;
    if valid_slot && valid_data {
        let slot = s.slot as usize;
        let mut ctx = g.ctx(li);
        let mut m =
            std::mem::replace(&mut ctx.players[i].inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
        m.set(&mut ctx, i, slot, item.clone());
        m.set_remote_slot(slot, item);
        m.broadcast_changes(&ctx, i);
        ctx.players[i].inventory_menu = m;
    } else if drop && valid_data {
        // vanilla dropSpamThrottler (TickThrottler(20, 1480))
        let p = &mut g.players[i];
        if p.drop_spam < 1480 {
            p.drop_spam += 20;
            let mut ctx = g.ctx(li);
            crate::entity::types::item::drop_from_player(&mut ctx, i, item, false, true);
        } else {
            warn!("Player {} was dropping items too fast in creative mode, ignoring.", p.profile.name);
        }
    }
}

/// vanilla handleContainerClick
fn container_click(g: &mut Game, i: usize, c: play::ContainerClick) {
    if g.players[i].is_spectator() {
        // vanilla: spectators get the full state back
        let li = g.players[i].level;
        let ctx = g.ctx(li);
        let mut m = ctx.players[i].take_menu();
        m.send_all_data_to_remote(&ctx, i);
        ctx.players[i].put_menu(m);
        return;
    }
    g.players[i].last_action = Instant::now();
    let li = g.players[i].level;
    {
        let mut ctx = g.ctx(li);
        let mut m = ctx.players[i].take_menu();
        if m.container_id == c.container_id {
            if !m.still_valid(&ctx, i) {
                debug!("Player {} interacted with invalid menu", ctx.players[i].profile.name);
            } else if !m.is_valid_slot_index(c.slot as i32) {
                debug!("Player {} clicked invalid slot index: {}, available slots: {}", ctx.players[i].profile.name, c.slot, m.slots.len());
            } else {
                m.handle_click(&mut ctx, i, &c);
            }
        }
        ctx.players[i].put_menu(m);
    }
    g.apply_deferred();
}

/// vanilla handlePickItemFromBlock → tryPickItem
fn pick_item_from_block(g: &mut Game, i: usize, pk: play::PickItemFromBlock) {
    let li = g.players[i].level;
    let pos = pk.pos;
    if !g.players[i].within_block_range(pos.x, pos.y, pos.z, 1.0)
        || !g.levels[li].is_loaded(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4))
    {
        return;
    }
    let state = g.levels[li].get_block(pos.x, pos.y, pos.z).unwrap_or(mc_data::BlockState::AIR);
    // vanilla getCloneItemStack (default: the block's item; class overrides are agent B's)
    let item = crate::block::registry::block_item(state.block());
    if item == 0 {
        return;
    }
    let stack = ItemStack::new(item, 1);
    if g.players[i].has_infinite_materials() && pk.include_data {
        debug!("unimplemented: pick block with block entity data (ctrl+pick)");
    }
    let p = &mut g.players[i];
    match inventory::find_slot_matching(p, &stack) {
        Some(slot) if slot < 9 => p.selected = slot,
        Some(slot) => inventory::pick_slot(p, slot),
        None if p.has_infinite_materials() => inventory::add_and_pick_item(p, stack),
        None => {}
    }
    p.send(&play::SetHeldSlot { slot: p.selected as i32 });
    // vanilla player.inventoryMenu.broadcastChanges()
    let ctx = g.ctx(li);
    let mut m =
        std::mem::replace(&mut ctx.players[i].inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
    m.broadcast_changes(&ctx, i);
    ctx.players[i].inventory_menu = m;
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
