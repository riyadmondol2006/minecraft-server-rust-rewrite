//! Player item use (vanilla `ServerGamePacketListenerImpl.handleUseItem`,
//! `ServerPlayerGameMode.useItem`, `Item.use` and the `Item` subclasses' `use`, and
//! `LivingEntity.startUsingItem / updatingUsingItem / completeUsingItem / releaseUsingItem /
//! stopUsingItem` for players): consumables (food via agent A's `FoodData`, potions, milk,
//! stews, consume effects, use remainders, `item_used` stat), equipment swapping (armor,
//! elytra), shields / spyglasses / goat horns (use state), written books, knowledge books.
//!
//! Thrown items (snowballs, eggs, ender pearls, splash / lingering potions, experience bottles)
//! spawn `entity::types::thrown` projectiles; bows are `entity::projectiles`. Projectile items
//! whose entities do not exist yet answer `PASS` and log `unimplemented:` once (the item is not
//! consumed).
//!
//! The use state (`useItem`, `useItemRemaining`) lives here per player; agent A's
//! `PlayerCombat::using_item` (hand, elapsed ticks) is kept in sync for shields and the living
//! entity flags.
//!
//! OWNERSHIP: agent C.

use std::collections::HashMap;

use mc_nbt::Tag;
use mc_protocol::types::Vec3;
use parking_lot::Mutex;
use uuid::Uuid;

use crate::block::InteractionResult;
use crate::game::ctx::{Ctx, sound_source};
use crate::game::player::OFFHAND_SLOT;
use crate::item::ItemStack;

/// vanilla `Item.APPROXIMATELY_INFINITE_USE_DURATION`
pub const INFINITE_USE: i32 = 72000;

#[derive(Clone, Debug)]
struct UseState {
    stack: ItemStack,
    remaining: i32,
    main_hand: bool,
}

static USING: Mutex<Option<HashMap<Uuid, UseState>>> = Mutex::new(None);

fn using(id: &Uuid) -> Option<UseState> {
    USING.lock().as_ref().and_then(|m| m.get(id).cloned())
}
fn set_using(id: Uuid, s: Option<UseState>) {
    let mut g = USING.lock();
    let m = g.get_or_insert_with(HashMap::new);
    match s {
        Some(s) => {
            m.insert(id, s);
        }
        None => {
            m.remove(&id);
        }
    }
}

/// Forget a player's use state (logout).
pub fn player_left(id: &Uuid) {
    set_using(*id, None);
}

