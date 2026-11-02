//! vanilla `ServerPlayerGameMode`: survival digging state machine, `destroyBlock` (drops via
//! the block behaviour), `useItemOn` (block use + block-item placement).
//!
//! OWNERSHIP: architect (core flow); per-block rules live in `block::behaviours`, item use
//! (`Item.useOn` of non-block items) is agent C's.

use mc_data::BlockState;
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Direction, Hand, Vec3};

use super::ctx::Ctx;
use crate::block::{BlockHit, InteractionResult, PlaceContext, behaviour, registry};
use crate::config::properties::GameMode;

/// Per-player digging state (vanilla `ServerPlayerGameMode` fields).
#[derive(Clone, Debug, Default)]
pub struct GameModeState {
    pub game_ticks: i32,
    pub is_destroying_block: bool,
    pub destroy_pos: Option<BlockPos>,
    pub destroy_direction: u8,
    pub destroy_progress_start: i32,
    pub last_sent_state: i32,
    pub has_delayed_destroy: bool,
    pub delayed_destroy_pos: Option<BlockPos>,
    pub delayed_tick_start: i32,
}

/// vanilla `Player.getDestroySpeed(state)` (no effects/enchantments/attribute modifiers yet:
/// mining_efficiency 0, block_break_speed 1, submerged_mining_speed 0.2).
pub fn player_destroy_speed(ctx: &Ctx, i: usize, state: BlockState) -> f32 {
    let p = &ctx.players[i];
    let mut speed = crate::item::tool::destroy_speed(p.held_item(), state);
    if eye_in_water(ctx, i) {
        speed *= 0.2;
    }
    if !p.on_ground {
        speed /= 5.0;
    }
    speed
}

/// vanilla `isEyeInFluid(WATER)` (fluid surface + 0.11111111 like `updateFluidOnEyes`).
pub fn eye_in_water(ctx: &Ctx, i: usize) -> bool {
    let p = &ctx.players[i];
    let eye_y = p.pos.y + p.eye_height() as f64 - 0.11111111;
    let bp = BlockPos::new(crate::physics::floor(p.pos.x), crate::physics::floor(eye_y), crate::physics::floor(p.pos.z));
    let s = ctx.block_state(bp);
    let f = s.fluid();
    if !f.kind.ends_with("water") {
        return false;
    }
    let above = ctx.block_state(BlockPos::new(bp.x, bp.y + 1, bp.z)).fluid();
    let h = if above.kind.ends_with("water") { 1.0 } else { f.amount as f32 / 9.0 };
    eye_y < bp.y as f64 + h as f64
}

/// vanilla `BlockBehaviour.getDestroyProgress`
pub fn destroy_progress(ctx: &Ctx, i: usize, state: BlockState) -> f32 {
    let hardness = state.hardness();
    if hardness == -1.0 {
        return 0.0;
    }
    let modifier = if ctx.players[i].has_correct_tool_for_drops(state) { 30.0 } else { 100.0 };
    player_destroy_speed(ctx, i, state) / hardness / modifier
}

/// vanilla `ServerLevel.destroyBlockProgress` (other players within 32 blocks).
fn destroy_block_progress(ctx: &Ctx, i: usize, pos: BlockPos, progress: i32) {
    let id = ctx.players[i].entity_id;
    let pkt = play::BlockDestruction { id, pos, progress: progress as u8 };
    for (j, p) in ctx.players.iter().enumerate() {
        if j == i || p.level != ctx.li {
            continue;
        }
        let (dx, dy, dz) = (pos.x as f64 - p.pos.x, pos.y as f64 - p.pos.y, pos.z as f64 - p.pos.z);
        if dx * dx + dy * dy + dz * dz < 1024.0 {
            p.send(&pkt);
        }
    }
}

fn block_update(ctx: &Ctx, i: usize, pos: BlockPos) {
    ctx.players[i].send(&play::BlockUpdate { pos, state: ctx.block_state(pos).0 as i32 });
}

