//! Dispensers and droppers: vanilla `DispenserBlock` (`neighborChanged` trigger → 4-tick
//! scheduled tick → `dispenseFrom`), `DispenserBlockEntity.getRandomSlot` (level random),
//! `DropperBlock.dispenseFrom` (into the container in front through
//! `HopperBlockEntity.addItem`, else dropped), `DefaultDispenseItemBehavior` (item entity with
//! the vanilla triangle spread, events 1000 / 2000) and the registered behaviours mcrs models:
//! buckets (fill / empty, fish and powder snow buckets), bone meal, flint and steel, TNT,
//! arrows, honeycomb, glass bottles (water), water potions (mud), glowstone (respawn anchors).
//!
//! Other registered behaviours (snowballs, eggs, potions, fireworks, fire charges, wind charges,
//! experience bottles, boats, minecarts, shulker boxes, carved pumpkins and skulls, shears,
//! armor on mobs, spawn eggs, saddles / chests on animals, brushes) are reported as
//! `unimplemented` and fail like an `OptionalDispenseItemBehavior` that found nothing to do
//! (event 1001, item kept).
//!
//! OWNERSHIP: gameplay (blocks).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::block::PosExt;
use crate::block::props;
use crate::block_entity::hopper::{From, Io, add_item, container_at};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

/// vanilla `DispenserBlock.neighborChanged`
pub fn neighbor_changed(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let signal = ctx.has_neighbor_signal(pos) || ctx.has_neighbor_signal(pos.above());
    let triggered = props::TRIGGERED.bool(state);
    if signal && !triggered {
        ctx.schedule_tick(pos, state.block(), 4);
        ctx.set_block(pos, props::TRIGGERED.with_bool(state, true), crate::block::flags::UPDATE_CLIENTS);
    } else if !signal && triggered {
        ctx.set_block(pos, props::TRIGGERED.with_bool(state, false), crate::block::flags::UPDATE_CLIENTS);
    }
}

/// `Direction.get3DDataValue`
fn dir_id(d: Direction) -> i32 {
    Direction::ALL.iter().position(|x| *x == d).unwrap_or(0) as i32
}

fn facing(state: BlockState) -> Direction {
    props::FACING.dir(state).unwrap_or(Direction::North)
}

fn items(ctx: &Ctx, pos: BlockPos) -> Vec<ItemStack> {
    ctx.level.block_entity(pos).and_then(|b| b.logic.container_ref()).cloned().unwrap_or_default()
}

fn set_item(ctx: &mut Ctx, pos: BlockPos, slot: usize, stack: ItemStack) {
    crate::menu::container::set_block_entity_item(ctx, pos, slot, stack);
}

/// vanilla `DispenserBlockEntity.getRandomSlot` (reservoir sampling with the level random)
fn random_slot(ctx: &mut Ctx, pos: BlockPos) -> Option<usize> {
    crate::loot::unpack_container(ctx, pos, None);
    let items = items(ctx, pos);
    let mut slot = None;
    let mut odds = 1;
    for (i, s) in items.iter().enumerate() {
        if !s.is_empty() {
            let o = odds;
            odds += 1;
            if ctx.level.random.next_int_bound(o) == 0 {
                slot = Some(i);
            }
        }
    }
    slot
}