fn once(what: &str) {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

fn hand_slot(ctx: &Ctx, player: usize, main_hand: bool) -> usize {
    if main_hand { ctx.players[player].selected_storage_slot() } else { OFFHAND_SLOT }
}

fn hand_item(ctx: &Ctx, player: usize, main_hand: bool) -> ItemStack {
    ctx.players[player].inventory[hand_slot(ctx, player, main_hand)].clone()
}

fn set_hand_item(ctx: &mut Ctx, player: usize, main_hand: bool, s: ItemStack) {
    let slot = hand_slot(ctx, player, main_hand);
    ctx.players[player].inventory[slot] = s.normalized();
}

/// vanilla `ItemStack.consume(n, player)` on the stack in a hand: nothing in creative
/// (infinite materials), else shrink and resync the slot.
pub fn consume_held(ctx: &mut Ctx, player: usize, main_hand: bool, n: i32) {
    let p = &mut ctx.players[player];
    if p.has_infinite_materials() {
        return;
    }
    let slot = if main_hand { p.selected_storage_slot() } else { OFFHAND_SLOT };
    p.inventory[slot].shrink(n);
    if p.inventory[slot].is_empty() {
        p.inventory[slot] = ItemStack::EMPTY;
    }
    crate::game::inventory::send_slot(p, slot);
}

fn pos_of(v: Vec3) -> mc_protocol::types::BlockPos {
    mc_protocol::types::BlockPos::new(crate::physics::floor(v.x), crate::physics::floor(v.y), crate::physics::floor(v.z))
}

fn class(s: &ItemStack, c: &str) -> bool {
    crate::block::registry::item_is_instance(s.item, c)
}

/// The `consumable` component as JSON (persistent form).
fn consumable(s: &ItemStack) -> Option<serde_json::Value> {
    s.component("minecraft:consumable").map(|t| crate::item::json_nbt::nbt_to_json(&t))
}

/// vanilla `Consumable.consumeTicks` (`(int)(consume_seconds * 20)`, default 1.6 s)
fn consume_ticks(c: &serde_json::Value) -> i32 {
    let secs = c.get("consume_seconds").and_then(|v| v.as_f64()).unwrap_or(1.6) as f32;
    crate::loot::java_d2i((secs * 20.0f32) as f64)
}

/// vanilla `ItemStack.getUseDuration(user)` (Item + the subclasses that override it)
pub fn use_duration(s: &ItemStack) -> i32 {
    if s.is_empty() {
        return 0;
    }
    if class(s, "BowItem") || class(s, "TridentItem") {
        return INFINITE_USE;
    }
    if class(s, "SpyglassItem") {
        return 1200;
    }
    if class(s, "BrushItem") {
        return 200;
    }
    if class(s, "InstrumentItem") {
        // vanilla InstrumentItem.getUseDuration: instrument use_duration seconds × 20
        return instrument(s).map(|(_, d, _)| d).unwrap_or(0);
    }
    if class(s, "CrossbowItem") {
        // vanilla 26.3 CrossbowItem.getUseDuration
        return INFINITE_USE;
    }
    if let Some(c) = consumable(s) {
        return consume_ticks(&c);
    }
    if s.has_component("minecraft:blocks_attacks") || s.has_component("minecraft:kinetic_weapon") {
        return INFINITE_USE;
    }
    0
}

/// The `instrument` component's (sound event, use duration ticks, range) for goat horns.
fn instrument(s: &ItemStack) -> Option<(String, i32, f32)> {
    let t = s.component("minecraft:instrument")?;
    let id = match &*t {
        Tag::String(id) => id.clone(),
        _ => return None,
    };
    let json = crate::data::installed()?.registries.get_json("minecraft:instrument", &mc_registry::qualified(&id))?.clone();
    let sound = match json.get("sound_event") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(o) => o.get("sound_id").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
        None => return None,
    };
    let secs = json.get("use_duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let range = json.get("range").and_then(|v| v.as_f64()).unwrap_or(256.0) as f32;
    Some((sound, crate::loot::java_d2i((secs * 20.0f32) as f64), range))
}

pub fn is_using(ctx: &Ctx, player: usize) -> bool {
    using(&ctx.players[player].profile.id).is_some()
}

/// vanilla `LivingEntity.startUsingItem(hand)`
pub fn start_using(ctx: &mut Ctx, player: usize, main_hand: bool) {
    let stack = hand_item(ctx, player, main_hand);
    let id = ctx.players[player].profile.id;
    if stack.is_empty() || using(&id).is_some() {
        return;
    }
    let remaining = use_duration(&stack);
    set_using(id, Some(UseState { stack, remaining, main_hand }));
    let p = &mut ctx.players[player];
    p.combat.using_item = Some((main_hand, 0));
    p.entity_data_dirty = true;
    ctx.game_event(
        "minecraft:item_interact_start",
        pos_of(ctx.players[player].pos),
        Some(crate::block::game_event::EventSource::Player(player)),
    );
}

/// vanilla `LivingEntity.stopUsingItem`
pub fn stop_using(ctx: &mut Ctx, player: usize) {
    let id = ctx.players[player].profile.id;
    let was = using(&id).is_some();
    set_using(id, None);
    let p = &mut ctx.players[player];
    if p.combat.using_item.is_some() {
        p.combat.using_item = None;
        p.entity_data_dirty = true;
    }
    if was {
        let pos = pos_of(ctx.players[player].pos);
        ctx.game_event(crate::block::game_event::ITEM_INTERACT_FINISH, pos, Some(crate::block::game_event::EventSource::Player(player)));
    }
}

/// vanilla `LivingEntity.updatingUsingItem` (+ `updateUsingItem`), once per living tick. Also
/// keeps agent A's `using_item` elapsed ticks (shield block delay).
pub fn tick_using(ctx: &mut Ctx, player: usize) {
    let id = ctx.players[player].profile.id;
    let Some(mut st) = using(&id) else {
        // a use started outside this module (agent A's shields): count the elapsed ticks
        let p = &mut ctx.players[player];
        if let Some((m, t)) = p.combat.using_item.as_mut() {
            *t += 1;
            let main = *m;
            if crate::combat::items::blocks_attacks(p.item_in_hand(main)).is_none() {
                p.combat.using_item = None;
            }
        }
        return;
    };
    let held = hand_item(ctx, player, st.main_hand);
    if !crate::item::same_item(&held, &st.stack) || held.is_empty() {
        stop_using(ctx, player);
        return;
    }
    st.stack = held.clone();
    if let Some((_, t)) = ctx.players[player].combat.using_item.as_mut() {
        *t += 1;
    }
    // vanilla useItem.onUseTick (consumable particles/sounds every 4 ticks past the start)
    on_use_tick(ctx, player, &held, st.remaining);
    st.remaining -= 1;
    let done = st.remaining == 0;
    set_using(id, Some(st));
    if done && !use_on_release(&held) {
        complete_using(ctx, player);
    }
}

/// vanilla `ItemStack.useOnRelease`
fn use_on_release(s: &ItemStack) -> bool {
    class(s, "CrossbowItem")
}

/// vanilla `Item.onUseTick` for consumables (`Consumable.shouldEmitParticlesAndSounds`) and
/// crossbows
fn on_use_tick(ctx: &mut Ctx, player: usize, s: &ItemStack, remaining: i32) {
    if class(s, "CrossbowItem") {
        let main = using(&ctx.players[player].profile.id).map(|u| u.main_hand).unwrap_or(true);
        crate::entity::projectiles::crossbow_use_tick(ctx, player, main, remaining);
        return;
    }
    let Some(c) = consumable(s) else { return };
    let ticks = consume_ticks(&c);
    let used = ticks - remaining;
    let wait = crate::loot::java_d2i((ticks as f32 * 0.21875f32) as f64);
    if used > wait && remaining % 4 == 0 {
        emit_consume_sound(ctx, player, &c);
    }
}

/// vanilla `Consumable.emitParticlesAndSounds` (sound part; item particles not sent yet)
fn emit_consume_sound(ctx: &mut Ctx, player: usize, c: &serde_json::Value) {
    let drink = c.get("animation").and_then(|v| v.as_str()) == Some("drink");
    let r = &mut ctx.players[player].random;
    let eat_volume = if r.next_bool() { 0.5 } else { 1.0 };
    let eat_pitch = 1.0 + 0.2 * (r.next_float() - r.next_float());
    let drink_pitch = r.next_float() * (1.0 - 0.9) + 0.9;
    let (vol, pitch) = if drink { (0.5, drink_pitch) } else { (eat_volume, eat_pitch) };
    let sound = sound_of(c.get("sound"), if drink { "minecraft:entity.generic.drink" } else { "minecraft:entity.generic.eat" });
    let at = ctx.players[player].pos;
    // vanilla Player.playSound: everyone but the player itself
    ctx.play_sound(Some(player), at, &sound, sound_source::PLAYERS, vol, pitch);
}

fn sound_of(v: Option<&serde_json::Value>, default: &str) -> String {
    match v {
        Some(serde_json::Value::String(s)) => mc_registry::qualified(s),
        Some(o) => o.get("sound_id").and_then(|s| s.as_str()).map(mc_registry::qualified).unwrap_or_else(|| default.to_owned()),
        None => default.to_owned(),
    }
}

/// vanilla `LivingEntity.completeUsingItem`
pub fn complete_using(ctx: &mut Ctx, player: usize) {
    let id = ctx.players[player].profile.id;
    let Some(st) = using(&id) else { return };
    let held = hand_item(ctx, player, st.main_hand);
    if held != st.stack {
        release_using(ctx, player);
        return;
    }
    if !st.stack.is_empty() {
        let result = finish_using(ctx, player, st.main_hand, held);
        set_hand_item(ctx, player, st.main_hand, result);
        let slot = hand_slot(ctx, player, st.main_hand);
        crate::game::inventory::send_slot(&mut ctx.players[player], slot);
        stop_using(ctx, player);
    }
}

/// vanilla `LivingEntity.releaseUsingItem` (RELEASE_USE_ITEM player action)
pub fn release_using(ctx: &mut Ctx, player: usize) {
    let id = ctx.players[player].profile.id;
    if let Some(st) = using(&id) {
        let held = hand_item(ctx, player, st.main_hand);
        if !st.stack.is_empty() && crate::item::same_item(&held, &st.stack) {
            release(ctx, player, st.main_hand, &held, st.remaining);
        }
    }
    stop_using(ctx, player);
}

/// vanilla `Item.releaseUsing` of the subclasses
fn release(ctx: &mut Ctx, player: usize, main_hand: bool, s: &ItemStack, remaining: i32) {
    if class(s, "BowItem") {
        // agent A2: BowItem.releaseUsing
        crate::entity::projectiles::bow_release(ctx, player, main_hand, s, remaining);
    } else if class(s, "CrossbowItem") {
        // vanilla CrossbowItem.releaseUsing only reports whether it is charged
    } else if class(s, "TridentItem") {
        crate::entity::projectiles::trident_release(ctx, player, main_hand, remaining);
    } else if class(s, "SpyglassItem") {
        let at = ctx.players[player].pos;
        ctx.play_sound(Some(player), at, "minecraft:item.spyglass.stop_using", sound_source::PLAYERS, 1.0, 1.0);
    }
}

/// vanilla `ItemStack.finishUsingItem` → `Item.finishUsingItem` (+ after-use side effects)
fn finish_using(ctx: &mut Ctx, player: usize, main_hand: bool, stack: ItemStack) -> ItemStack {
    let before = stack.clone();
    let result = match consumable(&stack) {
        Some(c) => on_consume(ctx, player, main_hand, stack, &c),
        None => stack,
    };
    after_use_side_effects(ctx, player, result, &before)
}

/// vanilla `ItemStack.applyAfterUseComponentSideEffects` (`use_remainder`, `use_cooldown`)
pub(crate) fn after_use_side_effects(ctx: &mut Ctx, player: usize, used: ItemStack, before: &ItemStack) -> ItemStack {
    let mut result = used;
    if let Some(rem) = before.component("minecraft:use_remainder").map(|t| crate::item::json_nbt::nbt_to_json(&t)) {
        let infinite = ctx.players[player].has_infinite_materials();
        if !infinite && result.get_count() < before.count {
            let remainder = rem
                .get("convert_into")
                .and_then(|v| crate::recipe::Template::parse(v).ok())
                .map(|t| t.create())
                .unwrap_or(ItemStack::EMPTY);
            if result.is_empty() {
                result = remainder;
            } else if !remainder.is_empty() {
                // vanilla ServerPlayer.handleExtraItemsCreatedOnUse
                let mut extra = remainder;
                if !crate::menu::inventory::add(&mut ctx.players[player], &mut extra) && !extra.is_empty() {
                    crate::entity::types::item::drop_from_player(ctx, player, extra, false, false);
                }
                crate::game::inventory::send_all(&mut ctx.players[player]);
            }
        }
    }
    if let Some(cd) = before.component("minecraft:use_cooldown").map(|t| crate::item::json_nbt::nbt_to_json(&t)) {
        let secs = cd.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let ticks = crate::loot::java_d2i((secs * 20.0f32) as f64);
        let group =
            cd.get("cooldown_group").and_then(|v| v.as_str()).map(mc_registry::qualified).unwrap_or_else(|| before.item_name().to_owned());
        add_cooldown(ctx, player, &group, ticks);
    }
    result
}

/// vanilla `ItemCooldowns.addCooldown(group, ticks)` (+ ClientboundCooldownPacket). Groups are
/// kept as item ids in agent A's `PlayerCombat::cooldowns`; a custom group that is not an item
/// id is reported as unimplemented.
pub fn add_cooldown(ctx: &mut Ctx, player: usize, group: &str, ticks: i32) {
    if ticks <= 0 {
        return;
    }
    let Some(item) = mc_data::registries::ITEM.id_of(group).map(|i| i as i32) else {
        once("item cooldown groups that are not item ids");
        return;
    };
    let now = ctx.tick;
    let p = &mut ctx.players[player];
    p.combat.cooldowns.retain(|(g, _, _)| *g != item);
    p.combat.cooldowns.push((item, now, now + ticks as u64));
    p.send(&crate::item::packets::Cooldown { group: group.to_owned(), duration: ticks });
}

/// vanilla `ItemCooldowns.isOnCooldown(stack)` (the stack's cooldown group or its item id)
pub fn is_on_cooldown(ctx: &Ctx, player: usize, s: &ItemStack) -> bool {
    let group = s
        .component("minecraft:use_cooldown")
        .and_then(|t| t.as_compound().and_then(|c| c.get("cooldown_group")).and_then(|g| g.as_str()).map(mc_registry::qualified))
        .unwrap_or_else(|| s.item_name().to_owned());
    let Some(item) = mc_data::registries::ITEM.id_of(&group).map(|i| i as i32) else { return false };
    ctx.players[player].combat.cooldowns.iter().any(|(g, _, end)| *g == item && *end > ctx.tick)
}

/// vanilla `Consumable.onConsume`
fn on_consume(ctx: &mut Ctx, player: usize, _main_hand: bool, mut stack: ItemStack, c: &serde_json::Value) -> ItemStack {
    emit_consume_sound(ctx, player, c);
    crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
    crate::advancement::triggers::consume_item(ctx, player, &stack);
    // vanilla ConsumableListener components: food, potion contents, suspicious stew, ominous bottle
    if let Some(food) = stack.component("minecraft:food").map(|t| crate::item::json_nbt::nbt_to_json(&t)) {
        let nutrition = food.get("nutrition").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let saturation = food.get("saturation").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let r = &mut ctx.players[player].random;
        let pitch = 1.0 + 0.4 * (r.next_float() - r.next_float());
        let sound = sound_of(c.get("sound"), "minecraft:entity.generic.eat");
        let at = ctx.players[player].pos;
        ctx.play_sound(None, at, &sound, sound_source::NEUTRAL, 1.0, pitch);
        crate::combat::food::eat_properties(&mut ctx.players[player], nutrition, saturation);
        let burp = ctx.players[player].random.next_float() * (1.0 - 0.9) + 0.9;
        ctx.play_sound(None, at, "minecraft:entity.player.burp", sound_source::PLAYERS, 0.5, burp);
    }
    if let Some(pc) = stack.component("minecraft:potion_contents").map(|t| t.into_owned()) {
        let scale = stack.component("minecraft:potion_duration_scale").and_then(|t| t.as_f64()).unwrap_or(1.0) as f32;
        apply_potion(ctx, player, &pc, scale);
    }
    if let Some(stew) = stack.component("minecraft:suspicious_stew_effects").map(|t| crate::item::json_nbt::nbt_to_json(&t)) {
        for e in stew.as_array().into_iter().flatten() {
            let Some(id) = e.get("id").and_then(|v| v.as_str()).and_then(crate::entity::effects::id_of) else { continue };
            let dur = e.get("duration").and_then(|v| v.as_i64()).unwrap_or(160) as i32;
            crate::combat::player::add_effect(
                &mut ctx.players[player],
                crate::entity::effects::EffectInstance::new(id, dur, 0, false, true, true),
            );
        }
    }
    if stack.has_component("minecraft:ominous_bottle_amplifier") {
        once("ominous bottle amplifier (bad omen) on consume");
    }
    // vanilla onConsumeEffects
    let effects = crate::combat::items::consume_effects(c.get("on_consume_effects"));
    for e in effects {
        match e {
            crate::combat::items::ConsumeEffect::ClearAllEffects => {
                crate::combat::player::remove_all_effects(&mut ctx.players[player]);
            }
            crate::combat::items::ConsumeEffect::ApplyEffects { effects, probability } => {
                if ctx.players[player].random.next_float() < probability {
                    for x in effects {
                        crate::combat::player::add_effect(&mut ctx.players[player], x);
                    }
                }
            }
            crate::combat::items::ConsumeEffect::RemoveEffects(ids) => {
                for id in ids {
                    crate::combat::player::remove_effect(&mut ctx.players[player], id);
                }
            }
            crate::combat::items::ConsumeEffect::Unsupported(t) => once(&format!("consume effect {t}")),
        }
    }
    let drink = c.get("animation").and_then(|v| v.as_str()) == Some("drink");
    let pos = pos_of(ctx.players[player].pos);
    ctx.game_event(
        if drink { "minecraft:drink" } else { "minecraft:eat" },
        pos,
        Some(crate::block::game_event::EventSource::Player(player)),
    );
    // vanilla stack.consume(1, user)
    if !ctx.players[player].has_infinite_materials() {
        stack.shrink(1);
    }
    stack
}

/// vanilla `Potions` effects (potion id → (effect, duration, amplifier) list)
pub fn potion_effects(potion: &str) -> &'static [(&'static str, i32, i32)] {
    match potion.trim_start_matches("minecraft:") {
        "night_vision" => &[("night_vision", 3600, 0)],
        "long_night_vision" => &[("night_vision", 9600, 0)],
        "invisibility" => &[("invisibility", 3600, 0)],
        "long_invisibility" => &[("invisibility", 9600, 0)],
        "leaping" => &[("jump_boost", 3600, 0)],
        "long_leaping" => &[("jump_boost", 9600, 0)],
        "strong_leaping" => &[("jump_boost", 1800, 1)],
        "fire_resistance" => &[("fire_resistance", 3600, 0)],
        "long_fire_resistance" => &[("fire_resistance", 9600, 0)],
        "swiftness" => &[("speed", 3600, 0)],
        "long_swiftness" => &[("speed", 9600, 0)],
        "strong_swiftness" => &[("speed", 1800, 1)],
        "slowness" => &[("slowness", 1800, 0)],
        "long_slowness" => &[("slowness", 4800, 0)],
        "strong_slowness" => &[("slowness", 400, 3)],
        "turtle_master" => &[("slowness", 400, 3), ("resistance", 400, 2)],
        "long_turtle_master" => &[("slowness", 800, 3), ("resistance", 800, 2)],
        "strong_turtle_master" => &[("slowness", 400, 5), ("resistance", 400, 3)],
        "water_breathing" => &[("water_breathing", 3600, 0)],
        "long_water_breathing" => &[("water_breathing", 9600, 0)],
        "healing" => &[("instant_health", 1, 0)],
        "strong_healing" => &[("instant_health", 1, 1)],
        "harming" => &[("instant_damage", 1, 0)],
        "strong_harming" => &[("instant_damage", 1, 1)],
        "poison" => &[("poison", 900, 0)],
        "long_poison" => &[("poison", 1800, 0)],
        "strong_poison" => &[("poison", 432, 1)],
        "regeneration" => &[("regeneration", 900, 0)],
        "long_regeneration" => &[("regeneration", 1800, 0)],
        "strong_regeneration" => &[("regeneration", 450, 1)],
        "strength" => &[("strength", 3600, 0)],
        "long_strength" => &[("strength", 9600, 0)],
        "strong_strength" => &[("strength", 1800, 1)],
        "weakness" => &[("weakness", 1800, 0)],
        "long_weakness" => &[("weakness", 4800, 0)],
        "luck" => &[("luck", 6000, 0)],
        "slow_falling" => &[("slow_falling", 1800, 0)],
        "long_slow_falling" => &[("slow_falling", 4800, 0)],
        "wind_charged" => &[("wind_charged", 3600, 0)],
        "weaving" => &[("weaving", 3600, 0)],
        "oozing" => &[("oozing", 3600, 0)],
        "infested" => &[("infested", 3600, 0)],
        _ => &[],
    }
}

