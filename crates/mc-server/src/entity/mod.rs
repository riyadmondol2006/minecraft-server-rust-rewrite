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

pub mod data;
pub mod motion;
pub mod persist;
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
        }
    }
    pub fn dims(&self) -> [f32; 3] {
        self.kind.dimensions()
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
    if e.portal_cooldown > 0 {
        e.portal_cooldown -= 1;
    }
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
