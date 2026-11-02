//! Buckets and glass bottles (vanilla `BucketItem`, `MobBucketItem`, `BottleItem` `use`, and
//! `DispensibleContainerItem.emptyContents` for dispensers): the player's view raycast (outline
//! shapes, `ClipContext.Fluid.SOURCE_ONLY` / `NONE`), picking fluids up through agent B's
//! `BucketPickup` (`fluid::container::pickup_block`), placing them (Nether evaporation,
//! `LiquidBlockContainer` waterlogging, replacing non-solid blocks), fish/axolotl/tadpole
//! buckets spawning their mob, the `filled_bucket` / `placed_block` triggers and `used` stats.
//!
//! Milk buckets are consumables (`item::use_item`); powder snow buckets are block items
//! (`SolidBucketItem`, `game::gamemode::use_item_on`).
//!
//! OWNERSHIP: gameplay (items).

use mc_data::{BlockState, EntityKind};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::{InteractionResult, flags};
use crate::fluid::container::{LiquidUser, can_place_liquid, is_liquid_block_container, place_liquid};
use crate::fluid::{FluidKind, FluidState};
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;
use crate::item::use_on::create_filled_result;
use crate::physics::raycast::{self, ClipBlock, ClipFluid};

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

/// The fluid a bucket item holds (vanilla `BucketItem.content`).
pub fn bucket_content(stack: &ItemStack) -> FluidKind {
    match stack.item_name() {
        "minecraft:water_bucket"
        | "minecraft:cod_bucket"
        | "minecraft:salmon_bucket"
        | "minecraft:pufferfish_bucket"
        | "minecraft:tropical_fish_bucket"
        | "minecraft:axolotl_bucket"
        | "minecraft:tadpole_bucket" => FluidKind::Water,
        "minecraft:lava_bucket" => FluidKind::Lava,
        _ => FluidKind::Empty,
    }
}

/// vanilla `MobBucketItem` (entity type, empty sound).
pub fn mob_bucket(stack: &ItemStack) -> Option<(&'static str, &'static str)> {
    Some(match stack.item_name() {
        "minecraft:pufferfish_bucket" => ("minecraft:pufferfish", "minecraft:item.bucket.empty_fish"),
        "minecraft:salmon_bucket" => ("minecraft:salmon", "minecraft:item.bucket.empty_fish"),
        "minecraft:cod_bucket" => ("minecraft:cod", "minecraft:item.bucket.empty_fish"),
        "minecraft:tropical_fish_bucket" => ("minecraft:tropical_fish", "minecraft:item.bucket.empty_fish"),
        "minecraft:axolotl_bucket" => ("minecraft:axolotl", "minecraft:item.bucket.empty_axolotl"),
        "minecraft:sulfur_cube_bucket" => ("minecraft:sulfur_cube", "minecraft:item.bucket.empty_sulfur_cube"),
        "minecraft:tadpole_bucket" => ("minecraft:tadpole", "minecraft:item.bucket.empty_tadpole"),
        _ => return None,
    })
}

/// vanilla `Item.getPlayerPOVHitResult(level, player, fluid)`: from the eyes along the view
/// vector, `blockInteractionRange` long, outline shapes.
pub fn player_pov_hit(ctx: &Ctx, player: usize, fluid: ClipFluid) -> raycast::BlockHit {
    let p = &ctx.players[player];
    let eye = p.eye_pos();
    let v = crate::physics::view_vector(p.x_rot, p.y_rot);
    let r = p.block_interaction_range();
    let to = Vec3::new(eye.x + v.x * r, eye.y + v.y * r, eye.z + v.z * r);
    let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(p.pos.y), descending: p.sneaking, is_player: true };
    raycast::clip_fluid(&*ctx.level, eye, to, ClipBlock::Outline, fluid, &cctx)
}

/// vanilla `Player.mayUseItemAt(pos, direction, stack)`
fn may_use_item_at(ctx: &Ctx, player: usize, stack: &ItemStack) -> bool {
    if ctx.players[player].abilities.may_build {
        return true;
    }
    if stack.has_component("minecraft:can_place_on") {
        once("adventure-mode can_place_on predicates");
    }
    false
}