/// vanilla `MobEffectInstance.withScaledDuration` (`Mth.floor(duration * scale)` unless infinite)
fn scaled(duration: i32, scale: f32) -> i32 {
    if duration == crate::entity::effects::INFINITE {
        return duration;
    }
    crate::physics::floor((duration as f32 * scale) as f64)
}

/// vanilla `PotionContents.applyToLivingEntity` (drinking: instantaneous effects at full
/// strength, others added)
fn apply_potion(ctx: &mut Ctx, player: usize, pc: &Tag, scale: f32) {
    let (potion, custom) = match pc {
        Tag::String(s) => (Some(s.clone()), None),
        Tag::Compound(c) => (c.get("potion").and_then(|p| p.as_str()).map(str::to_owned), c.get("custom_effects").cloned()),
        _ => (None, None),
    };
    let mut list: Vec<(u8, i32, i32, bool, bool, bool)> = Vec::new();
    if let Some(p) = &potion {
        for (e, d, a) in potion_effects(p) {
            if let Some(id) = crate::entity::effects::id_of(&format!("minecraft:{e}")) {
                list.push((id, *d, *a, false, true, true));
            }
        }
    }
    if let Some(Tag::List(l)) = custom {
        for e in l.as_compounds() {
            let Some(id) = e.get("id").and_then(|v| v.as_str()).and_then(crate::entity::effects::id_of) else { continue };
            let amp = e.get("amplifier").and_then(|v| v.as_i32()).unwrap_or(0);
            let dur = e.get("duration").and_then(|v| v.as_i32()).unwrap_or(0);
            let ambient = e.get("ambient").and_then(|v| v.as_i32()).unwrap_or(0) != 0;
            let vis = e.get("show_particles").and_then(|v| v.as_i32()).map(|v| v != 0).unwrap_or(true);
            let icon = e.get("show_icon").and_then(|v| v.as_i32()).map(|v| v != 0).unwrap_or(vis);
            list.push((id, dur, amp, ambient, vis, icon));
        }
    }
    for (id, dur, amp, ambient, vis, icon) in list {
        if crate::entity::effects::is_instantaneous(id) {
            apply_instantaneous(ctx, player, id, amp);
        } else {
            let inst = crate::entity::effects::EffectInstance::new(id, scaled(dur, scale), amp, ambient, vis, icon);
            crate::combat::player::add_effect(&mut ctx.players[player], inst);
        }
    }
}

