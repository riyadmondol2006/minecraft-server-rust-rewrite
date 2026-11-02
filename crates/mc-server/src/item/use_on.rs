//! Using an item on a block when the item is not a block item: vanilla `ItemStack.useOn`
//! (adventure check, `used` stat, after-use component side effects) → `Item.useOn` and the
//! overrides of the item classes: bone meal (`block::bonemeal`), flint and steel, fire charges,
//! honeycomb (waxing), shears (growing plant heads), water potions (dirt → mud), compasses
//! (lodestones), and the 26.3 data-driven `minecraft:block_transformer` component of
//! `Item.useOn` (hoe tilling, shovel paths, axe stripping / scraping / wax removal — the
//! `block_transformer` registry of the data pack).
//!
//! Called by `game::gamemode::use_item_on` (vanilla `ServerPlayerGameMode.useItemOn`, which
//! restores the count for players with infinite materials afterwards).
//!
//! OWNERSHIP: gameplay (items).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction, Vec3};
use serde_json::Value;

use crate::block::shapes::DirExt;
use crate::block::{BlockHit, InteractionResult, behaviour, flags, props};
use crate::game::ctx::{Ctx, sound_source};
use crate::game::player::OFFHAND_SLOT;
use crate::item::ItemStack;

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

/// Storage slot of a hand.
pub fn hand_slot(ctx: &Ctx, player: usize, main_hand: bool) -> usize {
    if main_hand { ctx.players[player].selected_storage_slot() } else { OFFHAND_SLOT }
}

/// The stack in a hand (copy).
pub fn held(ctx: &Ctx, player: usize, main_hand: bool) -> ItemStack {
    ctx.players[player].inventory[hand_slot(ctx, player, main_hand)].clone()
}

/// vanilla `Player.setItemInHand` (+ the slot sync the menu would send).
pub fn set_held(ctx: &mut Ctx, player: usize, main_hand: bool, stack: ItemStack) {
    let slot = hand_slot(ctx, player, main_hand);
    let p = &mut ctx.players[player];
    p.inventory[slot] = stack.normalized();
    crate::game::inventory::send_slot(p, slot);
}

/// vanilla `ItemStack.shrink(n)` on the stack in a hand (not skipped in creative: vanilla's
/// `useItemOn` restores the count of creative players afterwards).
pub fn shrink_held(ctx: &mut Ctx, player: usize, main_hand: bool, n: i32) {
    let slot = hand_slot(ctx, player, main_hand);
    let p = &mut ctx.players[player];
    p.inventory[slot].shrink(n);
    if p.inventory[slot].is_empty() {
        p.inventory[slot] = ItemStack::EMPTY;
    }
    crate::game::inventory::send_slot(p, slot);
}

/// vanilla `ItemStack.consume(n, player)`: shrink unless the player has infinite materials.
pub fn consume_held(ctx: &mut Ctx, player: usize, main_hand: bool, n: i32) {
    if !ctx.players[player].has_infinite_materials() {
        shrink_held(ctx, player, main_hand, n);
    }
}

/// vanilla `ItemStack.hurtAndBreak(amount, player, hand)`.
pub fn hurt_held(ctx: &mut Ctx, player: usize, main_hand: bool, amount: i32) {
    crate::combat::items::hurt_held_item(ctx, player, main_hand, amount);
}

/// vanilla `Inventory.contains(stack)` (same item and components in any slot).
pub fn inventory_contains(p: &crate::game::player::Player, stack: &ItemStack) -> bool {
    p.inventory.iter().skip(5).any(|s| !s.is_empty() && crate::item::same_item_same_components(s, stack))
}

/// vanilla `ItemUtils.createFilledResult(itemStack, player, newItemStack, limitCreativeStackSize)`
/// for the stack in a hand: returns the stack the hand should hold afterwards.
pub fn create_filled_result(ctx: &mut Ctx, player: usize, main_hand: bool, new_stack: ItemStack, limit_creative: bool) -> ItemStack {
    let mut held_stack = held(ctx, player, main_hand);
    if limit_creative && ctx.players[player].has_infinite_materials() {
        if !inventory_contains(&ctx.players[player], &new_stack) {
            let mut s = new_stack;
            crate::menu::inventory::add(&mut ctx.players[player], &mut s);
            crate::game::inventory::send_all(&mut ctx.players[player]);
        }
        return held_stack;
    }
    if !ctx.players[player].has_infinite_materials() {
        held_stack.shrink(1);
    }
    if held_stack.is_empty() {
        return new_stack;
    }
    let mut s = new_stack;
    if !crate::menu::inventory::add(&mut ctx.players[player], &mut s) && !s.is_empty() {
        crate::entity::types::item::drop_from_player(ctx, player, s, false, false);
    }
    crate::game::inventory::send_all(&mut ctx.players[player]);
    held_stack
}

fn is(stack: &ItemStack, class: &str) -> bool {
    crate::block::registry::item_is_instance(stack.item, class)
}

/// vanilla `ItemStack.useOn(context)` for the stack in `main_hand` (not a block item).
pub fn use_on(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let stack = held(ctx, player, main_hand);
    if stack.is_empty() {
        return InteractionResult::Pass;
    }
    // vanilla: !mayBuild && !canPlaceOnBlockInAdventureMode → PASS
    if !ctx.players[player].abilities.may_build {
        if stack.has_component("minecraft:can_place_on") {
            once("adventure-mode can_place_on predicates");
        }
        return InteractionResult::Pass;
    }
    let before = stack.clone();
    let r = item_use_on(ctx, player, main_hand, hit, &stack);
    if matches!(r, InteractionResult::Success | InteractionResult::SuccessServer | InteractionResult::Consume) {
        // Success.wasItemInteraction(): stat + applyAfterUseComponentSideEffects
        crate::advancement::stats::award(ctx, player, "minecraft:used", before.item_name(), 1);
        let now = held(ctx, player, main_hand);
        let after = crate::item::use_item::after_use_side_effects(ctx, player, now.clone(), &before);
        if after != now {
            set_held(ctx, player, main_hand, after);
        }
    }
    r
}