/// vanilla `BucketItem.getEmptySuccessItem`
fn empty_success_item(ctx: &Ctx, player: usize, stack: &ItemStack) -> ItemStack {
    if !ctx.players[player].has_infinite_materials() {
        ItemStack::of("minecraft:bucket", 1).unwrap_or(ItemStack::EMPTY)
    } else {
        stack.clone()
    }
}

/// vanilla `BucketItem.use` (incl. `MobBucketItem`): returns the result and
/// `heldItemTransformedTo`.
pub fn use_bucket(ctx: &mut Ctx, player: usize, main_hand: bool, stack: &ItemStack) -> (InteractionResult, Option<ItemStack>) {
    let content = bucket_content(stack);
    let mob = mob_bucket(stack);
    let fluid_mode = if content == FluidKind::Empty && mob.is_none() { ClipFluid::SourceOnly } else { ClipFluid::None };
    let hit = player_pov_hit(ctx, player, fluid_mode);
    if hit.miss {
        return (InteractionResult::Pass, None);
    }
    let pos = hit.pos;
    let dir = hit.direction.to_direction();
    let offset_pos = pos.relative(dir);
    if !crate::game::gamemode::may_interact(ctx, player, pos) || !may_use_item_at(ctx, player, stack) {
        return (InteractionResult::Fail, None);
    }
    let clicked = ctx.block_state(pos);
    let place_pos = if is_liquid_block_container(clicked.block()) && content == FluidKind::Water { pos } else { offset_pos };
    let bhit = crate::block::BlockHit { pos, face: dir, location: hit.location, inside: hit.inside };
    if empty_contents(ctx, Some(player), place_pos, Some(&bhit), content, mob.map(|m| m.1)) {
        if let Some((kind, _)) = mob {
            // MobBucketItem.checkExtraContent
            spawn_bucket_mob(ctx, stack, kind, place_pos);
            ctx.game_event("minecraft:entity_place", place_pos, Some(crate::block::game_event::EventSource::Player(player)));
        }
        if content != FluidKind::Empty {
            crate::advancement::triggers::placed_block(ctx, player, place_pos, stack);
        }
        crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
        let empty = empty_success_item(ctx, player, stack);
        let result = create_filled_result(ctx, player, main_hand, empty, true);
        return (InteractionResult::Success, Some(result));
    }
    if content == FluidKind::Empty && mob.is_none() {
        let state = ctx.block_state(pos);
        if crate::fluid::container::is_bucket_pickup(state.block())
            || state.block() == crate::block::ids::WATER
            || state.block() == crate::block::ids::LAVA
        {
            let sound = pickup_sound(state);
            if let Some(taken) = crate::fluid::container::pickup_block(ctx, pos, state) {
                let taken = ItemStack::of(taken, 1).unwrap_or(ItemStack::EMPTY);
                crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
                if let Some(s) = sound {
                    // Player.playSound: at the player, to everyone but the player
                    let at = ctx.players[player].pos;
                    ctx.play_sound(Some(player), at, s, sound_source::PLAYERS, 1.0, 1.0);
                }
                ctx.game_event(crate::block::game_event::FLUID_PICKUP, pos, Some(crate::block::game_event::EventSource::Player(player)));
                let result = create_filled_result(ctx, player, main_hand, taken.clone(), true);
                crate::advancement::triggers::filled_bucket(ctx, player, &taken);
                return (InteractionResult::Success, Some(result));
            }
        }
    }
    (InteractionResult::Fail, None)
}

/// vanilla `BucketPickup.getPickupSound` of the block at the hit.
fn pickup_sound(state: BlockState) -> Option<&'static str> {
    let b = state.block();
    if b == crate::block::ids::LAVA {
        Some("minecraft:item.bucket.fill_lava")
    } else if b == crate::block::ids::POWDER_SNOW {
        Some("minecraft:item.bucket.fill_powder_snow")
    } else {
        Some("minecraft:item.bucket.fill")
    }
}

/// vanilla `BlockBehaviour.canBeReplaced(state, fluid)`: replaceable or not solid (end portals
/// and gateways never).
fn can_be_replaced_by_fluid(state: BlockState) -> bool {
    let b = state.block();
    if b == crate::block::ids::END_PORTAL || b == crate::block::ids::END_GATEWAY {
        return false;
    }
    state.is_replaceable() || !state.physical().solid
}