/// vanilla `applyInstantaneousEffect` for a drinking player (scale 1): instant health /
/// damage (players are not undead), saturation
fn apply_instantaneous(ctx: &mut Ctx, player: usize, id: u8, amp: i32) {
    match mc_data::registries::MOB_EFFECT.name_of(id as u32).unwrap_or("") {
        "minecraft:instant_health" => crate::combat::player::heal(ctx, player, (4i32.wrapping_shl(amp as u32)).max(0) as f32),
        "minecraft:instant_damage" => {
            let src = crate::entity::damage::DamageSource::of("minecraft:indirect_magic");
            crate::combat::player::hurt_player(ctx, player, &src, 6i32.wrapping_shl(amp as u32) as f32);
        }
        "minecraft:saturation" => crate::combat::food::eat(&mut ctx.players[player], amp + 1, 1.0),
        other => once(&format!("instantaneous effect {other} from potions")),
    }
}

// ---- ServerPlayerGameMode.useItem / Item.use -------------------------------------------------

/// vanilla `handleUseItem` (after the sequence ack)
pub fn handle_use_item(ctx: &mut Ctx, player: usize, main_hand: bool, y_rot: f32, x_rot: f32) {
    ctx.players[player].last_action = std::time::Instant::now();
    let stack = hand_item(ctx, player, main_hand);
    if stack.is_empty() {
        return;
    }
    let y = crate::physics::wrap_degrees(y_rot);
    let x = crate::physics::wrap_degrees(x_rot);
    let p = &mut ctx.players[player];
    if x != p.x_rot || y != p.y_rot {
        p.y_rot = y;
        p.x_rot = x;
        p.tracking_dirty = true;
    }
    let r = use_item(ctx, player, main_hand);
    if r == InteractionResult::SuccessServer {
        crate::game::gamemode::swing(ctx, player, main_hand, true);
    }
}

