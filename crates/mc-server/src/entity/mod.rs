//! Entities other than players (vanilla `net.minecraft.world.entity`).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat). `store.rs` and `persist.rs` are
//! core storage (architect); A may extend them, keeping their invariants (see
//! docs/gameplay-architecture.md).
//!
//! * [`Entity`] = [`EntityBase`] (vanilla `Entity` fields) + `Box<dyn EntityLogic>` (the
//!   subclass: state + overridden methods).
//! * [`store::EntityStore`] — per-level storage: generational handles, vanilla int ids, UUIDs,
//!   section index (vanilla `EntitySectionStorage`), tick order (`EntityTickList`).
//! * [`motion`] — vanilla `Entity.move` (collision, step-up, on-ground, fall distance, bounce).
//! * [`persist`] — entity NBT and `entities/r.x.z.mca` chunk records (unknown fields kept).
//! * [`types`] — implemented entity types (item, experience orb, falling block) and the inert
//!   [`types::unknown::UnknownEntity`] that preserves every other type.

pub mod ai;
pub mod attributes;
pub mod damage;
pub mod data;
pub mod difficulty;
pub mod dismount;
pub mod effects;
pub mod free_position;
pub mod generated;
pub mod living;
pub mod mobs;
pub mod motion;
pub mod persist;
pub mod poi;
pub mod portal;
pub mod projectiles;
pub mod riding;
pub mod spawn;
pub mod store;
pub mod types;

use std::any::Any;

use mc_data::EntityKind;
use mc_nbt::Compound;
use mc_protocol::types::{BlockPos, Vec3};
use uuid::Uuid;

use crate::game::ctx::Ctx;
use crate::game::tracking::TrackedState;
use crate::physics::{Aabb, floor};
pub use data::{DataValue, SynchedData};
pub use store::{EntityStore, Handle};

/// vanilla: Entity.RemovalReason
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalReason {
    Killed,
    Discarded,
    UnloadedToChunk,
    UnloadedWithPlayer,
    ChangedDimension,
}

impl RemovalReason {
    /// vanilla: shouldDestroy (killed/discarded entities are not saved)
    pub fn should_destroy(self) -> bool {
        matches!(self, RemovalReason::Killed | RemovalReason::Discarded)
    }
}

/// vanilla `Entity` state shared by every type.
#[derive(Debug)]
pub struct EntityBase {
    pub id: i32,
    pub uuid: Uuid,
    pub kind: EntityKind,
    pub pos: Vec3,
    /// vanilla xo/yo/zo (position at the start of the tick)
    pub old_pos: Vec3,
    /// vanilla deltaMovement
    pub delta: Vec3,
    pub y_rot: f32,
    pub x_rot: f32,
    pub y_head_rot: f32,
    pub on_ground: bool,
    pub horizontal_collision: bool,
    pub vertical_collision: bool,
    pub vertical_collision_below: bool,
    pub minor_horizontal_collision: bool,
    pub fall_distance: f64,
    pub main_supporting_block: Option<BlockPos>,
    pub on_ground_no_blocks: bool,
    pub no_physics: bool,
    pub tick_count: i32,
    pub first_tick: bool,
    pub invulnerable_time: i32,
    pub remaining_fire_ticks: i32,
    pub portal_cooldown: i32,
    /// vanilla Entity.portalProcess (`entity::portal`)
    pub portal: Option<portal::PortalProcess>,
    pub permanently_invulnerable: bool,
    pub removed: Option<RemovalReason>,
    /// vanilla needsSync (send a position/velocity update with the next sync)
    pub needs_sync: bool,
    /// vanilla syncPosition
    pub sync_position: bool,
    /// vanilla hurtMarked/syncVelocity: send motion to trackers and self
    pub sync_velocity: bool,
    /// vanilla requiresPrecisePosition (full position sync instead of deltas)
    pub requires_precise_position: bool,
    pub tags: Vec<String>,
    pub data: SynchedData,
    /// Saved NBT keys this server does not model (written back unchanged).
    pub raw: Compound,
    /// Tracking / client sync state (vanilla `ChunkMap.TrackedEntity` + `ServerEntity`).
    pub tracked: TrackedState,
    /// vanilla `LivingEntity` state (`None` for non-living types).
    pub living: Option<Box<living::LivingState>>,
    /// Damage requested by block hooks while the entity is being moved (`EntityRef::Entity`
    /// carries only the base); applied by the entity's logic right after the hook returns.
    pub pending: Vec<Pending>,
    /// vanilla stuckSpeedMultiplier (cobwebs, berry bushes, powder snow)
    pub stuck_speed_multiplier: Vec3,
    /// vanilla isInPowderSnow / wasInPowderSnow
    pub in_powder_snow: bool,
    pub was_in_powder_snow: bool,
    /// vanilla hasGlowingTag (`Glowing` NBT)
    pub glowing_tag: bool,
    /// vanilla vehicle / passengers (network ids)
    pub vehicle: Option<i32>,
    pub passengers: Vec<i32>,
    /// vanilla boardingCooldown
    pub boarding_cooldown: i32,
    /// vanilla getDefaultDimensions overrides (babies, slime size): [width, height, eye height]
    pub dims_override: Option<[f32; 3]>,
    /// vanilla onClimbable overrides (Spider.isClimbing); `None` = the climbable-block test
    pub climbing_override: Option<bool>,
}