/// vanilla `DispenserBlock.tick` → `dispenseFrom` (droppers: `DropperBlock.dispenseFrom`)
pub fn tick(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let dropper = state.block().name() == "minecraft:dropper";
    if ctx.level.block_entity(pos).is_none() {
        tracing::warn!("Ignoring dispensing attempt for Dispenser without matching block entity at {pos:?}");
        return;
    }
    let Some(slot) = random_slot(ctx, pos) else {
        ctx.level_event(None, 1001, pos, 0);
        if !dropper {
            ctx.game_event(crate::block::game_event::BLOCK_ACTIVATE, pos, None);
        }
        return;
    };
    let stack = items(ctx, pos)[slot].clone();
    if dropper {
        if stack.is_empty() {
            return;
        }
        let dir = facing(ctx.block_state(pos));
        let remaining = match container_at(ctx, pos.relative(dir)) {
            None => dispense_default(ctx, pos, state, stack),
            Some(c) => {
                let mut io = Io { ctx, me: None };
                let left = add_item(&mut io, From::Other, c, stack.copy_with_count(1), Some(dir.opposite()));
                let mut r = stack.clone();
                if left.is_empty() {
                    r.shrink(1);
                }
                r
            }
        };
        set_item(ctx, pos, slot, remaining);
        return;
    }
    let out = dispense(ctx, pos, state, stack);
    if let Some(out) = out {
        set_item(ctx, pos, slot, out);
    }
}

/// vanilla `DispenserBlock.getDefaultDispenseMethod` + `DISPENSER_REGISTRY`: the behaviour's
/// result (`None` = `NOOP`).
fn dispense(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: ItemStack) -> Option<ItemStack> {
    let name = stack.item_name();
    let class = |c: &str| crate::block::registry::item_is_instance(stack.item, c);
    if class("BucketItem") || class("SolidBucketItem") {
        return Some(if name == "minecraft:bucket" { bucket_fill(ctx, pos, state, stack) } else { bucket_empty(ctx, pos, state, stack) });
    }
    if class("BoneMealItem") {
        return Some(optional(ctx, pos, state, stack, bone_meal));
    }
    if class("FlintAndSteelItem") {
        return Some(optional(ctx, pos, state, stack, flint_and_steel));
    }
    if name == "minecraft:tnt" {
        return Some(dispense_tnt(ctx, pos, state, stack));
    }
    if class("ArrowItem") && !class("SpectralArrowItem") && !class("TippedArrowItem") {
        return Some(dispense_projectile(ctx, pos, state, stack, Proj::Arrow));
    }
    {
        use crate::entity::types::thrown::ThrownKind;
        let thrown = [
            ("SnowballItem", ThrownKind::Snowball),
            ("EggItem", ThrownKind::Egg),
            ("SplashPotionItem", ThrownKind::SplashPotion),
            ("LingeringPotionItem", ThrownKind::LingeringPotion),
            ("ExperienceBottleItem", ThrownKind::ExperienceBottle),
        ];
        for (c, k) in thrown {
            if class(c) {
                return Some(dispense_projectile(ctx, pos, state, stack, Proj::Thrown(k)));
            }
        }
    }
    if class("FireworkRocketItem") {
        return Some(dispense_projectile(ctx, pos, state, stack, Proj::Firework));
    }
    if class("TridentItem") {
        return Some(dispense_projectile(ctx, pos, state, stack, Proj::Trident));
    }
    if name == "minecraft:honeycomb" {
        return Some(optional(ctx, pos, state, stack, honeycomb));
    }
    if name == "minecraft:glass_bottle" {
        return Some(glass_bottle(ctx, pos, state, stack));
    }
    if name == "minecraft:glowstone" {
        return Some(optional(ctx, pos, state, stack, glowstone));
    }
    for (c, what) in [
        ("FireChargeItem", "fire charges"),
        ("WindChargeItem", "wind charges"),
        ("SpectralArrowItem", "spectral arrows"),
        ("TippedArrowItem", "tipped arrows"),
        ("BoatItem", "boats"),
        ("MinecartItem", "minecarts"),
        ("ShearsItem", "shears"),
        ("BrushItem", "brushes"),
        ("SpawnEggItem", "spawn eggs"),
    ] {
        if class(c) {
            once(&format!("dispensing {what}"));
            ctx.level_event(None, 1001, pos, 0);
            return Some(stack);
        }
    }
    if name.ends_with("shulker_box")
        || name == "minecraft:carved_pumpkin"
        || name == "minecraft:wither_skeleton_skull"
        || name == "minecraft:saddle"
        || name.ends_with("_harness")
    {
        once(&format!("dispensing {name}"));
        ctx.level_event(None, 1001, pos, 0);
        return Some(stack);
    }
    if name == "minecraft:potion" && is_water_potion(&stack) {
        return Some(water_potion(ctx, pos, state, stack));
    }
    if stack.has_component("minecraft:equippable") && equip_player_in_front(ctx, pos, state, &stack) {
        let mut s = stack;
        s.shrink(1);
        ctx.level_event(None, 1000, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(facing(state)));
        return Some(s);
    }
    Some(dispense_default(ctx, pos, state, stack))
}