/// vanilla `BucketItem.emptyContents(user, level, pos, hitResult)` (+ `MobBucketItem`'s empty
/// sound): place `content` at `pos`. `mob_sound` = `Some(empty sound)` for mob buckets.
pub fn empty_contents(
    ctx: &mut Ctx,
    user: Option<usize>,
    pos: BlockPos,
    hit: Option<&crate::block::BlockHit>,
    content: FluidKind,
    mob_sound: Option<&str>,
) -> bool {
    let Some(fam) = content.family() else {
        // MobBucketItem with Fluids.EMPTY (sulfur cube): only the sound
        if let Some(s) = mob_sound {
            ctx.play_block_sound(user, pos, s, sound_source::NEUTRAL, 1.0, 1.0);
            return true;
        }
        return false;
    };
    let state = ctx.block_state(pos);
    let b = state.block();
    let may_replace = can_be_replaced_by_fluid(state);
    let shift = user.is_some_and(|i| ctx.players[i].sneaking);
    let creative = user.is_some_and(|i| ctx.players[i].has_infinite_materials());
    let luser = user.map(|_| LiquidUser { creative_player: creative });
    let can_place = may_replace || (is_liquid_block_container(b) && can_place_liquid(ctx, luser, pos, state, content));
    let inside = state.is_air() || (can_place && (!shift || hit.is_none()));
    if !inside {
        return match hit {
            Some(h) => empty_contents(ctx, user, h.pos.relative(h.face), None, content, mob_sound),
            None => false,
        };
    }
    if content.is_water() && crate::block::behaviours::fire::positional_bool_attribute(ctx, "minecraft:gameplay/water_evaporates", pos) {
        let r = &mut ctx.level.random;
        let pitch = 2.6 + (r.next_float() - r.next_float()) * 0.8;
        ctx.play_block_sound(user, pos, "minecraft:block.fire.extinguish", sound_source::BLOCKS, 0.5, pitch);
        let particle = crate::combat::packets::simple_particle("minecraft:large_smoke");
        send_particles_alternative(ctx, particle, Vec3::new(pos.x as f64, pos.y as f64, pos.z as f64), 8, [1.0, 1.0, 1.0], 0.0);
        return true;
    }
    if is_liquid_block_container(b) && content == FluidKind::Water {
        place_liquid(ctx, pos, state, FluidState::source(fam, false));
        play_empty_sound(ctx, user, pos, content, mob_sound);
        return true;
    }
    if may_replace && !crate::block::registry::is_instance(b, "LiquidBlock") {
        ctx.destroy_block(pos, true, None, flags::UPDATE_LIMIT);
    }
    let fluid_block = FluidState::source(fam, false).create_legacy_block();
    if ctx.set_block(pos, fluid_block, flags::UPDATE_ALL_IMMEDIATE) || crate::fluid::fluid_state(state).is_source() {
        play_empty_sound(ctx, user, pos, content, mob_sound);
        return true;
    }
    false
}

/// vanilla `BucketItem.playEmptySound` / `MobBucketItem.playEmptySound`
fn play_empty_sound(ctx: &mut Ctx, user: Option<usize>, pos: BlockPos, content: FluidKind, mob_sound: Option<&str>) {
    if let Some(s) = mob_sound {
        ctx.play_block_sound(user, pos, s, sound_source::NEUTRAL, 1.0, 1.0);
        return;
    }
    let s = if content.is_lava() { "minecraft:item.bucket.empty_lava" } else { "minecraft:item.bucket.empty" };
    ctx.play_block_sound(user, pos, s, sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::FLUID_PLACE, pos, user.map(crate::block::game_event::EventSource::Player));
}

/// `ServerLevel.sendParticles(.., RandomizationType.ALTERNATIVE)`
fn send_particles_alternative(ctx: &Ctx, particle: Vec<u8>, pos: Vec3, count: i32, dist: [f64; 3], speed: f64) {
    let pkt = crate::combat::packets::LevelParticles {
        particle,
        override_limiter: false,
        always_show: false,
        pos,
        dist: [dist[0] as f32, dist[1] as f32, dist[2] as f32],
        max_speed: [speed as f32; 3],
        count,
        randomization: 1,
    };
    let payload = mc_protocol::encode_packet(&pkt);
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        let bp = p.pos;
        let (bx, by, bz) =
            (crate::physics::floor(bp.x) as f64 + 0.5, crate::physics::floor(bp.y) as f64 + 0.5, crate::physics::floor(bp.z) as f64 + 0.5);
        if (bx - pos.x).powi(2) + (by - pos.y).powi(2) + (bz - pos.z).powi(2) < 32.0 * 32.0 {
            p.out.send_payload(payload.clone());
        }
    }
}

