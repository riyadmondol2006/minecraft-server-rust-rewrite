//! vanilla `ItemEntity` (+ `Block.popResource`, `LivingEntity.createItemStackToDrop`,
//! `ItemEntity.playerTouch`).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::any::Any;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};
use mc_worldgen::random::LegacyRandom;
use uuid::Uuid;

use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity, base_tick, motion};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::physics::{floor, vec};

/// vanilla DATA_ITEM
pub const DATA_ITEM: u8 = FIRST_SUBCLASS;
const LIFETIME: i32 = 6000;
pub const INFINITE_PICKUP_DELAY: i32 = 32767;
const INFINITE_LIFETIME: i32 = -32768;

pub struct ItemEntity {
    /// Mirror of DATA_ITEM (the authoritative stack).
    pub item: ItemStack,
    pub age: i32,
    pub pickup_delay: i32,
    pub health: i32,
    pub thrower: Option<Uuid>,
    /// vanilla `target` (only this player may pick it up)
    pub target: Option<Uuid>,
    pub bob_offs: f32,
    random: LegacyRandom,
}

impl ItemEntity {
    pub fn new(seed: i64) -> Self {
        let mut random = LegacyRandom::new(seed);
        // vanilla constructor: bobOffs = nextFloat() * PI * 2 (yRot is set by the spawner)
        let bob_offs = random.next_float() * std::f32::consts::PI * 2.0;
        ItemEntity { item: ItemStack::EMPTY, age: 0, pickup_delay: 0, health: 5, thrower: None, target: None, bob_offs, random }
    }
    /// vanilla setItem (always marks the data dirty: a new stack object)
    pub fn set_item(&mut self, e: &mut EntityBase, s: ItemStack) {
        self.item = s;
        e.data.set_forced(DATA_ITEM, DataValue::Item(self.item.clone()));
    }
    /// In-place change of the stack (vanilla `getItem().shrink(..)`): clients are not told.
    pub fn sync_silently(&self, e: &mut EntityBase) {
        e.data.set_silently(DATA_ITEM, DataValue::Item(self.item.clone()));
    }
    fn is_mergable(&self, e: &EntityBase) -> bool {
        e.is_alive()
            && self.pickup_delay != INFINITE_PICKUP_DELAY
            && self.age != INFINITE_LIFETIME
            && self.age < LIFETIME
            && self.item.count < self.item.max_stack_size()
    }
}

/// vanilla `ItemEntity.areMergable`
pub fn are_mergable(a: &ItemStack, b: &ItemStack) -> bool {
    if b.count + a.count > b.max_stack_size() {
        return false;
    }
    crate::item::same_item_same_components(a, b)
}

/// Create an item entity (vanilla `new ItemEntity(level, x, y, z, stack)`): random yaw and the
/// default toss velocity from the entity's own random.
pub fn new_item_entity(ctx: &mut Ctx, pos: Vec3, stack: ItemStack) -> Entity {
    // vanilla Entity.random = RandomSource.create(): a fresh unique seed (no level-random draw)
    let seed: i64 = rand::random();
    let mut logic = ItemEntity::new(seed);
    let kind = crate::entity::types::kind("minecraft:item");
    let mut e = Entity::new(kind, ctx.ids.allocate(), pos, Box::new(ItemEntity::new(0)));
    e.base.y_rot = logic.random.next_float() * 360.0;
    let vx = logic.random.next_double() * 0.2 - 0.1;
    let vz = logic.random.next_double() * 0.2 - 0.1;
    e.base.delta = Vec3::new(vx, 0.2, vz);
    logic.set_item(&mut e.base, stack);
    e.logic = Box::new(logic);
    e
}

/// vanilla `new ItemEntity(level, x, y, z, stack, deltaX, deltaY, deltaZ)`.
pub fn new_item_entity_with_delta(ctx: &mut Ctx, pos: Vec3, stack: ItemStack, delta: Vec3) -> Entity {
    let mut e = new_item_entity(ctx, pos, stack);
    e.base.delta = delta;
    e
}