/// vanilla `incrementDestroyProgress`
fn increment_destroy_progress(ctx: &mut Ctx, i: usize, state: BlockState, pos: BlockPos, ticks: i32) -> f32 {
    let progress = destroy_progress(ctx, i, state) * (ticks + 1) as f32;
    let st = (progress * 10.0) as i32;
    if st != ctx.players[i].game_mode_state.last_sent_state {
        destroy_block_progress(ctx, i, pos, st);
        ctx.players[i].game_mode_state.last_sent_state = st;
    }
    progress
}

/// vanilla `ServerPlayerGameMode.tick` (from `ServerPlayer.tick`).
pub fn tick(ctx: &mut Ctx, i: usize) {
    let gm = &mut ctx.players[i].game_mode_state;
    gm.game_ticks += 1;
    if gm.has_delayed_destroy {
        let Some(pos) = gm.delayed_destroy_pos else { return };
        let start = gm.delayed_tick_start;
        let state = ctx.block_state(pos);
        if state.is_air() {
            ctx.players[i].game_mode_state.has_delayed_destroy = false;
            return;
        }
        // vanilla quirk (26.3): the delayed branch passes `delayedTickStart` itself where
        // `incrementDestroyProgress` now expects the ticks spent, so the progress is
        // speed × (start tick + 1): early STOPs complete at once for players with many game-mode
        // ticks and never for freshly (re)spawned ones (QA-4, docs/qa-findings.md)
        let p = increment_destroy_progress(ctx, i, state, pos, start);
        if p >= 1.0 {
            ctx.players[i].game_mode_state.has_delayed_destroy = false;
            destroy_block(ctx, i, pos);
        }
        return;
    }
    if gm.is_destroying_block {
        let Some(pos) = gm.destroy_pos else { return };
        let state = ctx.block_state(pos);
        if state.is_air() {
            destroy_block_progress(ctx, i, pos, -1);
            let gm = &mut ctx.players[i].game_mode_state;
            gm.last_sent_state = -1;
            gm.is_destroying_block = false;
        } else {
            let gm = &ctx.players[i].game_mode_state;
            let ticks = gm.game_ticks - gm.destroy_progress_start;
            let dir = gm.destroy_direction as i32;
            let event = if ticks % 4 == 0 { 2020 } else { 2019 };
            increment_destroy_progress(ctx, i, state, pos, ticks);
            ctx.level_event(None, event, pos, dir);
        }
    }
}

/// vanilla `DedicatedServer.isUnderSpawnProtection`
pub fn under_spawn_protection(ctx: &Ctx, i: usize, pos: BlockPos) -> bool {
    let radius = ctx.shared.props.read().spawn_protection;
    let lists = ctx.shared.lists.lock();
    if ctx.li != 0 || lists.ops.entries.is_empty() || lists.ops.get(&ctx.players[i].profile.id).is_some() || radius <= 0 {
        return false;
    }
    let (sx, _, sz) = ctx.world.spawn;
    (pos.x - sx).abs().max((pos.z - sz).abs()) <= radius
}

/// vanilla `ServerLevel.mayInteract` (spawn protection + world border)
pub fn may_interact(ctx: &Ctx, i: usize, pos: BlockPos) -> bool {
    // vanilla WorldBorder.isWithinBounds(pos): the block's column overlaps the border area
    let b = ctx.level.border;
    !under_spawn_protection(ctx, i, pos)
        && ((pos.x + 1) as f64) > b.min_x
        && (pos.x as f64) < b.max_x
        && ((pos.z + 1) as f64) > b.min_z
        && (pos.z as f64) < b.max_z
}