/// vanilla `ServerPlayerGameMode.useItem`
pub fn use_item(ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
    if ctx.players[player].is_spectator() {
        return InteractionResult::Pass;
    }
    let stack = hand_item(ctx, player, main_hand);
    if is_on_cooldown(ctx, player, &stack) {
        return InteractionResult::Pass;
    }
    let (old_count, old_damage) = (stack.count, stack.damage_value());
    // vanilla ItemStack.use: instantly used items get applyAfterUseComponentSideEffects
    // (use_remainder, use_cooldown) on success
    let instantly = use_duration(&stack) <= 0;
    let (result, transformed) = item_use(ctx, player, main_hand, &stack);
    let transformed =
        if instantly && matches!(result, InteractionResult::Success | InteractionResult::SuccessServer | InteractionResult::Consume) {
            let base = transformed.unwrap_or_else(|| hand_item(ctx, player, main_hand));
            Some(after_use_side_effects(ctx, player, base, &stack))
        } else {
            transformed
        };
    let result_stack = match (result.consumes_action() && result != InteractionResult::Fail, transformed) {
        (true, Some(t)) => t,
        _ => hand_item(ctx, player, main_hand),
    };
    let unchanged = result_stack == stack
        && result_stack.count == old_count
        && use_duration(&result_stack) <= 0
        && result_stack.damage_value() == old_damage;
    if unchanged {
        return result;
    }
    if result == InteractionResult::Fail && use_duration(&result_stack) > 0 && !is_using(ctx, player) {
        return result;
    }
    set_hand_item(ctx, player, main_hand, result_stack);
    if !is_using(ctx, player) {
        // vanilla inventoryMenu.sendAllDataToRemote
        let mut m = std::mem::replace(
            &mut ctx.players[player].inventory_menu,
            crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()),
        );
        m.send_all_data_to_remote(ctx, player);
        ctx.players[player].inventory_menu = m;
    } else {
        let slot = hand_slot(ctx, player, main_hand);
        crate::game::inventory::send_slot(&mut ctx.players[player], slot);
    }
    result
}