/// vanilla `MobBucketItem.spawn`: the bucket's mob (`EntityType.create(.., BUCKET, true,
/// false)`: centred, random yaw from the level random) with `bucket_entity_data`, custom name
/// and `FromBucket`.
fn spawn_bucket_mob(ctx: &mut Ctx, stack: &ItemStack, kind_name: &str, pos: BlockPos) {
    let Some(kind) = EntityKind::from_name(kind_name) else { return };
    let at = Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
    let yaw = crate::physics::wrap_degrees(ctx.level.random.next_float() * 360.0);
    let mut nbt = mc_nbt::Compound::new();
    // CustomData of `bucket_entity_data` (Bucketable.loadFromBucketTag reads the keys the mob
    // knows: Health, NoAI, Silent, NoGravity, Glowing, Invulnerable, variants, ...)
    if let Some(mc_nbt::Tag::Compound(c)) = stack.component("minecraft:bucket_entity_data").map(|t| t.into_owned()) {
        for (k, v) in c {
            nbt.insert(k, v);
        }
    }
    nbt.insert("id".into(), mc_nbt::Tag::String(kind_name.to_owned()));
    nbt.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![at.x, at.y, at.z])));
    nbt.insert("Rotation".into(), mc_nbt::Tag::List(mc_nbt::List::Float(vec![yaw, 0.0])));
    nbt.insert("FromBucket".into(), mc_nbt::Tag::Byte(1));
    if let Some(name) = stack.component("minecraft:custom_name") {
        nbt.insert("CustomName".into(), name.into_owned());
    }
    match crate::entity::mobs::new_mob(ctx, kind, at) {
        Some(mut e) => {
            crate::entity::mobs::snap_to(&mut e.base, at, yaw, 0.0);
            e.logic.finalize_spawn(
                &mut e.base,
                ctx,
                crate::entity::mobs::SpawnReason::Bucket,
                &mut crate::entity::mobs::GroupData::default(),
            );
            if let Some(h) = ctx.add_fresh_entity(e) {
                crate::entity::mobs::play_ambient_sound(ctx, h);
            }
        }
        None => {
            // the mob type is not simulated by mcrs: it is placed as an inert entity with the
            // bucket's data (saved and loaded verbatim)
            once(&format!("{kind_name} AI (spawned inert from a bucket)"));
            let id = ctx.ids.allocate();
            if let Some(mut e) = crate::entity::persist::load(&nbt, id, rand::random()) {
                e.base.uuid = uuid::Uuid::new_v4();
                ctx.add_fresh_entity(e);
            }
        }
    }
}

/// vanilla `BottleItem.use`: fill a glass bottle from water (dragon's breath clouds are not
/// simulated).
pub fn use_bottle(ctx: &mut Ctx, player: usize, main_hand: bool, stack: &ItemStack) -> (InteractionResult, Option<ItemStack>) {
    let hit = player_pov_hit(ctx, player, ClipFluid::SourceOnly);
    if hit.miss {
        return (InteractionResult::Pass, None);
    }
    let pos = hit.pos;
    if !crate::game::gamemode::may_interact(ctx, player, pos) {
        return (InteractionResult::Pass, None);
    }
    if !ctx.fluid_state(pos).is_water() {
        return (InteractionResult::Pass, None);
    }
    let at = ctx.players[player].pos;
    ctx.play_sound(Some(player), at, "minecraft:item.bottle.fill", sound_source::NEUTRAL, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::FLUID_PICKUP, pos, Some(crate::block::game_event::EventSource::Player(player)));
    // turnBottleIntoItem
    crate::advancement::stats::award(ctx, player, "minecraft:used", stack.item_name(), 1);
    let mut water = ItemStack::of("minecraft:potion", 1).unwrap_or(ItemStack::EMPTY);
    let mut pc = mc_nbt::Compound::new();
    pc.insert("potion".into(), mc_nbt::Tag::String("minecraft:water".into()));
    water.set_component("minecraft:potion_contents", mc_nbt::Tag::Compound(pc));
    let result = create_filled_result(ctx, player, main_hand, water, true);
    (InteractionResult::Success, Some(result))
}