/// vanilla `Item.useOn` per item class.
fn item_use_on(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, stack: &ItemStack) -> InteractionResult {
    if is(stack, "BoneMealItem") {
        return crate::block::bonemeal::use_on(ctx, player, main_hand, hit);
    }
    if is(stack, "FlintAndSteelItem") {
        return flint_and_steel(ctx, player, main_hand, hit);
    }
    if is(stack, "FireChargeItem") {
        return fire_charge(ctx, player, main_hand, hit);
    }
    if is(stack, "FireworkRocketItem") {
        return firework_rocket(ctx, player, main_hand, hit, stack);
    }
    if is(stack, "HoneycombItem") {
        return honeycomb(ctx, player, main_hand, hit);
    }
    if is(stack, "ShearsItem") {
        let r = shears(ctx, player, main_hand, hit);
        if r != InteractionResult::Pass {
            return r;
        }
        return default_use_on(ctx, player, main_hand, hit, stack);
    }
    if is(stack, "PotionItem") {
        return potion(ctx, player, main_hand, hit, stack);
    }
    if is(stack, "CompassItem") {
        let r = compass(ctx, player, main_hand, hit, stack);
        if r != InteractionResult::Pass {
            return r;
        }
        return default_use_on(ctx, player, main_hand, hit, stack);
    }
    for (c, what) in [
        ("LeadItem", "leads on fences (leash knots)"),
        ("EnderEyeItem", "eyes of ender on end portal frames"),
        ("SpawnEggItem", "spawn eggs"),
        ("MinecartItem", "placing minecarts"),
        ("ArmorStandItem", "armor stands"),
        ("HangingEntityItem", "paintings / item frames"),
        ("EndCrystalItem", "end crystals"),
        ("FireworkRocketItem", "firework rockets on blocks"),
        ("BrushItem", "brushes"),
        ("DebugStickItem", "debug stick"),
        ("MapItem", "map banner markers"),
        ("CushionItem", "cushions"),
    ] {
        if is(stack, c) {
            once(&format!("Item.useOn of {what}"));
            return InteractionResult::Pass;
        }
    }
    default_use_on(ctx, player, main_hand, hit, stack)
}

/// vanilla `Item.useOn`: the `block_transformer` component, else PASS.
fn default_use_on(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, stack: &ItemStack) -> InteractionResult {
    let Some(t) = stack.component("minecraft:block_transformer") else { return InteractionResult::Pass };
    let json = crate::item::json_nbt::nbt_to_json(&t);
    let transforms: Vec<Value> = match &json {
        Value::String(id) => match ctx.data().registries.get_json("minecraft:block_transformer", id) {
            Some(Value::Array(a)) => a.clone(),
            _ => {
                once("block_transformer references missing from the registry");
                return InteractionResult::Pass;
            }
        },
        Value::Array(a) => a.clone(),
        _ => return InteractionResult::Pass,
    };
    transform_block(ctx, player, main_hand, hit, &transforms)
}

// ---- BlockTransformer.transformBlock -----------------------------------------------------------

/// vanilla `BlockTransformer.playerHasBlockingItemUseIntent`
fn blocking_item_use_intent(ctx: &Ctx, player: usize, main_hand: bool) -> bool {
    let p = &ctx.players[player];
    main_hand && p.inventory[OFFHAND_SLOT].has_component("minecraft:blocks_attacks") && !p.is_secondary_use_active()
}

fn dir_name(d: Direction) -> &'static str {
    match d {
        Direction::Down => "down",
        Direction::Up => "up",
        Direction::North => "north",
        Direction::South => "south",
        Direction::West => "west",
        Direction::East => "east",
    }
}

/// vanilla `BlockTransformer.transformBlock(context)`
fn transform_block(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, transforms: &[Value]) -> InteractionResult {
    if blocking_item_use_intent(ctx, player, main_hand) {
        return InteractionResult::Pass;
    }
    let pos = hit.pos;
    for t in transforms {
        let face = hit.face;
        let disallowed =
            t.get("disallowed_faces").and_then(|v| v.as_array()).is_some_and(|a| a.iter().any(|f| f.as_str() == Some(dir_name(face))));
        if disallowed {
            continue;
        }
        let Some(provider) = t.get("block_state_provider") else { continue };
        let Some(new_state) = provider_optional_state(ctx, provider, pos) else { continue };
        let update_from_neighbors = t.get("update_from_neighbors").and_then(|v| v.as_bool()).unwrap_or(true);
        let updated =
            if update_from_neighbors { crate::block::commands::update_from_neighbour_shapes(ctx, new_state, pos) } else { new_state };
        let item_in_hand = held(ctx, player, main_hand);
        crate::advancement::triggers::item_used_on_block(ctx, player, pos, &item_in_hand);
        let old = ctx.block_state(pos);
        if let Some(loot) = t.get("loot").and_then(|v| v.as_str()) {
            let from_face = t.get("drop_strategy").and_then(|v| v.as_str()) == Some("clicked_face");
            let drops = crate::loot::world::block_interact_drops(ctx, loot, pos, old, &item_in_hand, Some(player));
            for d in drops {
                if from_face {
                    pop_resource_from_face(ctx, pos, face, d);
                } else {
                    crate::entity::types::item::pop_resource(ctx, pos, d);
                }
            }
        }
        let consume_on_use = t.get("consume_on_use").and_then(|v| v.as_bool()).unwrap_or(true);
        let damage = t.get("item_damage_per_use").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        if item_in_hand.is_stackable() {
            if consume_on_use {
                consume_held(ctx, player, main_hand, 1);
            }
        } else {
            hurt_held(ctx, player, main_hand, damage);
        }
        ctx.set_block(pos, updated, flags::UPDATE_ALL_IMMEDIATE);
        let sound = t.get("sound").and_then(sound_name).unwrap_or_else(|| "minecraft:intentionally_empty".to_owned());
        ctx.play_block_sound(Some(player), pos, &sound, sound_source::BLOCKS, 1.0, 1.0);
        let particle = particle_event(t.get("particle").and_then(|v| v.as_str()).unwrap_or("none"));
        if let Some(ev) = particle {
            ctx.level_event(Some(player), ev, pos, 0);
        }
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, Some(crate::block::game_event::EventSource::Player(player)));
        let copper_chest = t.get("transform_type").and_then(|v| v.as_str()) == Some("copper_chest");
        if copper_chest && crate::block::registry::is_instance(old.block(), "CopperChestBlock") && props::TYPE.str(old) != Some("single") {
            let neighbor = pos.relative(crate::block::behaviours::chest::connected_direction(old));
            ctx.game_event(crate::block::game_event::BLOCK_CHANGE, neighbor, Some(crate::block::game_event::EventSource::Player(player)));
            if let Some(ev) = particle {
                ctx.level_event(Some(player), ev, neighbor, 0);
            }
        }
        return InteractionResult::Success;
    }
    InteractionResult::Pass
}