/// vanilla `Player.blockActionRestricted`: spectators always; adventure players unless the held
/// item's `can_break` predicate allows it (predicates are agent C's: treated as restricted).
fn block_action_restricted(ctx: &Ctx, i: usize) -> bool {
    match ctx.players[i].game_mode {
        GameMode::Spectator => true,
        GameMode::Adventure => {
            if ctx.players[i].held_item().get("minecraft:can_break").is_some() {
                tracing::warn!("unimplemented: adventure-mode can_break predicates");
            }
            true
        }
        _ => false,
    }
}

/// vanilla `handleBlockBreakAction`
pub fn handle_block_break_action(ctx: &mut Ctx, i: usize, pos: BlockPos, action: i32, direction: u8, sequence: i32) {
    use play::player_action::*;
    let _ = sequence;
    let max_y = ctx.level.max_y();
    if !ctx.players[i].within_block_range(pos.x, pos.y, pos.z, 1.0) {
        if ctx.players[i].game_mode_state.is_destroying_block && action == ABORT_DESTROY_BLOCK {
            abort_destroy_block(ctx, i, pos);
        }
        return;
    }
    if pos.y > max_y {
        block_update(ctx, i, pos);
        return;
    }
    if action != START_DESTROY_BLOCK {
        match action {
            CHANGE_DESTROY_DIRECTION => ctx.players[i].game_mode_state.destroy_direction = direction,
            STOP_DESTROY_BLOCK => {
                let gm = &ctx.players[i].game_mode_state;
                if gm.destroy_pos == Some(pos) {
                    let ticks = gm.game_ticks - gm.destroy_progress_start;
                    let state = ctx.block_state(pos);
                    if !state.is_air() {
                        let progress = destroy_progress(ctx, i, state) * (ticks + 1) as f32;
                        if progress >= 0.7 {
                            ctx.players[i].game_mode_state.is_destroying_block = false;
                            destroy_block_progress(ctx, i, pos, -1);
                            destroy_and_ack(ctx, i, pos);
                            return;
                        } else if !ctx.players[i].game_mode_state.has_delayed_destroy {
                            let gm = &mut ctx.players[i].game_mode_state;
                            gm.is_destroying_block = false;
                            gm.has_delayed_destroy = true;
                            gm.delayed_destroy_pos = Some(pos);
                            gm.delayed_tick_start = gm.destroy_progress_start;
                        }
                    }
                }
            }
            ABORT_DESTROY_BLOCK => abort_destroy_block(ctx, i, pos),
            _ => {}
        }
        return;
    }
    if under_spawn_protection(ctx, i, pos) {
        // vanilla sendSpawnProtectionMessage
        ctx.players[i].send(&play::SystemChat {
            content: mc_protocol::Component::translatable("build.spawn_protection", vec![]).color("red"),
            overlay: true,
        });
        return;
    }
    if !may_interact(ctx, i, pos) {
        block_update(ctx, i, pos);
        return;
    }
    if ctx.players[i].abilities.instabuild {
        destroy_and_ack(ctx, i, pos);
        return;
    }
    if block_action_restricted(ctx, i) {
        block_update(ctx, i, pos);
        return;
    }
    let gm_ticks = ctx.players[i].game_mode_state.game_ticks;
    ctx.players[i].game_mode_state.destroy_progress_start = gm_ticks;
    let mut progress = 1.0;
    let state = ctx.block_state(pos);
    if !state.is_air() {
        // vanilla EnchantmentHelper.onHitBlock: enchantment effects are agent C's
        behaviour(state.block()).attack(state, ctx, pos, i);
        progress = destroy_progress(ctx, i, state);
    }
    if !state.is_air() && progress >= 1.0 {
        destroy_and_ack(ctx, i, pos);
        return;
    }
    if ctx.players[i].game_mode_state.is_destroying_block
        && let Some(old) = ctx.players[i].game_mode_state.destroy_pos
    {
        block_update(ctx, i, old);
    }
    let st = (progress * 10.0) as i32;
    let gm = &mut ctx.players[i].game_mode_state;
    gm.is_destroying_block = true;
    gm.destroy_pos = Some(pos);
    gm.destroy_direction = direction;
    destroy_block_progress(ctx, i, pos, st);
    ctx.players[i].game_mode_state.last_sent_state = st;
}