#[cfg(test)]
mod tests {
    use crate::block::InteractionResult as R;
    use crate::block::testkit::{TestWorld, assert_state};
    use crate::item::ItemStack;

    fn stack(name: &str) -> ItemStack {
        ItemStack::of(name, 1).unwrap()
    }

    /// Empty bucket picks up a source, water bucket places it back, lava, waterlogging,
    /// creative buckets, glass bottles; the player looks straight down from above the block.
    #[test]
    fn buckets_pick_up_and_place_fluids() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let y = -61;
        let p = w.add_player("Bucket", (2.5, (y + 2) as f64, 2.5), "survival");
        // a water source in a dirt hole at (2, y, 2), the player stands on a block above it
        w.set(2, y, 2, "minecraft:water");
        w.set(2, y + 1, 2, "minecraft:air");
        w.give_main_hand(p, stack("minecraft:bucket"));
        w.g.players[p].pos = mc_protocol::types::Vec3::new(2.5, (y + 1) as f64 + 0.2, 2.5);
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_state(&w, 2, y, 2, "air");
        assert_eq!(w.main_hand(p).item_name(), "minecraft:water_bucket");
        // place it again (clicked face UP of the block below → placed at (2, y, 2))
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_state(&w, 2, y, 2, "water[level=0]");
        assert_eq!(w.main_hand(p).item_name(), "minecraft:bucket");
        // a flowing water block cannot be picked up (SOURCE_ONLY raycast goes through it)
        w.set(4, y, 2, "minecraft:water[level=3]");
        w.g.players[p].pos = mc_protocol::types::Vec3::new(4.5, (y + 1) as f64 + 0.2, 2.5);
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Fail);
        // lava
        w.set(6, y, 2, "minecraft:lava");
        w.g.players[p].pos = mc_protocol::types::Vec3::new(6.5, (y + 1) as f64 + 0.2, 2.5);
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_eq!(w.main_hand(p).item_name(), "minecraft:lava_bucket");
        assert_state(&w, 6, y, 2, "air");
        // waterlogging: a water bucket clicked on a slab places the water inside it
        w.set(8, y + 1, 2, "minecraft:oak_slab");
        w.g.players[p].pos = mc_protocol::types::Vec3::new(8.5, (y + 2) as f64 + 0.2, 2.5);
        w.give_main_hand(p, stack("minecraft:water_bucket"));
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_state(&w, 8, y + 1, 2, "oak_slab[type=bottom,waterlogged=true]");
        // ... and an empty bucket takes it out again: the source-only raycast hits the fluid
        // shape (8/9 high) above the slab's outline
        assert_eq!(w.main_hand(p).item_name(), "minecraft:bucket");
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_state(&w, 8, y + 1, 2, "oak_slab[type=bottom,waterlogged=false]");
        assert_eq!(w.main_hand(p).item_name(), "minecraft:water_bucket");
        // glass bottle from a source
        w.set(10, y, 2, "minecraft:water");
        w.g.players[p].pos = mc_protocol::types::Vec3::new(10.5, (y + 1) as f64 + 0.2, 2.5);
        w.give_main_hand(p, ItemStack::of("minecraft:glass_bottle", 2).unwrap());
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_eq!(w.main_hand(p).count, 1);
        let potion = w.g.players[p].inventory.iter().find(|s| s.item_name() == "minecraft:potion").cloned();
        assert!(potion.is_some(), "the water bottle went into the inventory");
        assert_state(&w, 10, y, 2, "water[level=0]");
        // creative: the empty bucket stays, a water bucket is added once
        w.run("gamemode creative Bucket");
        w.give_main_hand(p, stack("minecraft:bucket"));
        assert_eq!(w.use_item(p, 90.0, 0.0), R::Success);
        assert_eq!(w.main_hand(p).item_name(), "minecraft:bucket");
        assert_state(&w, 10, y, 2, "air");
        assert!(w.g.players[p].inventory.iter().any(|s| s.item_name() == "minecraft:water_bucket"));
    }
}