/// `SoundEvent.CODEC` (a registry id or `{sound_id, range}`) → the sound event id.
fn sound_name(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(mc_registry::qualified(s)),
        Value::Object(o) => o.get("sound_id").and_then(|s| s.as_str()).map(mc_registry::qualified),
        _ => None,
    }
}

/// vanilla `BlockTransformer.TransformParticle` → level event.
fn particle_event(name: &str) -> Option<i32> {
    match name {
        "scrape" => Some(3005),
        "wax_on" => Some(3003),
        "wax_off" => Some(3004),
        _ => None,
    }
}

/// vanilla `Block.popResourceFromFace(level, pos, face, stack)` (level random drawn before the
/// `block_drops` check, like vanilla).
pub fn pop_resource_from_face(ctx: &mut Ctx, pos: BlockPos, face: Direction, stack: ItemStack) {
    let (sx, sy, sz) = face.step();
    let dims = crate::entity::types::kind("minecraft:item").dimensions();
    let half_w = dims[0] as f64 / 2.0;
    let half_h = dims[1] as f64 / 2.0;
    let r = &mut ctx.level.random;
    let mut next = |min: f64, max: f64| r.next_double() * (max - min) + min;
    let x = pos.x as f64 + 0.5 + if sx == 0 { next(-0.25, 0.25) } else { sx as f64 * (0.5 + half_w) };
    let y = pos.y as f64 + 0.5 + if sy == 0 { next(-0.25, 0.25) } else { sy as f64 * (0.5 + half_h) } - half_h;
    let z = pos.z as f64 + 0.5 + if sz == 0 { next(-0.25, 0.25) } else { sz as f64 * (0.5 + half_w) };
    let dx = if sx == 0 { next(-0.1, 0.1) } else { sx as f64 * 0.1 };
    let dy = if sy == 0 { next(0.0, 0.1) } else { sy as f64 * 0.1 + 0.1 };
    let dz = if sz == 0 { next(-0.1, 0.1) } else { sz as f64 * 0.1 };
    if stack.is_empty() || !ctx.rule_bool("minecraft:block_drops") {
        return;
    }
    let mut e = crate::entity::types::item::new_item_entity_with_delta(ctx, Vec3::new(x, y, z), stack, Vec3::new(dx, dy, dz));
    if let Some(it) = e.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
        it.pickup_delay = 10;
    }
    ctx.add_fresh_entity(e);
}

// ---- BlockStateProvider / BlockPredicate on a live level ---------------------------------------

/// `BlockStateProvider.getOptionalState(level, level.getRandom(), pos)` for the provider types a
/// block transformer can use on a live level.
pub fn provider_optional_state(ctx: &mut Ctx, v: &Value, pos: BlockPos) -> Option<BlockState> {
    match v {
        Value::String(id) => {
            let p = ctx.data().registries.get_json("minecraft:block_state_provider", id).cloned();
            match p {
                Some(p) => provider_optional_state(ctx, &p, pos),
                None => {
                    once("block_state_provider references missing from the registry");
                    None
                }
            }
        }
        Value::Object(o) => {
            let Some(ty) = o.get("type").and_then(|t| t.as_str()) else {
                // BlockState.FULL_CODEC (a bare state = SimpleStateProvider)
                return state_of(v);
            };
            match mc_registry::qualified(ty).as_str() {
                "minecraft:simple_state_provider" => o.get("state").and_then(state_of),
                "minecraft:rule_based" | "minecraft:rule_based_state_provider" => {
                    for rule in o.get("rules").and_then(|r| r.as_array()).into_iter().flatten() {
                        let Some(cond) = rule.get("if_true") else { continue };
                        if predicate_test(ctx, cond, pos)
                            && let Some(then) = rule.get("then")
                            && let Some(s) = provider_optional_state(ctx, then, pos)
                        {
                            return Some(s);
                        }
                    }
                    let fb = o.get("fallback")?.clone();
                    provider_optional_state(ctx, &fb, pos)
                }
                "minecraft:copy_properties" => {
                    let src = o.get("source")?.clone();
                    // CopyPropertiesProvider.getState: source.getState(..).withPropertiesOf(level state)
                    let s = provider_state(ctx, &src, pos)?;
                    Some(with_properties_of(s, ctx.block_state(pos)))
                }
                "minecraft:weighted_state_provider" => {
                    let entries = o.get("entries").and_then(|e| e.as_array())?;
                    let total: i32 = entries.iter().map(|e| e.get("weight").and_then(|w| w.as_i64()).unwrap_or(1) as i32).sum();
                    if total <= 0 {
                        return None;
                    }
                    let mut pick = ctx.level.random.next_int_bound(total);
                    for e in entries {
                        let w = e.get("weight").and_then(|w| w.as_i64()).unwrap_or(1) as i32;
                        pick -= w;
                        if pick < 0 {
                            return e.get("data").and_then(state_of);
                        }
                    }
                    None
                }
                other => {
                    once(&format!("block state provider {other} on a live level"));
                    None
                }
            }
        }
        _ => None,
    }
}