/// vanilla `abortDestroyBlock`
fn abort_destroy_block(ctx: &mut Ctx, i: usize, pos: BlockPos) {
    let gm = &mut ctx.players[i].game_mode_state;
    gm.is_destroying_block = false;
    if let Some(old) = gm.destroy_pos
        && old != pos
    {
        tracing::warn!("Mismatch in destroy block pos: {old:?} {pos:?}");
        destroy_block_progress(ctx, i, old, -1);
    }
    destroy_block_progress(ctx, i, pos, -1);
}

/// vanilla `destroyAndAck`
fn destroy_and_ack(ctx: &mut Ctx, i: usize, pos: BlockPos) {
    if !destroy_block(ctx, i, pos) {
        block_update(ctx, i, pos);
    }
}

/// vanilla `ServerPlayerGameMode.destroyBlock`
pub fn destroy_block(ctx: &mut Ctx, i: usize, pos: BlockPos) -> bool {
    let state = ctx.block_state(pos);
    // vanilla Item.canDestroyBlock: tools that cannot break in creative (swords, ...)
    if ctx.players[i].abilities.instabuild
        && crate::item::tool::Tool::of(ctx.players[i].held_item()).is_some_and(|t| !t.can_destroy_blocks_in_creative)
    {
        return false;
    }
    let b = state.block();
    if registry::is_instance(b, "GameMasterBlock") && !(ctx.players[i].abilities.instabuild && ctx.players[i].op_level >= 2) {
        // vanilla: sendBlockUpdated(pos, state, state, 3)
        ctx.send_block_updated(pos, state, state, 3);
        return false;
    }
    if block_action_restricted(ctx, i) {
        return false;
    }
    // vanilla: the block entity is read before the block goes (agent B hook: drops need it)
    let block_entity = crate::block::behaviours::capture_block_entity(ctx, pos);
    let adjusted = behaviour(b).player_will_destroy(ctx, pos, state, i);
    let changed = ctx.remove_block(pos, false);
    if changed {
        behaviour(adjusted.block()).destroy(ctx, pos, adjusted);
    }
    if ctx.players[i].prevents_block_drops() {
        return true;
    }
    let tool = ctx.players[i].held_item().clone();
    let can_destroy = ctx.players[i].has_correct_tool_for_drops(adjusted);
    // vanilla itemStack.mineBlock: durability/stats are agent C's
    if changed && can_destroy {
        // vanilla Block.playerDestroy (per class in block::behaviours; stats are agent A/C's)
        behaviour(adjusted.block()).player_destroy(ctx, i, pos, adjusted, block_entity, &tool);
    }
    true
}