/// vanilla `DispenserBlock.getDispensePosition(source, 0.7, ZERO)`
fn dispense_position(pos: BlockPos, dir: Direction) -> Vec3 {
    let (sx, sy, sz) = dir.offset();
    Vec3::new(pos.x as f64 + 0.5 + 0.7 * sx as f64, pos.y as f64 + 0.5 + 0.7 * sy as f64, pos.z as f64 + 0.5 + 0.7 * sz as f64)
}

/// vanilla `RandomSource.triangle(mean, spread)`
fn triangle(ctx: &mut Ctx, mean: f64, spread: f64) -> f64 {
    let a = ctx.level.random.next_double();
    let b = ctx.level.random.next_double();
    mean + spread * (a - b)
}

/// vanilla `DefaultDispenseItemBehavior.spawnItem(level, stack, accuracy, direction, position)`
pub fn spawn_item(ctx: &mut Ctx, stack: ItemStack, accuracy: i32, dir: Direction, at: Vec3) {
    let y = if matches!(dir, Direction::Up | Direction::Down) { at.y - 0.125 } else { at.y - 0.15625 };
    let mut e = crate::entity::types::item::new_item_entity(ctx, Vec3::new(at.x, y, at.z), stack);
    let pow = ctx.level.random.next_double() * 0.1 + 0.2;
    let (sx, _, sz) = dir.offset();
    let spread = 0.0172275 * accuracy as f64;
    let dx = triangle(ctx, sx as f64 * pow, spread);
    let dy = triangle(ctx, 0.2, spread);
    let dz = triangle(ctx, sz as f64 * pow, spread);
    e.base.delta = Vec3::new(dx, dy, dz);
    ctx.add_fresh_entity(e);
}