/// `BlockStateProvider.getState` (= the optional state, or the level's state for rule-based).
fn provider_state(ctx: &mut Ctx, v: &Value, pos: BlockPos) -> Option<BlockState> {
    let rule_based = v.get("type").and_then(|t| t.as_str()).is_some_and(|t| t.ends_with("rule_based"));
    match provider_optional_state(ctx, v, pos) {
        Some(s) => Some(s),
        None if rule_based => Some(ctx.block_state(pos)),
        None => None,
    }
}

/// `BlockState.FULL_CODEC`: `{id | Name, properties | Properties}`.
pub fn state_of(v: &Value) -> Option<BlockState> {
    let name = v.get("id").or_else(|| v.get("Name")).and_then(|n| n.as_str())?;
    let block = Block::from_name(&mc_registry::qualified(name))?;
    let mut s = block.default_state();
    if let Some(Value::Object(p)) = v.get("properties").or_else(|| v.get("Properties")) {
        for (k, val) in p {
            if let Some(val) = val.as_str()
                && let Some(n) = s.with(k, val)
            {
                s = n;
            }
        }
    }
    Some(s)
}

/// vanilla `BlockState.withPropertiesOf(other)`: copy every property both blocks share (same
/// name and the same value set, i.e. the same `Property` object).
pub fn with_properties_of(target: BlockState, src: BlockState) -> BlockState {
    let mut s = target;
    for sp in src.block().properties() {
        let Some(tp) = target.block().properties().find(|p| p.name == sp.name) else { continue };
        if tp.values != sp.values {
            continue;
        }
        if let Some(v) = src.get(sp.name)
            && let Some(n) = s.with(sp.name, v)
        {
            s = n;
        }
    }
    s
}

fn offset_of(v: &Value) -> (i32, i32, i32) {
    match v.get("offset").and_then(|o| o.as_array()) {
        Some(a) if a.len() == 3 => {
            let g = |i: usize| a[i].as_i64().unwrap_or(0) as i32;
            (g(0), g(1), g(2))
        }
        _ => (0, 0, 0),
    }
}

/// A `HolderSet<Block>` (`"id"`, `"#tag"` or a list of ids) contains `b`.
fn block_set_contains(ctx: &Ctx, v: &Value, b: Block) -> bool {
    match v {
        Value::String(s) if s.starts_with('#') => ctx.block_in_tag(s, b),
        Value::String(s) => Block::from_name(&mc_registry::qualified(s)) == Some(b),
        Value::Array(a) => a.iter().any(|e| block_set_contains(ctx, e, b)),
        _ => false,
    }
}

/// A `HolderSet<Fluid>` contains the fluid type `name`.
fn fluid_set_contains(ctx: &Ctx, v: &Value, name: &str) -> bool {
    match v {
        Value::String(s) if s.starts_with('#') => {
            let tag = mc_registry::qualified(&s[1..]);
            let Some(id) = mc_data::registries::FLUID.id_of(name) else { return false };
            ctx.data().registries.all_tags().get("minecraft:fluid").and_then(|m| m.get(&tag)).is_some_and(|ids| ids.contains(&id))
        }
        Value::String(s) => mc_registry::qualified(s) == name,
        Value::Array(a) => a.iter().any(|e| fluid_set_contains(ctx, e, name)),
        _ => false,
    }
}

/// vanilla `BlockPredicate.test(level, pos)` on a live level.
pub fn predicate_test(ctx: &mut Ctx, v: &Value, pos: BlockPos) -> bool {
    let ty = v.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).unwrap_or_default();
    let (ox, oy, oz) = offset_of(v);
    let at = BlockPos::new(pos.x + ox, pos.y + oy, pos.z + oz);
    match ty.as_str() {
        "minecraft:true" => true,
        "minecraft:matching_blocks" => {
            let s = ctx.block_state(at);
            v.get("blocks").is_some_and(|b| block_set_contains(ctx, b, s.block()))
        }
        "minecraft:matching_block_tag" => {
            let s = ctx.block_state(at);
            v.get("tag").and_then(|t| t.as_str()).is_some_and(|t| ctx.block_in_tag(t, s.block()))
        }
        "minecraft:matching_fluids" => {
            let f = ctx.block_state(at).fluid();
            v.get("fluids").is_some_and(|fs| fluid_set_contains(ctx, fs, f.kind))
        }
        "minecraft:solid" => ctx.block_state(at).physical().solid,
        "minecraft:replaceable" => ctx.block_state(at).is_replaceable(),
        "minecraft:inside_world_bounds" => ctx.inside_build_height(at.y),
        "minecraft:has_sturdy_face" => {
            let dir = v.get("direction").and_then(|d| d.as_str()).and_then(Direction::from_name).unwrap_or(Direction::Up);
            let s = ctx.block_state(at);
            crate::block::shapes::is_face_sturdy(s, at, dir)
        }
        "minecraft:would_survive" => match v.get("state").and_then(state_of) {
            Some(s) => behaviour(s.block()).can_survive(s, ctx, at),
            None => false,
        },
        "minecraft:not" => v.get("predicate").is_some_and(|p| !predicate_test(ctx, p, pos)),
        "minecraft:all_of" => v.get("predicates").and_then(|p| p.as_array()).is_some_and(|a| a.iter().all(|p| predicate_test(ctx, p, pos))),
        "minecraft:any_of" => v.get("predicates").and_then(|p| p.as_array()).is_some_and(|a| a.iter().any(|p| predicate_test(ctx, p, pos))),
        other => {
            once(&format!("block predicate {other} on a live level"));
            false
        }
    }
}