/// Work a block hook requested on an entity it only sees as [`EntityBase`].
#[derive(Clone, Debug)]
pub enum Pending {
    /// vanilla `entity.hurtServer(level, source, amount)`
    Hurt(damage::DamageSource, f32),
    /// vanilla `entity.causeFallDamage(fallDistance, multiplier, source)`
    Fall { distance: f64, multiplier: f32, source: damage::DamageSource },
    /// vanilla `entity.lavaHurt()`
    LavaHurt,
    /// vanilla `HopperBlock.entityInside` → `HopperBlockEntity.entityInside` (needs the item
    /// entity's logic, so it runs once the hook returns)
    HopperInside(mc_protocol::types::BlockPos),
}

impl EntityBase {
    pub fn new(kind: EntityKind, id: i32, uuid: Uuid, pos: Vec3) -> EntityBase {
        EntityBase {
            id,
            uuid,
            kind,
            pos,
            old_pos: pos,
            delta: Vec3::ZERO,
            y_rot: 0.0,
            x_rot: 0.0,
            y_head_rot: 0.0,
            on_ground: false,
            horizontal_collision: false,
            vertical_collision: false,
            vertical_collision_below: false,
            minor_horizontal_collision: false,
            fall_distance: 0.0,
            main_supporting_block: None,
            on_ground_no_blocks: false,
            no_physics: false,
            tick_count: 0,
            first_tick: true,
            invulnerable_time: 0,
            remaining_fire_ticks: 0,
            portal_cooldown: 0,
            portal: None,
            permanently_invulnerable: false,
            removed: None,
            needs_sync: false,
            sync_position: false,
            sync_velocity: false,
            requires_precise_position: false,
            tags: Vec::new(),
            data: SynchedData::for_entity(),
            raw: Compound::new(),
            tracked: TrackedState::for_kind(kind),
            living: None,
            pending: Vec::new(),
            stuck_speed_multiplier: Vec3::ZERO,
            in_powder_snow: false,
            was_in_powder_snow: false,
            glowing_tag: false,
            vehicle: None,
            passengers: Vec::new(),
            boarding_cooldown: 0,
            dims_override: None,
            climbing_override: None,
        }
    }
    /// The living state (panics only on a programming error: call on living entities).
    pub fn liv(&mut self) -> &mut living::LivingState {
        self.living.as_deref_mut().expect("living entity")
    }
    pub fn liv_ref(&self) -> Option<&living::LivingState> {
        self.living.as_deref()
    }
    /// vanilla LivingEntity.getHealth (synched data) — 0 for non-living entities
    pub fn health(&self) -> f32 {
        match self.data.get(living::data::HEALTH) {
            Some(DataValue::Float(f)) if self.living.is_some() => *f,
            _ => 0.0,
        }
    }
    /// vanilla LivingEntity.setHealth (clamped to 0..max health)
    pub fn set_health(&mut self, h: f32) {
        let Some(st) = self.living.as_deref() else { return };
        let max = st.max_health();
        self.data.set(living::data::HEALTH, DataValue::Float(h.clamp(0.0, max)));
    }
    /// vanilla isDeadOrDying
    pub fn is_dead_or_dying(&self) -> bool {
        self.living.as_deref().is_some_and(|l| l.dead) || (self.living.is_some() && self.health() <= 0.0)
    }
    /// vanilla isAlive (LivingEntity: not removed and health > 0)
    pub fn is_alive_living(&self) -> bool {
        self.removed.is_none() && (self.living.is_none() || self.health() > 0.0)
    }
    /// vanilla makeStuckInBlock (cobweb etc.): `fallDistance` reset + multiplier
    pub fn make_stuck_in_block(&mut self, multiplier: Vec3) {
        self.fall_distance = 0.0;
        self.stuck_speed_multiplier = multiplier;
    }
    /// vanilla getEyeY
    pub fn eye_y(&self) -> f64 {
        self.pos.y + self.eye_height() as f64
    }
    /// vanilla getEyePosition
    pub fn eye_pos(&self) -> Vec3 {
        Vec3::new(self.pos.x, self.eye_y(), self.pos.z)
    }
    /// vanilla isInWater (living entities track it in their state)
    pub fn in_water(&self) -> bool {
        self.living.as_deref().is_some_and(|l| l.in_water())
    }
    pub fn dims(&self) -> [f32; 3] {
        self.dims_override.unwrap_or_else(|| self.kind.dimensions())
    }
    /// vanilla getBoundingBox (dimensions-based)
    pub fn bb(&self) -> Aabb {
        let [w, h, _] = self.dims();
        Aabb::for_entity(self.pos, w, h)
    }
    pub fn block_position(&self) -> BlockPos {
        BlockPos::new(floor(self.pos.x), floor(self.pos.y), floor(self.pos.z))
    }
    pub fn chunk_pos(&self) -> mc_world::ChunkPos {
        mc_world::ChunkPos::new(floor(self.pos.x) >> 4, floor(self.pos.z) >> 4)
    }
    pub fn is_no_gravity(&self) -> bool {
        self.data.bool(data::base::NO_GRAVITY)
    }
    pub fn set_no_gravity(&mut self, v: bool) {
        self.data.set(data::base::NO_GRAVITY, DataValue::Bool(v));
    }
    pub fn is_alive(&self) -> bool {
        self.removed.is_none()
    }
    /// vanilla discard()
    pub fn discard(&mut self) {
        if self.removed.is_none() {
            self.removed = Some(RemovalReason::Discarded);
        }
    }
    pub fn eye_height(&self) -> f32 {
        self.dims()[2]
    }
    /// vanilla getOnPos(offset) (supporting-block aware)
    pub fn on_pos(&self, view: &dyn crate::physics::collide::BlockView, offset: f32) -> BlockPos {
        motion::on_pos(self, view, offset)
    }
}