/// vanilla `DefaultDispenseItemBehavior.dispense` (execute + sound 1000 + smoke 2000)
fn dispense_default(ctx: &mut Ctx, pos: BlockPos, state: BlockState, mut stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    let one = stack.split(1);
    spawn_item(ctx, one, 6, dir, dispense_position(pos, dir));
    ctx.level_event(None, 1000, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    stack
}

/// vanilla `OptionalDispenseItemBehavior`: `execute` sets success; sound 1000 or 1001, smoke.
fn optional(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    stack: ItemStack,
    f: fn(&mut Ctx, BlockPos, Direction, ItemStack) -> (bool, ItemStack),
) -> ItemStack {
    let dir = facing(state);
    let (success, out) = f(ctx, pos, dir, stack);
    ctx.level_event(None, if success { 1000 } else { 1001 }, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    out
}

/// vanilla `DefaultDispenseItemBehavior.consumeWithRemainder`
fn consume_with_remainder(ctx: &mut Ctx, pos: BlockPos, state: BlockState, mut stack: ItemStack, remainder: ItemStack) -> ItemStack {
    stack.shrink(1);
    if stack.is_empty() {
        return remainder;
    }
    // addToInventoryOrDispense: DispenserBlockEntity.insertItem, else spawn the rest
    let mut rest = remainder;
    if let Some(items) = ctx.level.block_entity_mut(pos).and_then(|b| b.logic.container()) {
        for slot in items.iter_mut() {
            if slot.is_empty() {
                *slot = rest;
                rest = ItemStack::EMPTY;
                break;
            }
            if crate::item::same_item_same_components(slot, &rest) {
                let n = rest.count.min(slot.max_stack_size() - slot.count).max(0);
                slot.grow(n);
                rest.shrink(n);
                if rest.is_empty() {
                    break;
                }
            }
        }
    }
    if !rest.is_empty() {
        let dir = facing(state);
        spawn_item(ctx, rest, 6, dir, dispense_position(pos, dir));
        ctx.level_event(None, 1000, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(dir));
    }
    stack
}

/// the filled-bucket behaviour (`DispensibleContainerItem.emptyContents(null, …)`)
fn bucket_empty(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    let target = pos.relative(dir);
    let ok = if crate::block::registry::item_is_instance(stack.item, "SolidBucketItem") {
        // SolidBucketItem.emptyContents: an empty block in the world gets the block
        let b = crate::block::place::item_block(&stack);
        if ctx.inside_build_height(target.y)
            && ctx.block_state(target).is_air()
            && let Some(b) = b
        {
            ctx.set_block_and_update(target, b.default_state());
            ctx.game_event(crate::block::game_event::FLUID_PLACE, target, None);
            ctx.play_block_sound(None, target, "minecraft:item.bucket.empty_powder_snow", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
            true
        } else {
            false
        }
    } else {
        let content = crate::item::bucket::bucket_content(&stack);
        let mob = crate::item::bucket::mob_bucket(&stack);
        let ok = crate::item::bucket::empty_contents(ctx, None, target, None, content, mob.map(|m| m.1));
        if ok && mob.is_some() {
            once("fish / axolotl / tadpole buckets from dispensers (the mob is not spawned)");
        }
        ok
    };
    if ok {
        let bucket = ItemStack::of("minecraft:bucket", 1).unwrap_or(ItemStack::EMPTY);
        let out = consume_with_remainder(ctx, pos, state, stack, bucket);
        ctx.level_event(None, 1000, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(dir));
        return out;
    }
    let out = dispense_default(ctx, pos, state, stack);
    // the outer DefaultDispenseItemBehavior.dispense plays its sound/animation again
    ctx.level_event(None, 1000, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    out
}

/// the empty-bucket behaviour (`BucketPickup.pickupBlock(null, …)`)
fn bucket_fill(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    let target = pos.relative(dir);
    let s = ctx.block_state(target);
    let pickup = crate::fluid::container::is_bucket_pickup(s.block())
        || s.block() == crate::block::ids::WATER
        || s.block() == crate::block::ids::LAVA;
    if pickup && let Some(taken) = crate::fluid::container::pickup_block(ctx, target, s) {
        ctx.game_event(crate::block::game_event::FLUID_PICKUP, target, None);
        let filled = ItemStack::of(taken, 1).unwrap_or(ItemStack::EMPTY);
        let out = consume_with_remainder(ctx, pos, state, stack, filled);
        ctx.level_event(None, 1000, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(dir));
        return out;
    }
    let mut stack = stack;
    let one = stack.split(1);
    spawn_item(ctx, one, 6, dir, dispense_position(pos, dir));
    ctx.level_event(None, 1000, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    stack
}

/// vanilla bone meal behaviour (`BoneMealItem.growCrop` / `growWaterPlant` + event 1505)
fn bone_meal(ctx: &mut Ctx, pos: BlockPos, dir: Direction, mut stack: ItemStack) -> (bool, ItemStack) {
    let target = pos.relative(dir);
    let grown = crate::block::bonemeal::grow_crop(ctx, target, crate::block::bonemeal::Source::Interaction);
    let ok = grown || crate::block::bonemeal::grow_water_plant(ctx, target, None);
    if ok {
        stack.shrink(1);
        ctx.level_event(None, 1505, target, 15);
    }
    (ok, stack)
}

/// vanilla `FlintAndSteelDispenseItemBehavior`
fn flint_and_steel(ctx: &mut Ctx, pos: BlockPos, dir: Direction, mut stack: ItemStack) -> (bool, ItemStack) {
    let target = pos.relative(dir);
    let s = ctx.block_state(target);
    let mut ok = true;
    if crate::block::behaviours::fire::can_be_placed_at(ctx, target, dir) {
        let fire = crate::block::behaviours::fire::base_fire_state(ctx, target);
        ctx.set_block_and_update(target, fire);
        ctx.game_event(crate::block::game_event::BLOCK_PLACE, target, None);
    } else if crate::item::use_on::can_light(ctx, s) {
        ctx.set_block_and_update(target, props::LIT.with_bool(s, true));
        ctx.game_event(crate::block::game_event::BLOCK_CHANGE, target, None);
    } else if s.block() == crate::block::ids::TNT {
        if crate::redstone::tnt::prime(ctx, target, None) {
            ctx.remove_block(target, false);
        } else {
            ok = false;
        }
    }
    // vanilla quirk: nothing to light still counts as a success (durability, click sound)
    if ok {
        let broke = crate::combat::equipment::hurt_and_break(&mut stack, 1, false, &mut ctx.level.random);
        if broke {
            stack = ItemStack::EMPTY;
        }
    }
    (ok, stack)
}

/// vanilla TNT behaviour: a primed TNT at the target block's bottom centre
fn dispense_tnt(ctx: &mut Ctx, pos: BlockPos, state: BlockState, mut stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    // OptionalDispenseItemBehavior: fails while tnt_explodes is off
    if !ctx.rule_bool("minecraft:tnt_explodes") {
        ctx.level_event(None, 1001, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(dir));
        return stack;
    }
    let target = pos.relative(dir);
    let at = Vec3::new(target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5);
    crate::entity::types::primed_tnt::spawn(ctx, at, None, None);
    ctx.play_sound(None, at, "minecraft:entity.tnt.primed", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event("minecraft:entity_place", target, None);
    stack.shrink(1);
    ctx.level_event(None, 1000, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    stack
}

/// The projectile of a `ProjectileItem` dispense behaviour.
#[derive(Clone, Copy)]
enum Proj {
    Arrow,
    Trident,
    Thrown(crate::entity::types::thrown::ThrownKind),
    Firework,
}

/// vanilla `ProjectileDispenseBehavior.execute` (`asProjectile` at the config's position,
/// `spawnProjectileUsingShoot` along the facing with the config's power / uncertainty) and its
/// sound (1002, fireworks 1004).
fn dispense_projectile(ctx: &mut Ctx, pos: BlockPos, state: BlockState, mut stack: ItemStack, kind: Proj) -> ItemStack {
    use crate::entity::types::thrown::ThrownKind;
    let dir = facing(state);
    let (sx, sy, sz) = dir.offset();
    let center = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
    // DispenseConfig: position function, power, uncertainty, sound
    let (at, power, uncertainty, event) = match kind {
        Proj::Firework => {
            let k = 0.5000099999997474;
            (Vec3::new(center.x + sx as f64 * k, center.y + sy as f64 * k, center.z + sz as f64 * k), 0.5f32, 1.0f32, 1004)
        }
        _ => {
            // DispenserBlock.getDispensePosition(source, 0.7, (0, 0.1, 0))
            let at = Vec3::new(center.x + 0.7 * sx as f64, center.y + 0.7 * sy as f64 + 0.1, center.z + 0.7 * sz as f64);
            let (p, u) = match kind {
                Proj::Thrown(ThrownKind::SplashPotion | ThrownKind::LingeringPotion | ThrownKind::ExperienceBottle) => {
                    (1.1f32 * 1.25, 6.0f32 * 0.5)
                }
                _ => (1.1, 6.0),
            };
            (at, p, u, 1002)
        }
    };
    let one = stack.copy_with_count(1);
    let (xd, yd, zd) = (sx as f64, sy as f64, sz as f64);
    let e = match kind {
        Proj::Arrow => {
            let mut logic = crate::entity::types::arrow::ArrowEntity::new(rand::random());
            logic.pickup_item = one;
            logic.pickup = crate::entity::types::arrow::Pickup::Allowed;
            let id = ctx.ids.allocate();
            let mut e = crate::entity::Entity::new(crate::entity::types::kind("minecraft:arrow"), id, at, Box::new(logic));
            let crate::entity::Entity { base, logic } = &mut e;
            if let Some(a) = logic.as_any_mut().downcast_mut::<crate::entity::types::arrow::ArrowEntity>() {
                a.shoot(base, xd, yd, zd, power, uncertainty);
            }
            e
        }
        Proj::Trident => {
            // TridentItem.asProjectile: a ThrownTrident with pickup ALLOWED
            let mut logic = crate::entity::types::arrow::ArrowEntity::new_trident(rand::random());
            logic.pickup = crate::entity::types::arrow::Pickup::Allowed;
            let id = ctx.ids.allocate();
            let mut e = crate::entity::Entity::new(
                crate::entity::types::kind("minecraft:trident"),
                id,
                at,
                Box::new(crate::entity::types::arrow::ArrowEntity::new_trident(0)),
            );
            logic.set_trident_item(&mut e.base, &one);
            logic.shoot(&mut e.base, xd, yd, zd, power, uncertainty);
            e.logic = Box::new(logic);
            e
        }
        Proj::Thrown(k) => {
            let mut e = crate::entity::types::thrown::new_at(ctx, k, at, &one);
            let crate::entity::Entity { base, logic } = &mut e;
            if let Some(t) = logic.as_any_mut().downcast_mut::<crate::entity::types::thrown::Thrown>() {
                t.core.shoot(base, xd, yd, zd, power, uncertainty);
            }
            e
        }
        Proj::Firework => {
            let mut e = crate::entity::types::firework::new_rocket(ctx, at, &one, None, true);
            let crate::entity::Entity { base, logic } = &mut e;
            if let Some(f) = logic.as_any_mut().downcast_mut::<crate::entity::types::firework::FireworkRocket>() {
                f.core.shoot(base, xd, yd, zd, power, uncertainty);
            }
            e
        }
    };
    ctx.add_fresh_entity(e);
    stack.shrink(1);
    ctx.level_event(None, event, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    stack
}

/// vanilla honeycomb behaviour: wax the block in front
fn honeycomb(ctx: &mut Ctx, pos: BlockPos, dir: Direction, mut stack: ItemStack) -> (bool, ItemStack) {
    let target = pos.relative(dir);
    let s = ctx.block_state(target);
    match crate::item::use_on::get_waxed(s) {
        Some(w) => {
            ctx.set_block_and_update(target, w);
            ctx.level_event(None, 3003, target, 0);
            stack.shrink(1);
            (true, stack)
        }
        None => (false, stack),
    }
}

/// vanilla glowstone behaviour: charge a respawn anchor in front
fn glowstone(ctx: &mut Ctx, pos: BlockPos, dir: Direction, mut stack: ItemStack) -> (bool, ItemStack) {
    let target = pos.relative(dir);
    let s = ctx.block_state(target);
    if s.block().name() == "minecraft:respawn_anchor" {
        let c = props::CHARGES.int(s);
        if c < 4 {
            // RespawnAnchorBlock.charge(null, level, pos, state)
            ctx.set_block(target, props::CHARGES.with_int(s, c + 1), crate::block::flags::UPDATE_ALL);
            ctx.game_event(crate::block::game_event::BLOCK_CHANGE, target, None);
            ctx.play_sound(
                None,
                Vec3::new(target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5),
                "minecraft:block.respawn_anchor.charge",
                crate::game::ctx::sound_source::BLOCKS,
                1.0,
                1.0,
            );
            stack.shrink(1);
            return (true, stack);
        }
        return (false, stack);
    }
    // not an anchor: DefaultDispenseItemBehavior.execute (drop one)
    let one = stack.split(1);
    spawn_item(ctx, one, 6, dir, dispense_position(pos, dir));
    (true, stack)
}

/// vanilla glass bottle behaviour: fill from a water source / water in front
fn glass_bottle(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    let target = pos.relative(dir);
    if ctx.fluid_state(target).is_water() {
        let mut water = ItemStack::of("minecraft:potion", 1).unwrap_or(ItemStack::EMPTY);
        let mut pc = mc_nbt::Compound::new();
        pc.insert("potion".into(), mc_nbt::Tag::String("minecraft:water".into()));
        water.set_component("minecraft:potion_contents", mc_nbt::Tag::Compound(pc));
        ctx.game_event(crate::block::game_event::FLUID_PICKUP, target, None);
        let out = consume_with_remainder(ctx, pos, state, stack, water);
        ctx.level_event(None, 1000, pos, 0);
        ctx.level_event(None, 2000, pos, dir_id(dir));
        return out;
    }
    if ctx.block_in_tag("minecraft:beehives", ctx.block_state(target).block()) {
        once("dispensing glass bottles into beehives (honey)");
    }
    ctx.level_event(None, 1001, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    stack
}

fn is_water_potion(stack: &ItemStack) -> bool {
    stack.component("minecraft:potion_contents").map(|t| crate::item::json_nbt::nbt_to_json(&t)).is_some_and(|j| {
        j.as_str().or_else(|| j.get("potion").and_then(|p| p.as_str())).map(mc_registry::qualified).as_deref() == Some("minecraft:water")
    })
}

/// vanilla water potion behaviour: `#convertible_to_mud` in front becomes mud
fn water_potion(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: ItemStack) -> ItemStack {
    let dir = facing(state);
    let target = pos.relative(dir);
    let s = ctx.block_state(target);
    if !ctx.block_in_tag("minecraft:convertible_to_mud", s.block()) {
        return dispense_default(ctx, pos, state, stack);
    }
    for _ in 0..5 {
        let x = target.x as f64 + ctx.level.random.next_double();
        let z = target.z as f64 + ctx.level.random.next_double();
        let particle = crate::combat::packets::simple_particle("minecraft:splash");
        crate::combat::packets::send_particles(ctx, particle, Vec3::new(x, (target.y + 1) as f64, z), 1, [0.0; 3], 1.0);
    }
    ctx.play_block_sound(None, target, "minecraft:item.bottle.empty", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::FLUID_PLACE, target, None);
    ctx.set_block_and_update(target, crate::block::ids::MUD.default_state());
    let bottle = ItemStack::of("minecraft:glass_bottle", 1).unwrap_or(ItemStack::EMPTY);
    let out = consume_with_remainder(ctx, pos, state, stack, bottle);
    ctx.level_event(None, 1000, pos, 0);
    ctx.level_event(None, 2000, pos, dir_id(dir));
    out
}

/// `EquipmentDispenseItemBehavior.dispenseEquipment` for a player standing in front (mobs are
/// not handled: their equipment takes the default path).
fn equip_player_in_front(ctx: &mut Ctx, pos: BlockPos, state: BlockState, stack: &ItemStack) -> bool {
    let target = pos.relative(facing(state));
    let Some(slot) = crate::combat::items::equippable_slot(stack) else { return false };
    let storage = match slot {
        crate::combat::items::Slot::Head => 5,
        crate::combat::items::Slot::Chest => 6,
        crate::combat::items::Slot::Legs => 7,
        crate::combat::items::Slot::Feet => 8,
        _ => return false,
    };
    let bb = crate::physics::Aabb::new(
        target.x as f64,
        target.y as f64,
        target.z as f64,
        target.x as f64 + 1.0,
        target.y as f64 + 1.0,
        target.z as f64 + 1.0,
    );
    let found = ctx.level_players().find(|&i| {
        let p = &ctx.players[i];
        !p.is_spectator() && p.health > 0.0 && p.bounding_box().intersects(&bb) && p.inventory[storage].is_empty()
    });
    let Some(i) = found else { return false };
    ctx.players[i].inventory[storage] = stack.copy_with_count(1);
    crate::game::inventory::send_slot(&mut ctx.players[i], storage);
    true
}