/// vanilla `Block.popResource(level, pos, stack)` (respects `block_drops`).
pub fn pop_resource(ctx: &mut Ctx, pos: BlockPos, stack: ItemStack) {
    // vanilla: halfHeight = ITEM height / 2; Mth.nextDouble(level random, -0.25, 0.25), drawn
    // before the empty / `block_drops` check of the inner popResource
    let half = crate::entity::types::kind("minecraft:item").dimensions()[1] as f64 / 2.0;
    let r = &mut ctx.level.random;
    let x = pos.x as f64 + 0.5 + (-0.25 + r.next_double() * 0.5);
    let y = pos.y as f64 + 0.5 + (-0.25 + r.next_double() * 0.5) - half;
    let z = pos.z as f64 + 0.5 + (-0.25 + r.next_double() * 0.5);
    if stack.is_empty() || !ctx.rule_bool("minecraft:block_drops") {
        return;
    }
    let mut e = new_item_entity(ctx, Vec3::new(x, y, z), stack);
    if let Some(it) = e.logic_as_mut::<ItemEntity>() {
        it.pickup_delay = 10; // setDefaultPickUpDelay
    }
    ctx.add_fresh_entity(e);
}

/// vanilla `LivingEntity.createItemStackToDrop` + `drop` for a player (Q / inventory throw).
pub fn drop_from_player(ctx: &mut Ctx, player: usize, stack: ItemStack, randomly: bool, thrown_from_hand: bool) -> bool {
    if stack.is_empty() {
        return false;
    }
    let p = &ctx.players[player];
    let (pos, eye, y_rot, x_rot, uuid) = (p.pos, p.eye_pos().y, p.y_rot, p.x_rot, p.profile.id);
    let mut e = new_item_entity(ctx, Vec3::new(pos.x, eye - 0.30000001192092896, pos.z), stack);
    let mut r = LegacyRandom::new(ctx.level.random.next_long());
    if let Some(it) = e.logic_as_mut::<ItemEntity>() {
        it.pickup_delay = 40;
        if thrown_from_hand {
            it.thrower = Some(uuid);
        }
    }
    e.base.delta = if randomly {
        let pow = r.next_float() * 0.5;
        let dir = r.next_float() * std::f32::consts::TAU;
        Vec3::new(
            (-crate::physics::mth_sin(dir as f64) * pow) as f64,
            0.20000000298023224,
            (crate::physics::mth_cos(dir as f64) * pow) as f64,
        )
    } else {
        let d2r = 0.017453292f32;
        let sin_x = crate::physics::mth_sin((x_rot * d2r) as f64);
        let cos_x = crate::physics::mth_cos((x_rot * d2r) as f64);
        let sin_y = crate::physics::mth_sin((y_rot * d2r) as f64);
        let cos_y = crate::physics::mth_cos((y_rot * d2r) as f64);
        let dir2 = r.next_float() * 6.2831855;
        let pow2 = 0.02f32 * r.next_float();
        Vec3::new(
            ((-sin_y) * cos_x * 0.3f32) as f64 + (dir2 as f64).cos() * pow2 as f64,
            ((-sin_x) * 0.3f32 + 0.1f32 + (r.next_float() - r.next_float()) * 0.1f32) as f64,
            (cos_y * cos_x * 0.3f32) as f64 + (dir2 as f64).sin() * pow2 as f64,
        )
    };
    // vanilla LivingEntity.drop swings before spawning: swing(MAIN_HAND, DEFAULT,
    // prediction != PREDICTED) — every current caller that throws from the hand is PREDICTED,
    // the others SERVER_ONLY
    crate::game::gamemode::swing(ctx, player, true, !thrown_from_hand);
    ctx.add_fresh_entity(e).is_some()
}