// ---- FlintAndSteelItem / FireChargeItem ---------------------------------------------------------

/// vanilla `CampfireBlock.canLight` / `CandleBlock.canLight` / `CandleCakeBlock.canLight`
pub fn can_light(ctx: &Ctx, s: BlockState) -> bool {
    let b = s.block();
    if ctx.block_in_tag("minecraft:campfires", b) && props::WATERLOGGED.has(s) && props::LIT.has(s) {
        return !props::WATERLOGGED.bool(s) && !props::LIT.bool(s);
    }
    if ctx.block_in_tag("minecraft:candles", b) && props::LIT.has(s) && props::WATERLOGGED.has(s) {
        return !props::LIT.bool(s) && !props::WATERLOGGED.bool(s);
    }
    ctx.block_in_tag("minecraft:candle_cakes", b) && props::LIT.has(s) && !props::LIT.bool(s)
}

fn horizontal_direction(ctx: &Ctx, player: usize) -> Direction {
    Direction::from_y_rot(ctx.players[player].y_rot as f64)
}

/// vanilla `FlintAndSteelItem.useOn`
fn flint_and_steel(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let state = ctx.block_state(pos);
    if can_light(ctx, state) {
        let pitch = ctx.level.random.next_float() * 0.4 + 0.8;
        ctx.play_block_sound(Some(player), pos, "minecraft:item.flintandsteel.use", sound_source::BLOCKS, 1.0, pitch);
        ctx.set_block(pos, props::LIT.with_bool(state, true), flags::UPDATE_ALL_IMMEDIATE);
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, Some(crate::block::game_event::EventSource::Player(player)));
        hurt_held(ctx, player, main_hand, 1);
        return InteractionResult::Success;
    }
    let relative = pos.relative(hit.face);
    let dir = horizontal_direction(ctx, player);
    if crate::block::behaviours::fire::can_be_placed_at(ctx, relative, dir) {
        let pitch = ctx.level.random.next_float() * 0.4 + 0.8;
        ctx.play_block_sound(Some(player), relative, "minecraft:item.flintandsteel.use", sound_source::BLOCKS, 1.0, pitch);
        let fire = crate::block::behaviours::fire::base_fire_state(ctx, relative);
        ctx.set_block(relative, fire, flags::UPDATE_ALL_IMMEDIATE);
        ctx.game_event(crate::block::game_event::BLOCK_PLACE, pos, Some(crate::block::game_event::EventSource::Player(player)));
        let item = held(ctx, player, main_hand);
        crate::advancement::triggers::placed_block(ctx, player, relative, &item);
        hurt_held(ctx, player, main_hand, 1);
        return InteractionResult::Success;
    }
    InteractionResult::Fail
}

/// vanilla `FireworkRocketItem.useOn`: a rocket launched from the clicked face (not while
/// gliding: then `use` boosts instead)
fn firework_rocket(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, stack: &ItemStack) -> InteractionResult {
    if ctx.players[player].combat.fall_flying {
        return InteractionResult::Pass;
    }
    let (dx, dy, dz) = hit.face.offset();
    let at = mc_protocol::types::Vec3::new(
        hit.location.x + dx as f64 * 0.15,
        hit.location.y + dy as f64 * 0.15,
        hit.location.z + dz as f64 * 0.15,
    );
    let owner = (ctx.players[player].profile.id, ctx.players[player].entity_id);
    let rocket = crate::entity::types::firework::new_rocket(ctx, at, stack, Some(owner), false);
    ctx.add_fresh_entity(rocket);
    shrink_held(ctx, player, main_hand, 1);
    InteractionResult::Success
}

/// vanilla `FireChargeItem.useOn`
fn fire_charge(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let state = ctx.block_state(pos);
    let mut used = false;
    if can_light(ctx, state) {
        fire_charge_sound(ctx, pos);
        ctx.set_block_and_update(pos, props::LIT.with_bool(state, true));
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, Some(crate::block::game_event::EventSource::Player(player)));
        used = true;
    } else {
        let pos2 = pos.relative(hit.face);
        let dir = horizontal_direction(ctx, player);
        if crate::block::behaviours::fire::can_be_placed_at(ctx, pos2, dir) {
            fire_charge_sound(ctx, pos2);
            let fire = crate::block::behaviours::fire::base_fire_state(ctx, pos2);
            ctx.set_block_and_update(pos2, fire);
            ctx.game_event(crate::block::game_event::BLOCK_PLACE, pos2, Some(crate::block::game_event::EventSource::Player(player)));
            used = true;
        }
    }
    if used {
        shrink_held(ctx, player, main_hand, 1);
        return InteractionResult::Success;
    }
    InteractionResult::Fail
}

fn fire_charge_sound(ctx: &mut Ctx, pos: BlockPos) {
    let r = &mut ctx.level.random;
    let pitch = (r.next_float() - r.next_float()) * 0.2 + 1.0;
    ctx.play_block_sound(None, pos, "minecraft:item.firecharge.use", sound_source::BLOCKS, 1.0, pitch);
}