/// vanilla `Item.use` and the `use` overrides of the item classes mcrs models. Returns the
/// result and `heldItemTransformedTo`.
fn item_use(ctx: &mut Ctx, player: usize, main_hand: bool, stack: &ItemStack) -> (InteractionResult, Option<ItemStack>) {
    // agent A2: bows (entity::projectiles)
    if class(stack, "BowItem") {
        return (crate::entity::projectiles::bow_use(ctx, player, main_hand), None);
    }
    // buckets and glass bottles (item::bucket)
    if class(stack, "BucketItem") {
        return crate::item::bucket::use_bucket(ctx, player, main_hand, stack);
    }
    if class(stack, "BottleItem") {
        return crate::item::bucket::use_bottle(ctx, player, main_hand, stack);
    }
    // thrown item projectiles (entity::types::thrown)
    {
        use crate::entity::types::thrown::ThrownKind;
        let throwable = [
            ("SnowballItem", ThrownKind::Snowball, "minecraft:entity.snowball.throw", sound_source::NEUTRAL, 0.0f32, 1.5f32),
            ("EggItem", ThrownKind::Egg, "minecraft:entity.egg.throw", sound_source::PLAYERS, 0.0, 1.5),
            ("EnderpearlItem", ThrownKind::EnderPearl, "minecraft:entity.ender_pearl.throw", sound_source::NEUTRAL, 0.0, 1.5),
            ("SplashPotionItem", ThrownKind::SplashPotion, "minecraft:entity.splash_potion.throw", sound_source::PLAYERS, -20.0, 0.5),
            (
                "LingeringPotionItem",
                ThrownKind::LingeringPotion,
                "minecraft:entity.lingering_potion.throw",
                sound_source::NEUTRAL,
                -20.0,
                0.5,
            ),
            (
                "ExperienceBottleItem",
                ThrownKind::ExperienceBottle,
                "minecraft:entity.experience_bottle.throw",
                sound_source::NEUTRAL,
                -20.0,
                0.7,
            ),
        ];
        for (c, kind, sound, source, y_offset, pow) in throwable {
            if class(stack, c) {
                // vanilla <Item>.use: throw sound (level random), spawnProjectileFromRotation,
                // ITEM_USED stat, consume one
                let pitch = 0.4 / (ctx.level.random.next_float() * 0.4 + 0.8);
                let at = ctx.players[player].pos;
                ctx.play_sound(None, at, sound, source, 0.5, pitch);
                crate::entity::types::thrown::throw_from_player(ctx, player, kind, stack, y_offset, pow, 1.0);
                crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
                consume_held(ctx, player, main_hand, 1);
                return (InteractionResult::Success, None);
            }
        }
    }
    if class(stack, "FireworkRocketItem") {
        // vanilla FireworkRocketItem.use: a rocket attached to the gliding player (the client
        // simulates the boost), consume one, ITEM_USED; leads are not dropped (no leads yet)
        if !ctx.players[player].combat.fall_flying {
            return (InteractionResult::Pass, None);
        }
        let rocket = crate::entity::types::firework::new_attached_to_player(ctx, player, stack);
        ctx.add_fresh_entity(rocket);
        consume_held(ctx, player, main_hand, 1);
        crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        return (InteractionResult::Success, None);
    }
    if class(stack, "CrossbowItem") {
        return (crate::entity::projectiles::crossbow_use(ctx, player, main_hand, stack), None);
    }
    if class(stack, "TridentItem") {
        return (crate::entity::projectiles::trident_use(ctx, player, main_hand, stack), None);
    }
    // projectile items whose entities are not implemented yet
    for (c, what) in [
        ("EnderEyeItem", "eyes of ender (entity + structure locate)"),
        ("WindChargeItem", "wind charges (projectile entities)"),
        ("FishingRodItem", "fishing rods (bobber entities)"),
        ("BoatItem", "boats (vehicle entities)"),
        ("EmptyMapItem", "empty maps (map data)"),
        ("BundleItem", "bundles (drop contents)"),
        ("FoodOnAStickItem", "carrot/fungus on a stick (ridden mobs)"),
        ("DebugStickItem", "debug stick"),
    ] {
        if class(stack, c) {
            once(&format!("item use of {what}"));
            return (InteractionResult::Pass, None);
        }
    }
    if class(stack, "SpyglassItem") {
        // vanilla SpyglassItem.use
        let at = ctx.players[player].pos;
        ctx.play_sound(Some(player), at, "minecraft:item.spyglass.use", sound_source::PLAYERS, 1.0, 1.0);
        crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        start_using(ctx, player, main_hand);
        return (InteractionResult::Consume, None);
    }
    if class(stack, "InstrumentItem") {
        // vanilla InstrumentItem.use: play, cooldown = use duration, stat
        let Some((sound, ticks, range)) = instrument(stack) else { return (InteractionResult::Fail, None) };
        start_using(ctx, player, main_hand);
        let at = ctx.players[player].pos;
        ctx.play_sound(Some(player), at, &sound, 2, range / 16.0, 1.0);
        add_cooldown(ctx, player, stack.item_name(), ticks);
        crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        return (InteractionResult::Consume, None);
    }
    if class(stack, "WrittenBookItem") || class(stack, "WritableBookItem") {
        // vanilla: ServerPlayer.openItemGui (ClientboundOpenBookPacket); written books resolve
        // their components first (selectors/scores inside pages are not resolved yet)
        ctx.players[player].send(&crate::item::packets::OpenBook { hand: if main_hand { 0 } else { 1 } });
        crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        return (InteractionResult::Success, None);
    }
    if class(stack, "KnowledgeBookItem") {
        // vanilla KnowledgeBookItem.use: award the listed recipes, consume
        let ids: Vec<String> = stack
            .component("minecraft:recipes")
            .and_then(|t| t.as_list().map(|l| l.iter().filter_map(|e| e.as_str().map(mc_registry::qualified)).collect()))
            .unwrap_or_default();
        if !ids.is_empty() {
            let res = crate::item::resources::get();
            if ids.iter().any(|r| res.recipes.by_id(r).is_none()) {
                tracing::error!("Invalid recipe in knowledge book");
                return (InteractionResult::Fail, None);
            }
            crate::advancement::recipe_book::award_recipes(ctx, player, &ids);
            crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        }
        let mut s = stack.clone();
        if !ctx.players[player].has_infinite_materials() {
            s.shrink(1);
        }
        return (InteractionResult::Success, Some(s.normalized()));
    }
    // vanilla Item.use
    if let Some(c) = consumable(stack) {
        let can = match stack.component("minecraft:food").map(|t| crate::item::json_nbt::nbt_to_json(&t)) {
            Some(f) => {
                let always = f.get("can_always_eat").and_then(|v| v.as_bool().or(v.as_i64().map(|i| i != 0))).unwrap_or(false);
                let p = &ctx.players[player];
                p.abilities.invulnerable || always || p.food < 20
            }
            None => true,
        };
        if !can {
            return (InteractionResult::Fail, None);
        }
        if consume_ticks(&c) > 0 {
            start_using(ctx, player, main_hand);
            return (InteractionResult::Consume, None);
        }
        // the after-use side effects are applied by `use_item` (vanilla ItemStack.use)
        let out = on_consume(ctx, player, main_hand, stack.clone(), &c);
        return (InteractionResult::Consume, Some(out));
    }
    if let Some(eq) = stack.component("minecraft:equippable").map(|t| crate::item::json_nbt::nbt_to_json(&t))
        && eq.get("swappable").and_then(|v| v.as_bool().or(v.as_i64().map(|i| i != 0))).unwrap_or(true)
    {
        return swap_with_equipment_slot(ctx, player, main_hand, stack, &eq);
    }
    if stack.has_component("minecraft:blocks_attacks") || stack.has_component("minecraft:kinetic_weapon") {
        if stack.has_component("minecraft:kinetic_weapon") {
            once("kinetic weapon (spear) use sound");
        }
        start_using(ctx, player, main_hand);
        return (InteractionResult::Consume, None);
    }
    (InteractionResult::Pass, None)
}