/// vanilla `ServerPlayerGameMode.useItemOn`. `hit.location` is absolute.
pub fn use_item_on(ctx: &mut Ctx, i: usize, main_hand: bool, hit: BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let state = ctx.block_state(pos);
    if ctx.players[i].is_spectator() {
        // vanilla: spectators open menus of menu providers (chests) read-only; portals TP
        if registry::is_instance(state.block(), "ChestBlock") {
            crate::block::behaviours::chest::open(ctx, i, state, pos);
            return InteractionResult::Consume;
        }
        return InteractionResult::Pass;
    }
    let p = &ctx.players[i];
    let have_something = !p.held_item().is_empty() || !p.inventory[super::player::OFFHAND_SLOT].is_empty();
    let suppress = p.is_secondary_use_active() && have_something;
    let item = p.item_in_hand(main_hand).clone();
    if !suppress {
        let r = behaviour(state.block()).use_item_on(&item, state, ctx, pos, i, main_hand, &hit);
        if r.consumes_action() {
            crate::advancement::triggers::item_used_on_block(ctx, i, pos, &item);
            return r;
        }
        if r == InteractionResult::TryEmptyHandInteraction && main_hand {
            let state = ctx.block_state(pos);
            let r2 = behaviour(state.block()).use_without_item(state, ctx, pos, i, &hit);
            if r2.consumes_action() {
                crate::advancement::triggers::default_block_use(ctx, i, pos);
                return r2;
            }
        }
    }
    if item.is_empty() || crate::item::use_item::is_on_cooldown(ctx, i, &item) {
        return InteractionResult::Pass;
    }
    // vanilla itemStack.useOn(context): block items place (BlockItem.useOn), other items run
    // their Item.useOn (item::use_on)
    let count = item.count;
    let infinite = ctx.players[i].has_infinite_materials();
    let r = if crate::block::place::item_block(&item).is_some() {
        let place = PlaceContext::new(ctx, Some(i), main_hand, item.clone(), hit);
        let r =
            if ctx.players[i].abilities.may_build { crate::block::place::place_block_item(ctx, place) } else { InteractionResult::Pass };
        // vanilla SolidBucketItem.useOn: the hand becomes BucketItem.getEmptySuccessItem
        if r.consumes_action() && crate::block::registry::item_is_instance(item.item, "SolidBucketItem") && !infinite {
            let bucket = crate::item::ItemStack::of("minecraft:bucket", 1).unwrap_or(crate::item::ItemStack::EMPTY);
            crate::item::use_on::set_held(ctx, i, main_hand, bucket);
        }
        if matches!(r, InteractionResult::Success | InteractionResult::SuccessServer | InteractionResult::Consume) {
            crate::advancement::stats::award(ctx, i, "minecraft:used", item.item_name(), 1);
        }
        r
    } else {
        crate::item::use_on::use_on(ctx, i, main_hand, &hit)
    };
    if infinite {
        // vanilla: creative keeps the count
        let slot = if main_hand { ctx.players[i].selected_storage_slot() } else { super::player::OFFHAND_SLOT };
        let it = &mut ctx.players[i].inventory[slot];
        if it.item == item.item && !it.is_empty() {
            it.count = count;
        } else if it.is_empty() {
            *it = item.clone();
        }
    }
    if r.consumes_action() {
        crate::advancement::triggers::item_used_on_block(ctx, i, pos, &item);
    }
    r
}

/// vanilla `LivingEntity.swing(hand, animation, sendToSelf)`
pub fn swing(ctx: &mut Ctx, i: usize, main_hand: bool, send_to_self: bool) {
    let hand = if main_hand { Hand::Main } else { Hand::Off };
    // vanilla SwingAnimation.DEFAULT = (WHACK, 6) unless the item has interact_animation
    let (kind, duration) = (1, 6);
    if !ctx.players[i].swing.start_if_able(hand, kind, duration) {
        return;
    }
    let id = ctx.players[i].entity_id;
    let pkt = play::SwingAnimation { id, hand, kind, duration };
    let payload = mc_protocol::encode_packet(&pkt);
    for (j, o) in ctx.players.iter().enumerate() {
        if (j == i && send_to_self) || (j != i && o.tracking.contains(&id)) {
            o.out.send_payload(payload.clone());
        }
    }
}

/// Direction from the 3D data value of the protocol.
pub fn direction_of(v: u8) -> Direction {
    Direction::from_id(v as i32).unwrap_or(Direction::Down)
}

/// Absolute hit location (vanilla `FriendlyByteBuf.readBlockHitResult`).
pub fn hit_of(h: &play::BlockHit) -> BlockHit {
    let p = h.pos;
    BlockHit {
        pos: p,
        face: h.face,
        location: Vec3::new(p.x as f64 + h.cursor.0 as f64, p.y as f64 + h.cursor.1 as f64, p.z as f64 + h.cursor.2 as f64),
        inside: h.inside,
    }
}