// ---- HoneycombItem ----------------------------------------------------------------------------

/// vanilla `HoneycombItem.WAXABLES` (unwaxed → waxed): every copper collection's block and
/// its `waxed_` counterpart.
pub fn waxed_block(b: Block) -> Option<Block> {
    let name = b.name().strip_prefix("minecraft:")?;
    if name.starts_with("waxed_") {
        return None;
    }
    let w = Block::from_name(&format!("minecraft:waxed_{name}"))?;
    let base = ["copper", "lightning_rod", "copper_lantern", "copper_chain"];
    let is_copper_family = base.iter().any(|f| name.contains(f));
    is_copper_family.then_some(w)
}

/// vanilla `HoneycombItem.getWaxed(state)`
pub fn get_waxed(s: BlockState) -> Option<BlockState> {
    waxed_block(s.block()).map(|w| with_properties_of(w.default_state(), s))
}

/// vanilla `HoneycombItem.useOn`
fn honeycomb(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let old = ctx.block_state(pos);
    let Some(waxed) = get_waxed(old) else { return InteractionResult::Pass };
    let item = held(ctx, player, main_hand);
    crate::advancement::triggers::item_used_on_block(ctx, player, pos, &item);
    shrink_held(ctx, player, main_hand, 1);
    ctx.set_block(pos, waxed, flags::UPDATE_ALL_IMMEDIATE);
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, Some(crate::block::game_event::EventSource::Player(player)));
    ctx.level_event(Some(player), 3003, pos, 0);
    ctx.play_block_sound(Some(player), pos, "minecraft:item.honeycomb.wax_on", sound_source::BLOCKS, 1.0, 1.0);
    if crate::block::registry::is_instance(old.block(), "ChestBlock") && props::TYPE.str(old) != Some("single") {
        let neighbor = pos.relative(crate::block::behaviours::chest::connected_direction(old));
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, neighbor, Some(crate::block::game_event::EventSource::Player(player)));
        ctx.level_event(Some(player), 3003, neighbor, 0);
        ctx.play_block_sound(Some(player), pos, "minecraft:item.honeycomb.wax_on", sound_source::BLOCKS, 1.0, 1.0);
    }
    InteractionResult::Success
}

// ---- ShearsItem ---------------------------------------------------------------------------------

/// vanilla `ShearsItem.useOn` (growing plant heads → max age)
fn shears(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let state = ctx.block_state(pos);
    if !crate::block::registry::is_instance(state.block(), "GrowingPlantHeadBlock") {
        return InteractionResult::Pass;
    }
    // GrowingPlantHeadBlock.isMaxAge / getMaxAgeState (age 25)
    if props::AGE.int(state) == 25 {
        return InteractionResult::Pass;
    }
    let item = held(ctx, player, main_hand);
    crate::advancement::triggers::item_used_on_block(ctx, player, pos, &item);
    ctx.play_block_sound(Some(player), pos, "minecraft:block.growing_plant.crop", sound_source::BLOCKS, 1.0, 1.0);
    let new = props::AGE.with_int(state, 25);
    ctx.set_block_and_update(pos, new);
    ctx.game_event(crate::block::game_event::BLOCK_CHANGE, pos, Some(crate::block::game_event::EventSource::Player(player)));
    hurt_held(ctx, player, main_hand, 1);
    InteractionResult::Success
}

// ---- PotionItem -------------------------------------------------------------------------------

/// vanilla `PotionItem.useOn`: a water potion turns `#convertible_to_mud` into mud.
fn potion(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, stack: &ItemStack) -> InteractionResult {
    let pos = hit.pos;
    let state = ctx.block_state(pos);
    let is_water = stack.component("minecraft:potion_contents").map(|t| crate::item::json_nbt::nbt_to_json(&t)).is_some_and(|j| {
        j.as_str().or_else(|| j.get("potion").and_then(|p| p.as_str())).map(mc_registry::qualified).as_deref() == Some("minecraft:water")
    });
    if hit.face == Direction::Down || !ctx.block_in_tag("minecraft:convertible_to_mud", state.block()) || !is_water {
        return InteractionResult::Pass;
    }
    ctx.play_block_sound(None, pos, "minecraft:entity.generic.splash", sound_source::BLOCKS, 1.0, 1.0);
    let glass = ItemStack::of("minecraft:glass_bottle", 1).unwrap_or(ItemStack::EMPTY);
    let result = create_filled_result(ctx, player, main_hand, glass, true);
    set_held(ctx, player, main_hand, result);
    for _ in 0..5 {
        let x = pos.x as f64 + ctx.level.random.next_double();
        let z = pos.z as f64 + ctx.level.random.next_double();
        let particle = crate::combat::packets::simple_particle("minecraft:splash");
        crate::combat::packets::send_particles(ctx, particle, Vec3::new(x, (pos.y + 1) as f64, z), 1, [0.0; 3], 1.0);
    }
    ctx.play_block_sound(None, pos, "minecraft:item.bottle.empty", sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::FLUID_PLACE, pos, None);
    ctx.set_block_and_update(pos, crate::block::ids::MUD.default_state());
    InteractionResult::Success
}

// ---- CompassItem ------------------------------------------------------------------------------