/// vanilla `Equippable.swapWithEquipmentSlot`
fn swap_with_equipment_slot(
    ctx: &mut Ctx,
    player: usize,
    main_hand: bool,
    stack: &ItemStack,
    eq: &serde_json::Value,
) -> (InteractionResult, Option<ItemStack>) {
    let slot_name = eq.get("slot").and_then(|v| v.as_str()).unwrap_or("");
    let storage = match slot_name {
        "head" => 5,
        "chest" => 6,
        "legs" => 7,
        "feet" => 8,
        "offhand" => OFFHAND_SLOT,
        "mainhand" => ctx.players[player].selected_storage_slot(),
        _ => return (InteractionResult::Pass, None),
    };
    // vanilla canUseSlot: players can use every humanoid slot; allowed_entities is not checked
    let current = ctx.players[player].inventory[storage].clone();
    let binding = current
        .component("minecraft:enchantments")
        .and_then(|t| t.as_compound().map(|c| c.contains_key("minecraft:binding_curse")))
        .unwrap_or(false);
    if (binding && !ctx.players[player].is_creative()) || crate::item::same_item_same_components(stack, &current) {
        return (InteractionResult::Fail, None);
    }
    if !ctx.players[player].is_spectator() {
        // vanilla: equip sound when the item enters the slot
        let sound = sound_of(eq.get("equip_sound"), "minecraft:item.armor.equip_generic");
        let at = ctx.players[player].pos;
        ctx.play_sound(None, at, &sound, sound_source::PLAYERS, 1.0, 1.0);
    }
    crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
    let infinite = ctx.players[player].is_creative();
    if stack.count <= 1 {
        // vanilla: swappedToHand = current (or the hand stack itself, cleared in survival)
        let to_hand = if !current.is_empty() {
            current.clone()
        } else if infinite {
            stack.clone()
        } else {
            ItemStack::EMPTY
        };
        ctx.players[player].inventory[storage] = stack.clone();
        return (InteractionResult::Success, Some(to_hand));
    }
    // vanilla: a stack of more than one: equip one, the old item goes to the inventory
    let mut rest = stack.clone();
    let one = rest.split(1);
    ctx.players[player].inventory[storage] = one;
    if !current.is_empty() {
        let mut c = current;
        if !crate::menu::inventory::add(&mut ctx.players[player], &mut c) && !c.is_empty() {
            crate::entity::types::item::drop_from_player(ctx, player, c, false, false);
        }
    }
    let _ = main_hand;
    (InteractionResult::Success, Some(if infinite { stack.clone() } else { rest }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_durations() {
        let apple = ItemStack::of("minecraft:apple", 1).unwrap();
        assert_eq!(use_duration(&apple), 32);
        let kelp = ItemStack::of("minecraft:dried_kelp", 1).unwrap();
        assert_eq!(use_duration(&kelp), 16);
        assert_eq!(use_duration(&ItemStack::of("minecraft:shield", 1).unwrap()), INFINITE_USE);
        assert_eq!(use_duration(&ItemStack::of("minecraft:spyglass", 1).unwrap()), 1200);
        assert_eq!(use_duration(&ItemStack::of("minecraft:stone", 1).unwrap()), 0);
        assert_eq!(use_duration(&ItemStack::of("minecraft:potion", 1).unwrap()), 32);
    }

    #[test]
    fn potion_table() {
        assert_eq!(potion_effects("minecraft:strong_turtle_master"), &[("slowness", 400, 5), ("resistance", 400, 3)]);
        assert!(potion_effects("minecraft:water").is_empty());
    }
}