/// The per-type part of an entity (vanilla subclass). Every method has vanilla's default.
#[allow(unused_variables)]
pub trait EntityLogic: Send + 'static {
    /// vanilla defineSynchedData for this type (indices ≥ 8).
    fn define_data(&self, data: &mut SynchedData) {}
    /// Random draws of the vanilla constructor after `LivingEntity`'s yaw draw (e.g. the
    /// chicken's egg timer); runs for fresh mobs and for mobs created to load NBT.
    fn after_construct(&mut self, e: &mut EntityBase) {}
    /// vanilla `tick()`. Implementations call [`base_tick`] where vanilla calls `super.tick()`.
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        base_tick(e, ctx);
    }
    /// vanilla addAdditionalSaveData
    fn save(&self, e: &EntityBase, out: &mut Compound) {}
    /// vanilla readAdditionalSaveData; keys it consumes are removed from `e.raw` by the caller
    /// via [`EntityLogic::owned_keys`].
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {}
    /// NBT keys written by `save` (removed from the preserved raw compound on load).
    fn owned_keys(&self) -> &'static [&'static str] {
        &[]
    }
    /// The `data` field of `ClientboundAddEntityPacket` (vanilla getAddEntityPacket).
    fn spawn_data(&self, e: &EntityBase) -> i32 {
        0
    }
    /// vanilla playerTouch (players' item/xp pickup)
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {}
    /// vanilla getDefaultGravity
    fn default_gravity(&self) -> f64 {
        0.0
    }
    /// vanilla getAirDrag
    fn air_drag(&self) -> f32 {
        0.98
    }
    /// vanilla maxUpStep
    fn max_up_step(&self) -> f32 {
        0.0
    }
    /// vanilla isFullPrecisionEncodingRequired applies (ItemEntity)
    fn is_item_entity(&self) -> bool {
        false
    }
    /// Whether the entity is simulated at all (inert preserved entities return false).
    fn ticks(&self) -> bool {
        true
    }
    /// Subclass part of vanilla causeFallDamage after `super.causeFallDamage` (Creeper swell).
    fn after_cause_fall_damage(&mut self, e: &mut EntityBase, fall_distance: f64) {}
    /// vanilla hurtServer (non-living default: not hurt). Living types delegate to
    /// `living::hurt::hurt_server`.
    fn hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, source: &damage::DamageSource, amount: f32) -> bool {
        false
    }
    /// vanilla isAttackable (player attacks)
    fn is_attackable(&self) -> bool {
        true
    }
    /// vanilla isPickable (player interaction ray)
    fn is_pickable(&self, e: &EntityBase) -> bool {
        false
    }
    /// vanilla isPushable
    fn is_pushable(&self, e: &EntityBase) -> bool {
        false
    }
    /// vanilla omnidirectionalAirMover (flying mobs: same drag on every axis)
    fn omnidirectional_air_mover(&self) -> bool {
        false
    }
    /// vanilla isAffectedByFluids
    fn is_affected_by_fluids(&self) -> bool {
        true
    }
    /// vanilla isPushedByFluid
    fn is_pushed_by_fluid(&self, e: &EntityBase) -> bool {
        true
    }
    /// vanilla interact(player, hand, location): `true` = consumed
    fn interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> crate::block::InteractionResult {
        crate::block::InteractionResult::Pass
    }
    /// vanilla Mob.finalizeSpawn (fresh mobs from spawning, /summon, spawn eggs)
    fn finalize_spawn(
        &mut self,
        e: &mut EntityBase,
        ctx: &mut Ctx,
        reason: crate::entity::mobs::SpawnReason,
        group: &mut crate::entity::mobs::GroupData,
    ) {
    }
    /// vanilla Entity.checkDespawn (Mob: distance/peaceful despawn), called by the level
    fn check_despawn(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla Mob.setBaby (types with a baby flag)
    fn set_baby(&mut self, e: &mut EntityBase, baby: bool) {}
    /// vanilla Mob.removeWhenFarAway
    fn remove_when_far_away(&self, e: &EntityBase, dist_sqr: f64) -> bool {
        false
    }
    /// vanilla Mob.checkSpawnRules(level, reason) (PathfinderMob: walk target value ≥ 0)
    fn check_spawn_rules(&self, e: &EntityBase, ctx: &Ctx, pos: BlockPos) -> bool {
        true
    }
    /// vanilla Mob.checkSpawnObstruction: no liquid in the box and unobstructed
    fn check_spawn_obstruction(&self, e: &EntityBase, ctx: &Ctx, bb: &crate::physics::Aabb) -> bool {
        !crate::entity::living::fluid::contains_any_liquid(&*ctx.level, bb) && crate::entity::spawn::is_unobstructed(ctx, bb, e.id)
    }
    /// Mob-specific access for AI code (target selection, despawn checks).
    fn mob(&self) -> Option<&crate::entity::ai::Mob> {
        None
    }
    fn mob_mut(&mut self) -> Option<&mut crate::entity::ai::Mob> {
        None
    }
    /// The navigation-path serial in a brain mob's PATH memory (vanilla reads other mobs'
    /// `getBrain().getMemory(PATH)`, e.g. `InteractWithDoor.isMobComingThroughDoor`).
    fn brain_path_serial(&self) -> Option<u32> {
        None
    }
    /// vanilla Mob.playAmbientSound parameters: (sound, volume, voice pitch); draws the pitch
    /// from the entity random.
    fn ambient_sound_params(&self, e: &mut EntityBase) -> Option<(String, f32, f32)> {
        let _ = e;
        None
    }
    /// Constructor random draws before LivingEntity's yaw draw (see `MobLike::construct_random`)
    fn construct_random(&mut self, e: &mut EntityBase, r: &mut mc_worldgen::random::LegacyRandom) {
        let _ = (e, r);
    }
    /// vanilla jumpFromGround overrides; `true` = handled
    fn custom_jump_from_ground(&self, e: &mut EntityBase, ctx: &Ctx) -> bool {
        let _ = (e, ctx);
        false
    }
    /// vanilla jumpInLiquid(LAVA) overrides; `true` = handled
    fn custom_jump_in_lava(&self, e: &mut EntityBase) -> bool {
        let _ = e;
        false
    }
    /// vanilla LivingEntity.isSensitiveToWater
    fn is_sensitive_to_water(&self) -> bool {
        false
    }
    /// vanilla Entity.push(pusher) subclass part (this entity was pushed by `pusher`)
    fn pushed_by(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pusher: &mut EntityBase, pusher_logic: &mut dyn EntityLogic) {
        let _ = (e, ctx, pusher, pusher_logic);
    }
    /// vanilla LivingEntity.doPush(entity) subclass part, before the entities push apart
    fn on_push(&mut self, e: &mut EntityBase, ctx: &mut Ctx, other: i32, other_kind: EntityKind) {
        let _ = (e, ctx, other, other_kind);
    }
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// A complete entity.
pub struct Entity {
    pub base: EntityBase,
    pub logic: Box<dyn EntityLogic>,
}

impl std::fmt::Debug for Entity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entity").field("id", &self.base.id).field("kind", &self.base.kind).field("pos", &self.base.pos).finish()
    }
}