impl EntityLogic for ItemEntity {
    fn define_data(&self, data: &mut SynchedData) {
        data.define(DATA_ITEM, DataValue::Item(ItemStack::EMPTY));
    }
    fn default_gravity(&self) -> f64 {
        0.04
    }
    fn is_item_entity(&self) -> bool {
        true
    }
    /// vanilla ItemEntity.hurtServer (mob damage needs mob_griefing; `damage_resistant` stacks)
    fn hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, source: &crate::entity::damage::DamageSource, amount: f32) -> bool {
        if crate::entity::living::hurt::is_invulnerable_to_base(e, source) {
            return false;
        }
        let by_mob = source.causing.as_ref().is_some_and(crate::combat::actor_is_mob);
        if (!ctx.rule_bool("minecraft:mob_griefing") && by_mob) || !crate::combat::equipment::can_be_hurt_by(&self.item, source) {
            return false;
        }
        e.sync_velocity = true;
        self.health = (self.health as f32 - amount) as i32;
        if self.health <= 0 {
            // vanilla Item.onDestroyed: shulker boxes / bundles spill their contents
            if self.item.get("minecraft:container").is_some() || self.item.get("minecraft:bundle_contents").is_some() {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!("unimplemented: destroyed container items do not spill their contents"));
            }
            e.discard();
        }
        true
    }
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.item.is_empty() {
            e.discard();
            return;
        }
        base_tick(e, ctx);
        if self.pickup_delay > 0 && self.pickup_delay != INFINITE_PICKUP_DELAY {
            self.pickup_delay -= 1;
        }
        e.old_pos = e.pos;
        let old_movement = e.delta;
        let water = motion::fluid_height(e, ctx, true);
        let lava = if water > 0.0 { 0.0 } else { motion::fluid_height(e, ctx, false) };
        if water > 0.10000000149011612 {
            set_fluid_movement(e, 0.9900000095367432);
        } else if lava > 0.10000000149011612 {
            set_fluid_movement(e, 0.949999988079071);
        } else {
            apply_gravity(e, self.default_gravity());
        }
        // server: noPhysics = !noCollision(bb.deflate(1e-7)); stuck items push out
        e.no_physics = !motion::no_collision(e, ctx, &e.bb().deflate(1.0E-7));
        if e.no_physics {
            let bb = e.bb();
            let (x, y, z) = (e.pos.x, (bb.min[1] + bb.max[1]) / 2.0, e.pos.z);
            let mut r = std::mem::replace(&mut self.random, LegacyRandom::new(0));
            motion::move_towards_closest_space(e, ctx, x, y, z, &mut r);
            self.random = r;
        }
        if !e.on_ground || vec::horizontal_distance_sqr(e.delta) > 9.999999747378752E-6 || (e.tick_count.wrapping_add(e.id)) % 4 == 0 {
            let d = e.delta;
            motion::move_self(e, self, ctx, d, 0.999999);
            crate::entity::living::travel::apply_effects_from_blocks(e, self, ctx);
            if e.removed.is_some() {
                return;
            }
            let air_drag = self.air_drag();
            let mut ground_friction = air_drag;
            if e.on_ground {
                let below = motion::on_pos(e, &*ctx.level, 0.999999);
                ground_friction *= crate::block::registry::movement(ctx.block_state(below).block()).0;
            }
            e.delta = vec::mul(e.delta, ground_friction as f64, air_drag as f64, ground_friction as f64);
            if e.on_ground && e.delta.y < 0.0 {
                e.delta = vec::mul(e.delta, 1.0, -0.5, 1.0);
            }
        }
        let moved = floor(e.old_pos.x) != floor(e.pos.x) || floor(e.old_pos.y) != floor(e.pos.y) || floor(e.old_pos.z) != floor(e.pos.z);
        let rate = if moved { 2 } else { 40 };
        if e.tick_count % rate == 0 && self.is_mergable(e) {
            merge_with_neighbours(self, e, ctx);
        }
        if self.age != INFINITE_LIFETIME {
            self.age += 1;
        }
        if vec::length_sqr(vec::sub(e.delta, old_movement)) > 0.01 {
            e.needs_sync = true;
        }
        if self.age >= LIFETIME {
            e.discard();
        }
    }
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {
        if self.pickup_delay != 0 {
            return;
        }
        let uuid = ctx.players[player].profile.id;
        if self.target.is_some_and(|t| t != uuid) {
            return;
        }
        let org = self.item.count;
        let added = crate::menu::inventory::add(&mut ctx.players[player], &mut self.item);
        if !added {
            return;
        }
        // vanilla Player.take → ClientboundTakeItemEntityPacket to the item's trackers
        let pid = ctx.players[player].entity_id;
        e.tracked.broadcast(&mc_protocol::packets::play::TakeItemEntity { item_id: e.id, player_id: pid, amount: org });
        if self.item.is_empty() {
            e.discard();
            self.item.count = org;
        }
        self.sync_silently(e);
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        let _ = e;
        out.insert("Health".into(), Tag::Short(self.health as i16));
        out.insert("Age".into(), Tag::Short(self.age as i16));
        out.insert("PickupDelay".into(), Tag::Short(self.pickup_delay as i16));
        if let Some(t) = self.thrower {
            out.insert("Thrower".into(), crate::entity::persist::uuid_tag(&t));
        }
        if let Some(t) = self.target {
            out.insert("Owner".into(), crate::entity::persist::uuid_tag(&t));
        }
        if let Some(it) = self.item.to_nbt() {
            out.insert("Item".into(), Tag::Compound(it));
        }
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        self.health = nbt.get("Health").and_then(|v| v.as_i32()).unwrap_or(5) as i16 as i32;
        self.age = nbt.get("Age").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
        self.pickup_delay = nbt.get("PickupDelay").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
        self.target = nbt.get("Owner").and_then(crate::entity::persist::uuid_from_tag);
        self.thrower = nbt.get("Thrower").and_then(crate::entity::persist::uuid_from_tag);
        let item = nbt.get("Item").and_then(|v| v.as_compound()).and_then(ItemStack::from_nbt).unwrap_or(ItemStack::EMPTY);
        self.set_item(e, item);
        if self.item.is_empty() {
            e.discard();
        }
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Health", "Age", "PickupDelay", "Thrower", "Owner", "Item"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// vanilla setFluidMovement
fn set_fluid_movement(e: &mut EntityBase, m: f64) {
    let d = e.delta;
    let up = if d.y < 0.05999999865889549 { 5.0E-4f32 } else { 0.0 };
    e.delta = Vec3::new(d.x * m, d.y + up as f64, d.z * m);
}

/// vanilla mergeWithNeighbours / tryToMerge / merge
fn merge_with_neighbours(this: &mut ItemEntity, e: &mut EntityBase, ctx: &mut Ctx) {
    let area = e.bb().inflate(0.5, 0.0, 0.5);
    let item_kind = e.kind;
    let mut others = Vec::new();
    ctx.level.entities.query(&area, |h, o| {
        if o.base.kind == item_kind && o.base.is_alive() {
            others.push(h);
        }
        true
    });
    for h in others {
        let Some(other) = ctx.level.entities.get_mut(h) else { continue };
        let (obase, ologic) = (&mut other.base, &mut other.logic);
        let Some(o) = ologic.as_any_mut().downcast_mut::<ItemEntity>() else { continue };
        if !o.is_mergable(obase) {
            continue;
        }
        if this.target != o.target || !are_mergable(&this.item, &o.item) {
            continue;
        }
        if o.item.count < this.item.count {
            merge_into(this, e, o, obase);
        } else {
            merge_into(o, obase, this, e);
        }
        if e.removed.is_some() {
            return;
        }
    }
}

/// vanilla merge(toItem, toStack, fromItem, fromStack)
fn merge_into(to: &mut ItemEntity, to_e: &mut EntityBase, from: &mut ItemEntity, from_e: &mut EntityBase) {
    // ItemEntity.merge(toStack, fromStack, 64)
    let delta = (to.item.max_stack_size().min(64) - to.item.count).min(from.item.count);
    let new_to = to.item.copy_with_count(to.item.count + delta);
    from.item.shrink(delta);
    from.sync_silently(from_e);
    to.set_item(to_e, new_to);
    to.pickup_delay = to.pickup_delay.max(from.pickup_delay);
    to.age = to.age.min(from.age);
    if from.item.is_empty() {
        from_e.discard();
    }
}