/// vanilla `CompassItem.useOn`: link to a lodestone.
fn compass(ctx: &mut Ctx, player: usize, main_hand: bool, hit: &BlockHit, stack: &ItemStack) -> InteractionResult {
    let pos = hit.pos;
    if ctx.block_state(pos).block() != crate::block::ids::LODESTONE {
        return InteractionResult::Pass;
    }
    ctx.play_block_sound(None, pos, "minecraft:item.lodestone_compass.lock", sound_source::PLAYERS, 1.0, 1.0);
    let dim = ctx.level.dim.name.clone();
    let tracker = {
        let mut target = mc_nbt::Compound::new();
        target.insert("dimension".into(), mc_nbt::Tag::String(dim));
        target.insert("pos".into(), mc_nbt::Tag::IntArray(vec![pos.x, pos.y, pos.z]));
        // `tracked` = true is the codec default (omitted like vanilla's encoder)
        let mut c = mc_nbt::Compound::new();
        c.insert("target".into(), mc_nbt::Tag::Compound(target));
        mc_nbt::Tag::Compound(c)
    };
    let creative = ctx.players[player].has_infinite_materials();
    if !creative && stack.count == 1 {
        let mut s = stack.clone();
        s.set_component("minecraft:lodestone_tracker", tracker);
        set_held(ctx, player, main_hand, s);
    } else {
        // vanilla: `transmuteCopy(COMPASS, 1)`, then the original is consumed
        let compass_id = mc_data::registries::ITEM.id_of("minecraft:compass").map(|i| i as i32).unwrap_or(stack.item);
        let mut one = stack.transmute_copy(compass_id, 1);
        one.set_component("minecraft:lodestone_tracker", tracker);
        consume_held(ctx, player, main_hand, 1);
        if !crate::menu::inventory::add(&mut ctx.players[player], &mut one) && !one.is_empty() {
            crate::entity::types::item::drop_from_player(ctx, player, one, false, false);
        }
        crate::game::inventory::send_all(&mut ctx.players[player]);
    }
    InteractionResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axe_rules() -> Vec<(String, String)> {
        // the vanilla data pack's axe transformer: (from, to) of every rule
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../reference/generated/data/minecraft/block_transformer/axe.json");
        let Ok(text) = std::fs::read_to_string(p) else { return Vec::new() };
        let v: Value = serde_json::from_str(&text).unwrap();
        let mut out = Vec::new();
        for t in v.as_array().unwrap() {
            let wax_off = t.get("particle").and_then(|p| p.as_str()) == Some("wax_off");
            if !wax_off {
                continue;
            }
            for r in t["block_state_provider"]["rules"].as_array().unwrap() {
                let from = r["if_true"]["blocks"].as_str().unwrap().to_owned();
                let to = r["then"]["source"]["id"].as_str().unwrap().to_owned();
                out.push((from, to));
            }
        }
        out
    }

    /// `WAXABLES` must be the inverse of vanilla's `WAX_OFF_BY_BLOCK` (the axe transformer's
    /// wax-off rules are generated from it).
    #[test]
    fn waxables_match_vanilla_wax_off_rules() {
        let rules = axe_rules();
        if rules.is_empty() {
            eprintln!("skipping: reference data missing");
            return;
        }
        for (waxed, unwaxed) in &rules {
            let u = Block::from_name(unwaxed).unwrap();
            assert_eq!(waxed_block(u).map(|b| b.name()), Some(waxed.as_str()), "{unwaxed}");
        }
        let all: usize = (0..mc_data::registries::BLOCK.len() as u16).filter(|&i| waxed_block(Block(i)).is_some()).count();
        assert_eq!(all, rules.len(), "every waxable block has a vanilla wax-off rule");
    }

    #[test]
    fn properties_are_copied_like_vanilla() {
        let log = BlockState::parse("minecraft:oak_log[axis=x]").unwrap();
        let stripped = with_properties_of(Block::from_name("minecraft:stripped_oak_log").unwrap().default_state(), log);
        assert_eq!(stripped, BlockState::parse("minecraft:stripped_oak_log[axis=x]").unwrap());
        let stairs =
            BlockState::parse("minecraft:exposed_cut_copper_stairs[facing=east,half=top,shape=outer_left,waterlogged=true]").unwrap();
        let waxed = get_waxed(stairs).unwrap();
        assert_eq!(
            waxed,
            BlockState::parse("minecraft:waxed_exposed_cut_copper_stairs[facing=east,half=top,shape=outer_left,waterlogged=true]").unwrap()
        );
        assert!(get_waxed(BlockState::parse("minecraft:stone").unwrap()).is_none());
    }

    use crate::block::testkit::{TestWorld, assert_state};
    use mc_protocol::types::Direction as D;

    fn stack(name: &str, n: i32) -> ItemStack {
        ItemStack::of(name, n).unwrap()
    }

    /// Hoe / shovel / axe / honeycomb / shears / flint and steel / fire charge / water bottle on
    /// a live level, in survival (durability, consumption) and creative (count kept).
    #[test]
    fn tools_transform_blocks_in_world() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let p = w.add_player("Tool", (0.5, -60.0, 0.5), "survival");
        let y = -61; // grass surface of the default flat preset
        // hoe: grass → farmland (moisture 0); not from below; not with a block above
        w.give_main_hand(p, stack("minecraft:iron_hoe", 1));
        assert_eq!(w.use_item_on(p, TestWorld::pos(2, y, 2), D::Down), InteractionResult::Pass);
        assert_state(&w, 2, y, 2, "grass_block[snowy=false]");
        assert_eq!(w.use_item_on(p, TestWorld::pos(2, y, 2), D::Up), InteractionResult::Success);
        assert_state(&w, 2, y, 2, "farmland[moisture=0]");
        assert_eq!(w.main_hand(p).damage_value(), 1);
        w.set(3, y + 1, 2, "minecraft:stone");
        assert_eq!(w.use_item_on(p, TestWorld::pos(3, y, 2), D::Up), InteractionResult::Pass);
        assert_state(&w, 3, y, 2, "grass_block[snowy=false]");
        w.set(4, y, 2, "minecraft:coarse_dirt");
        assert_eq!(w.use_item_on(p, TestWorld::pos(4, y, 2), D::North), InteractionResult::Success);
        assert_state(&w, 4, y, 2, "dirt");
        // rooted dirt: dirt + hanging roots popped from the clicked face (any face)
        w.set(5, y, 2, "minecraft:rooted_dirt");
        let before = w.g.levels[0].entities.len();
        assert_eq!(w.use_item_on(p, TestWorld::pos(5, y, 2), D::Up), InteractionResult::Success);
        assert_state(&w, 5, y, 2, "dirt");
        assert_eq!(w.g.levels[0].entities.len(), before + 1, "hanging roots dropped");
        assert_eq!(w.main_hand(p).damage_value(), 3);
        // shovel: grass → dirt path
        w.give_main_hand(p, stack("minecraft:stone_shovel", 1));
        assert_eq!(w.use_item_on(p, TestWorld::pos(2, y, 4), D::Up), InteractionResult::Success);
        assert_state(&w, 2, y, 4, "dirt_path");
        // axe: strip (axis kept), scrape, wax off
        w.give_main_hand(p, stack("minecraft:diamond_axe", 1));
        w.set(2, y + 1, 6, "minecraft:oak_log[axis=x]");
        assert_eq!(w.use_item_on(p, TestWorld::pos(2, y + 1, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 2, y + 1, 6, "stripped_oak_log[axis=x]");
        w.set(3, y + 1, 6, "minecraft:weathered_cut_copper_stairs[facing=east]");
        assert_eq!(w.use_item_on(p, TestWorld::pos(3, y + 1, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 3, y + 1, 6, "exposed_cut_copper_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]");
        w.set(4, y + 1, 6, "minecraft:waxed_copper_block");
        assert_eq!(w.use_item_on(p, TestWorld::pos(4, y + 1, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 4, y + 1, 6, "copper_block");
        assert_eq!(
            w.use_item_on(p, TestWorld::pos(4, y + 1, 6), D::Up),
            InteractionResult::Pass,
            "unaffected copper has nothing to remove"
        );
        assert_eq!(w.main_hand(p).damage_value(), 3);
        // honeycomb waxes and is consumed
        w.give_main_hand(p, stack("minecraft:honeycomb", 3));
        assert_eq!(w.use_item_on(p, TestWorld::pos(4, y + 1, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 4, y + 1, 6, "waxed_copper_block");
        assert_eq!(w.main_hand(p).count, 2);
        // flint and steel: fire on top of a block, lights an unlit campfire
        w.give_main_hand(p, stack("minecraft:flint_and_steel", 1));
        assert_eq!(w.use_item_on(p, TestWorld::pos(6, y, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 6, y + 1, 6, "fire[age=0,east=false,north=false,south=false,up=false,west=false]");
        w.set(6, y + 1, 8, "minecraft:campfire[lit=false]");
        assert_eq!(w.use_item_on(p, TestWorld::pos(6, y + 1, 8), D::Up), InteractionResult::Success);
        assert!(props::LIT.bool(w.block(6, y + 1, 8)));
        assert_eq!(w.main_hand(p).damage_value(), 2);
        // fire charge: consumed
        w.give_main_hand(p, stack("minecraft:fire_charge", 2));
        assert_eq!(w.use_item_on(p, TestWorld::pos(8, y, 6), D::Up), InteractionResult::Success);
        assert_eq!(w.block(8, y + 1, 6).block(), crate::block::ids::FIRE);
        assert_eq!(w.main_hand(p).count, 1);
        // water bottle: dirt → mud, empty bottle back
        w.set(8, y, 8, "minecraft:dirt");
        let mut water = stack("minecraft:potion", 1);
        water.set_component(
            "minecraft:potion_contents",
            mc_nbt::Tag::Compound(mc_nbt::Compound::from_iter([("potion".to_owned(), mc_nbt::Tag::String("minecraft:water".into()))])),
        );
        w.give_main_hand(p, water);
        assert_eq!(w.use_item_on(p, TestWorld::pos(8, y, 8), D::Up), InteractionResult::Success);
        assert_state(&w, 8, y, 8, "mud");
        assert_eq!(w.main_hand(p).item_name(), "minecraft:glass_bottle");
        // creative: the hoe keeps its durability, honeycomb its count
        w.run("gamemode creative Tool");
        w.give_main_hand(p, stack("minecraft:honeycomb", 3));
        w.set(10, y + 1, 6, "minecraft:copper_block");
        assert_eq!(w.use_item_on(p, TestWorld::pos(10, y + 1, 6), D::Up), InteractionResult::Success);
        assert_state(&w, 10, y + 1, 6, "waxed_copper_block");
        assert_eq!(w.main_hand(p).count, 3);
    }

    /// Flint and steel inside an obsidian frame lights a nether portal (BaseFireBlock.onPlace).
    #[test]
    fn flint_and_steel_lights_a_portal() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let p = w.add_player("Portal", (0.5, -60.0, 0.5), "creative");
        let y = -60;
        w.run(&format!("fill 0 {y} 4 3 {} 4 minecraft:obsidian", y + 4));
        w.run(&format!("fill 1 {} 4 2 {} 4 minecraft:air", y + 1, y + 3));
        w.give_main_hand(p, stack("minecraft:flint_and_steel", 1));
        assert_eq!(w.use_item_on(p, TestWorld::pos(1, y, 4), D::Up), InteractionResult::Success);
        for (x, yy) in [(1, y + 1), (2, y + 1), (1, y + 3), (2, y + 3)] {
            assert_state(&w, x, yy, 4, "nether_portal[axis=x]");
        }
    }

    #[test]
    fn bare_states_parse() {
        let v: Value = serde_json::json!({"id": "minecraft:farmland", "properties": {"moisture": "0"}});
        assert_eq!(state_of(&v), BlockState::parse("minecraft:farmland[moisture=0]"));
    }
}