impl Entity {
    /// A fresh entity of `kind` with `logic` (synched data defined, new UUID).
    pub fn new(kind: EntityKind, id: i32, pos: Vec3, logic: Box<dyn EntityLogic>) -> Entity {
        let mut base = EntityBase::new(kind, id, Uuid::new_v4(), pos);
        logic.define_data(&mut base.data);
        Entity { base, logic }
    }
    pub fn logic_as<T: 'static>(&self) -> Option<&T> {
        self.logic.as_any().downcast_ref::<T>()
    }
    pub fn logic_as_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.logic.as_any_mut().downcast_mut::<T>()
    }
    /// vanilla commonTick (+ tickCount++) then tick().
    pub fn tick(&mut self, ctx: &mut Ctx) {
        let b = &mut self.base;
        if b.invulnerable_time > 0 {
            b.invulnerable_time -= 1;
        }
        b.old_pos = b.pos;
        b.tick_count = b.tick_count.wrapping_add(1);
        self.logic.tick(&mut self.base, ctx);
    }
}

/// vanilla Entity.baseTick (the parts mcrs models; portals, fluids, freezing and fire damage are
/// hooks for agent A — see STATUS.md).
pub fn base_tick(e: &mut EntityBase, ctx: &mut Ctx) {
    // vanilla handlePortal (processPortalCooldown + the portal process)
    portal::handle_entity_portal(ctx, e);
    if e.remaining_fire_ticks > 0 {
        // fire damage needs the damage system (agent A); ticks still count down like vanilla
        e.remaining_fire_ticks -= 1;
    }
    // vanilla checkBelowWorld → onBelowWorld → discard
    if e.pos.y < (ctx.level.dim.min_y - 64) as f64 {
        e.discard();
    }
    let on_fire = e.remaining_fire_ticks > 0;
    set_shared_flag(e, 0, on_fire);
    e.first_tick = false;
}

/// vanilla setSharedFlag(flag, value) on data slot 0.
pub fn set_shared_flag(e: &mut EntityBase, bit: u8, v: bool) {
    let b = e.data.byte(data::base::SHARED_FLAGS);
    let nb = if v { b | (1 << bit) } else { b & !(1 << bit) };
    e.data.set(data::base::SHARED_FLAGS, DataValue::Byte(nb));
}

/// vanilla applyGravity
pub fn apply_gravity(e: &mut EntityBase, gravity: f64) {
    let g = if e.is_no_gravity() { 0.0 } else { gravity };
    if g != 0.0 {
        e.delta = Vec3::new(e.delta.x, e.delta.y - g, e.delta.z);
    }
}
