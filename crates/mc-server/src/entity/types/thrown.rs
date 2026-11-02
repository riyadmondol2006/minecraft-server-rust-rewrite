//! vanilla `ThrowableProjectile` → `ThrowableItemProjectile` and its subclasses: `Snowball`,
//! `ThrownEgg`, `ThrownEnderpearl`, `ThrownExperienceBottle`, `AbstractThrownPotion`
//! (`ThrownSplashPotion`, `ThrownLingeringPotion` → `AreaEffectCloud`). One logic type,
//! switched on [`ThrownKind`] (the vanilla subclass).
//!
//! Flight (`ThrowableProjectile.tick`): gravity, then inertia (0.8 in water, 0.99 in air), the
//! move-vector hit scan (blocks, then the nearest entity), position + rotation, block effects,
//! `Projectile.tick` (owner checks, `baseTick`), then `hitTargetOrDeflectSelf`.
//!
//! Not modelled (explicit, logged once where reachable): the ender pearl chunk tickets and the
//! pearls saved with their owner on logout (`ServerPlayer.enderPearls`), endermites (mob not
//! simulated), axolotl rehydration, redirecting fireballs / wind charges (not simulated),
//! bubble columns on the first tick, teleporting non-player owners to another dimension.
//!
//! OWNERSHIP: gameplay (entities).

use std::any::Any;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};
use uuid::Uuid;

use super::projectile::{Hit, ProjectileCore, lerp_rotation};
use crate::combat::Target;
use crate::entity::damage::{Actor, DamageSource, ProjectileInfo};
use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::effects::{self, EffectInstance};
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity};
use crate::game::ctx::{Ctx, Deferred, sound_source};
use crate::item::ItemStack;
use crate::item::potion::PotionContents;
use crate::physics::raycast::{BlockHit, ClipBlock};
use crate::physics::{Aabb, vec};

/// `ThrowableItemProjectile.DATA_ITEM_STACK`
pub const DATA_ITEM: u8 = FIRST_SUBCLASS;

/// The vanilla subclass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrownKind {
    Snowball,
    Egg,
    EnderPearl,
    ExperienceBottle,
    SplashPotion,
    LingeringPotion,
}

impl ThrownKind {
    pub fn from_entity(name: &str) -> Option<ThrownKind> {
        Some(match name {
            "minecraft:snowball" => ThrownKind::Snowball,
            "minecraft:egg" => ThrownKind::Egg,
            "minecraft:ender_pearl" => ThrownKind::EnderPearl,
            "minecraft:experience_bottle" => ThrownKind::ExperienceBottle,
            "minecraft:splash_potion" => ThrownKind::SplashPotion,
            "minecraft:lingering_potion" => ThrownKind::LingeringPotion,
            _ => return None,
        })
    }
    pub fn entity_name(self) -> &'static str {
        match self {
            ThrownKind::Snowball => "minecraft:snowball",
            ThrownKind::Egg => "minecraft:egg",
            ThrownKind::EnderPearl => "minecraft:ender_pearl",
            ThrownKind::ExperienceBottle => "minecraft:experience_bottle",
            ThrownKind::SplashPotion => "minecraft:splash_potion",
            ThrownKind::LingeringPotion => "minecraft:lingering_potion",
        }
    }
    /// vanilla `getDefaultItem`
    pub fn default_item(self) -> &'static str {
        match self {
            ThrownKind::Snowball => "minecraft:snowball",
            ThrownKind::Egg => "minecraft:egg",
            ThrownKind::EnderPearl => "minecraft:ender_pearl",
            ThrownKind::ExperienceBottle => "minecraft:experience_bottle",
            ThrownKind::SplashPotion => "minecraft:splash_potion",
            ThrownKind::LingeringPotion => "minecraft:lingering_potion",
        }
    }
    /// vanilla `getDefaultGravity`
    pub fn gravity(self) -> f64 {
        match self {
            ThrownKind::ExperienceBottle => 0.07,
            ThrownKind::SplashPotion | ThrownKind::LingeringPotion => 0.05,
            _ => 0.03,
        }
    }
    fn is_potion(self) -> bool {
        matches!(self, ThrownKind::SplashPotion | ThrownKind::LingeringPotion)
    }
}

pub struct Thrown {
    pub kind: ThrownKind,
    pub core: ProjectileCore,
}

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::info!("unimplemented: {what}");
    }
}

impl Thrown {
    pub fn new(kind: ThrownKind, seed: i64) -> Thrown {
        Thrown { kind, core: ProjectileCore::new(seed) }
    }

    /// vanilla `getItem()`
    pub fn item(e: &EntityBase) -> ItemStack {
        match e.data.get(DATA_ITEM) {
            Some(DataValue::Item(s)) => s.clone(),
            _ => ItemStack::EMPTY,
        }
    }
    /// vanilla `setItem(source)` (`copyWithCount(1)`)
    pub fn set_item(e: &mut EntityBase, s: &ItemStack) {
        e.data.set(DATA_ITEM, DataValue::Item(s.copy_with_count(1)));
    }

    fn thrown_source(&mut self, e: &EntityBase, ctx: &Ctx) -> DamageSource {
        let me = projectile_actor(e);
        let owner = self.core.owner_info(ctx).map(|o| o.actor);
        DamageSource::indirect("minecraft:thrown", me, owner)
    }

    /// vanilla `Projectile.onHit` (+ the subclasses' `onHit` / `onHitEntity` / `onHitBlock`)
    fn on_hit(&mut self, e: &mut EntityBase, ctx: &mut Ctx, hit: Hit) {
        // ---- Projectile.onHit
        match &hit {
            Hit::Entity { target, .. } => {
                if let Target::Entity(h) = target
                    && ctx
                        .level
                        .entities
                        .get(*h)
                        .is_some_and(|o| crate::entity::living::entity_has_tag(o.base.kind, "minecraft:redirectable_projectile"))
                {
                    once("redirecting fireballs / wind charges hit by thrown projectiles");
                }
                self.on_hit_entity(e, ctx, *target);
                ctx.game_event("minecraft:projectile_land", e.block_position(), None);
            }
            Hit::Block(b) => {
                self.on_hit_block(e, ctx, b);
                ctx.game_event("minecraft:projectile_land", b.pos, None);
            }
            Hit::Miss => {}
        }
        // ---- the subclass
        match self.kind {
            ThrownKind::Snowball => {
                crate::combat::packets::broadcast_entity_event(e, 3);
                e.discard();
            }
            ThrownKind::Egg => self.egg_hatch(e, ctx),
            ThrownKind::EnderPearl => self.pearl_teleport(e, ctx),
            ThrownKind::ExperienceBottle => {
                ctx.level_event(None, 2002, e.block_position(), crate::item::potion::BASE_POTION_COLOR);
                if !e.data.bool(crate::entity::data::base::SILENT) {
                    ctx.level_event(None, 1052, e.block_position(), 0);
                }
                let r = &mut self.core.random;
                let xp = 3 + r.next_int_bound(5) + r.next_int_bound(5);
                let dir = match &hit {
                    Hit::Block(b) => {
                        let (x, y, z) = b.direction.to_direction().offset();
                        Vec3::new(x as f64, y as f64, z as f64)
                    }
                    _ => vec::scale(e.delta, -1.0),
                };
                if let Some(loc) = hit.location() {
                    crate::entity::types::experience_orb::award_with_direction(ctx, loc, dir, xp);
                }
                e.discard();
            }
            ThrownKind::SplashPotion | ThrownKind::LingeringPotion => self.potion_hit(e, ctx, &hit),
        }
    }

    /// vanilla `onHitEntity` of the subclasses
    fn on_hit_entity(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: Target) {
        let damage = match self.kind {
            // Snowball: 3 to blazes, else 0
            ThrownKind::Snowball => {
                let blaze = matches!(target, Target::Entity(h) if ctx.level.entities.get(h).is_some_and(|o| o.base.kind == super::kind("minecraft:blaze")));
                if blaze { 3.0 } else { 0.0 }
            }
            ThrownKind::Egg | ThrownKind::EnderPearl => 0.0,
            // ThrownExperienceBottle / potions: no onHitEntity override
            _ => return,
        };
        let src = self.thrown_source(e, ctx);
        // vanilla Entity.hurt → hurtServer
        crate::combat::hurt(ctx, target, &src, damage);
    }

    /// vanilla `Projectile.onHitBlock` (`BlockState.onProjectileHit`) + the potions' fire dousing
    fn on_hit_block(&mut self, e: &mut EntityBase, ctx: &mut Ctx, hit: &BlockHit) {
        projectile_hit_block(ctx, hit, false);
        if self.kind.is_potion() {
            let pc = PotionContents::of_stack(&Self::item(e));
            if pc.is_tag("minecraft:douses_fire") {
                let dir = hit.direction.to_direction();
                let p = hit.pos.relative(dir);
                self.douse_fire(e, ctx, p);
                self.douse_fire(e, ctx, p.relative(dir.opposite()));
                // Direction.Plane.HORIZONTAL order: north, east, south, west
                for d in [
                    mc_protocol::types::Direction::North,
                    mc_protocol::types::Direction::East,
                    mc_protocol::types::Direction::South,
                    mc_protocol::types::Direction::West,
                ] {
                    self.douse_fire(e, ctx, p.relative(d));
                }
            }
        }
    }

    /// vanilla `AbstractThrownPotion.douseFire`
    fn douse_fire(&mut self, _e: &mut EntityBase, ctx: &mut Ctx, pos: BlockPos) {
        use crate::block::StateExt;
        let s = ctx.block_state(pos);
        let b = s.block();
        if ctx.block_in_tag("minecraft:fire", b) {
            ctx.destroy_block(pos, false, None, 512);
            return;
        }
        let lit = s.has_prop("lit") && s.bool_prop("lit");
        if lit && (ctx.block_in_tag("minecraft:candles", b) || ctx.block_in_tag("minecraft:candle_cakes", b)) {
            crate::block::behaviours::candle::extinguish(ctx, s, pos);
        } else if lit && ctx.block_in_tag("minecraft:campfires", b) {
            ctx.level_event(None, 1009, pos, 0);
            crate::block::behaviours::campfire::douse(ctx, pos, s);
            ctx.set_block_and_update(pos, s.with_bool("lit", false));
        }
    }

    /// vanilla `ThrownEgg.onHit`
    fn egg_hatch(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.core.random.next_int_bound(8) == 0 {
            let mut count = 1;
            if self.core.random.next_int_bound(32) == 0 {
                count = 4;
            }
            let item = Self::item(e);
            let variant = item.component("minecraft:chicken/variant").and_then(|t| t.as_str().map(mc_registry::qualified));
            for _ in 0..count {
                let kind = super::kind("minecraft:chicken");
                let Some(mut chicken) = crate::entity::mobs::new_mob(ctx, kind, e.pos) else { break };
                {
                    let Entity { base, logic } = &mut chicken;
                    if let Some(a) = logic.as_any_mut().downcast_mut::<crate::entity::mobs::animal::Animal>() {
                        a.set_age(base, -24000);
                        if let Some(v) = &variant {
                            a.set_variant(base, v);
                        }
                    }
                    crate::entity::mobs::snap_to(base, e.pos, e.y_rot, 0.0);
                    let [w, h, _] = base.dims();
                    if !crate::entity::free_position::fudge_position_after_size_change(ctx, base, (0.0, 0.0), (w, h)) {
                        break;
                    }
                    base.old_pos = base.pos;
                }
                ctx.add_fresh_entity(chicken);
            }
        }
        crate::combat::packets::broadcast_entity_event(e, 3);
        e.discard();
    }

    /// vanilla `ThrownEnderpearl.onHit` (after `super.onHit`)
    fn pearl_teleport(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // the 32 portal particles draw from the entity random
        for _ in 0..32 {
            self.core.random.next_double();
            self.core.random.next_gaussian();
            self.core.random.next_gaussian();
        }
        if e.removed.is_some() {
            return;
        }
        let Some(owner) = pearl_owner(ctx, self.core.owner) else {
            e.discard();
            return;
        };
        if !pearl_may_teleport(ctx, &owner) {
            e.discard();
            return;
        }
        // vanilla oldPosition(): the position at the start of this tick
        let to = e.old_pos;
        match owner {
            PearlOwner::Player(i) => {
                let r = self.core.random.next_float();
                let monsters = ctx.rule_bool("minecraft:spawn_mobs") && ctx.rule_bool("minecraft:spawn_monsters");
                if r < 0.05 && monsters && ctx.world.difficulty != crate::config::properties::Difficulty::Peaceful {
                    let p = &ctx.players[i];
                    let (pos, yr, xr) = (p.pos, p.y_rot, p.x_rot);
                    if p.level == ctx.li {
                        match crate::entity::mobs::new_mob(ctx, super::kind("minecraft:endermite"), pos) {
                            Some(mut m) => {
                                crate::entity::mobs::snap_to(&mut m.base, pos, yr, xr);
                                ctx.add_fresh_entity(m);
                            }
                            None => once("endermites from ender pearls (mob not simulated)"),
                        }
                    } else {
                        once("endermites spawned in another dimension than the pearl");
                    }
                }
                if e.portal_cooldown > 0 {
                    // vanilla owner.setPortalCooldown()
                    ctx.players[i].combat.portal_cooldown = 300;
                }
                teleport_player_by_pearl(ctx, i, to);
                ctx.play_sound(None, to, "minecraft:entity.player.teleport", sound_source::PLAYERS, 1.0, 1.0);
            }
            PearlOwner::Entity(h) => {
                if let Some(o) = ctx.level.entities.get_mut(h) {
                    o.base.pos = to;
                    o.base.delta = Vec3::ZERO;
                    o.base.fall_distance = 0.0;
                    o.base.needs_sync = true;
                    o.base.sync_position = true;
                }
                ctx.level.entities.update_section(h);
                ctx.play_sound(None, to, "minecraft:entity.player.teleport", sound_source::PLAYERS, 1.0, 1.0);
            }
        }
        e.discard();
    }

    /// vanilla `AbstractThrownPotion.onHit` (+ `onHitAsPotion` of splash / lingering)
    fn potion_hit(&mut self, e: &mut EntityBase, ctx: &mut Ctx, hit: &Hit) {
        let item = Self::item(e);
        let pc = PotionContents::of_stack(&item);
        affect_entities_around(ctx, e, &pc, self.core.owner_info(ctx).map(|o| o.actor));
        if pc.has_effects() {
            match self.kind {
                ThrownKind::SplashPotion => self.splash(e, ctx, &item, &pc, hit),
                _ => self.linger(e, ctx, &item, hit),
            }
        }
        let instant = pc.potion.is_some() && pc.potion_has_instant_effects();
        ctx.level_event(None, if instant { 2007 } else { 2002 }, e.block_position(), pc.color());
        if !e.data.bool(crate::entity::data::base::SILENT) {
            ctx.level_event(None, if instant { 1053 } else { 1052 }, e.block_position(), 0);
        }
        e.discard();
    }

    /// vanilla `ThrownSplashPotion.onHitAsPotion`
    fn splash(&mut self, e: &mut EntityBase, ctx: &mut Ctx, item: &ItemStack, pc: &PotionContents, hit: &Hit) {
        let scale_d = item.component("minecraft:potion_duration_scale").and_then(|t| t.as_f64()).unwrap_or(1.0) as f32;
        let effects = pc.all_effects();
        let loc = hit.location().unwrap_or(e.pos);
        let potion_box = e.bb().moved(vec::sub(loc, e.pos));
        let effect_box = potion_box.inflate(4.0, 2.0, 4.0);
        let margin = super::projectile::compute_margin(e.tick_count) as f64;
        let victims = living_in_box(ctx, &effect_box);
        if victims.is_empty() {
            return;
        }
        let owner = self.core.owner_info(ctx);
        // getEffectSource(): the owner, else the potion
        let effect_source = owner.as_ref().map(|o| o.id).unwrap_or(e.id);
        for v in victims {
            if v.dead_or_dying {
                continue;
            }
            let dist = aabb_distance_sqr(&potion_box, &v.bb.inflate(margin, margin, margin));
            if dist >= 16.0 {
                continue;
            }
            let scale = 1.0 - dist.sqrt() / 4.0;
            for inst in &effects {
                if effects::is_instantaneous(inst.effect) {
                    let mut me = projectile_actor(e);
                    // AbstractThrownPotion.calculateHorizontalHurtKnockbackDirection: victim − potion
                    me.projectile = Some(ProjectileInfo { delta: vec::sub(v.pos, e.pos), pierce_level: 0, is_arrow: false });
                    apply_instantaneous(
                        ctx,
                        Some(me),
                        owner.as_ref().map(|o| o.actor.clone()),
                        v.target,
                        inst.effect,
                        inst.amplifier,
                        scale,
                    );
                } else {
                    let duration = if inst.is_infinite() || inst.duration == 0 {
                        inst.duration
                    } else {
                        crate::loot::java_d2i(scale * inst.duration as f64 * scale_d as f64 + 0.5)
                    };
                    let ne = EffectInstance::new(inst.effect, duration, inst.amplifier, inst.ambient, inst.visible, inst.visible);
                    if !ne.ends_within(20) {
                        crate::combat::add_effect_to(ctx, v.target, ne, Some(effect_source));
                    }
                }
            }
        }
    }

    /// vanilla `ThrownLingeringPotion.onHitAsPotion`
    fn linger(&mut self, e: &mut EntityBase, ctx: &mut Ctx, item: &ItemStack, hit: &Hit) {
        let pos = match hit {
            Hit::Entity { target, .. } => crate::combat::target_pos(ctx, *target).unwrap_or(e.pos),
            _ => e.pos,
        };
        let owner = self.core.owner_info(ctx).filter(|o| o.living).map(|o| (o.actor.uuid, o.id));
        let cloud = super::area_effect_cloud::lingering_cloud(ctx, pos, owner, item);
        ctx.add_fresh_entity(cloud);
    }
}

/// The owner a pearl teleports (players in any dimension, entities in this level).
#[derive(Clone, Copy)]
enum PearlOwner {
    Player(usize),
    Entity(crate::entity::Handle),
}

/// vanilla `ThrownEnderpearl.getOwner` (`EntityReference.getEntity(level)`: any dimension;
/// non-player entities of other dimensions are not reachable from here)
fn pearl_owner(ctx: &Ctx, owner: Option<Uuid>) -> Option<PearlOwner> {
    let u = owner?;
    if let Some(i) = ctx.players.iter().position(|p| p.profile.id == u && !p.removed) {
        return Some(PearlOwner::Player(i));
    }
    let h = ctx.level.entities.handle_of_uuid(&u)?;
    ctx.level.entities.get(h).filter(|o| o.base.removed.is_none()).map(|_| PearlOwner::Entity(h))
}

/// vanilla `isAllowedToTeleportOwner`
fn pearl_may_teleport(ctx: &Ctx, owner: &PearlOwner) -> bool {
    match *owner {
        PearlOwner::Player(i) => {
            let p = &ctx.players[i];
            // same level: alive and not sleeping; other level: canUsePortal(true) = alive
            p.health > 0.0 && !p.removed
        }
        PearlOwner::Entity(h) => {
            ctx.level.entities.get(h).is_some_and(|o| o.base.is_alive_living() && !crate::entity::living::sleep::is_sleeping(&o.base))
        }
    }
}

/// vanilla `ServerPlayer.teleport(new TeleportTransition(level, pos, ZERO, 0, 0,
/// Relative.ROTATION, DO_NOTHING))` + `resetFallDistance` + the 5 ender-pearl damage.
fn teleport_player_by_pearl(ctx: &mut Ctx, i: usize, to: Vec3) {
    let src = DamageSource::of("minecraft:ender_pearl");
    if crate::entity::riding::player_vehicle(ctx, i).is_some() {
        crate::entity::riding::player_stop_riding(ctx, i);
    }
    if ctx.players[i].level == ctx.li {
        let tick = ctx.tick;
        let p = &mut ctx.players[i];
        let (yr, xr) = (p.y_rot, p.x_rot);
        p.teleport(tick, to, yr, xr);
        p.combat.fall_distance = 0.0;
        crate::combat::player::hurt_player(ctx, i, &src, 5.0);
    } else {
        // another dimension: vanilla changes the player's level first, then hurts it there
        let p = &mut ctx.players[i];
        p.combat.fall_distance = 0.0;
        let (uuid, yr, xr) = (p.profile.id, p.y_rot, p.x_rot);
        crate::combat::player::hurt_player(ctx, i, &src, 5.0);
        ctx.deferred.push(Deferred::ChangeDimension { player: uuid, to_level: ctx.li, pos: to, y_rot: yr, x_rot: xr });
    }
}

/// A projectile entity as a damage actor.
pub fn projectile_actor(e: &EntityBase) -> Actor {
    let mut a = crate::combat::actor_of_entity(e);
    a.projectile = Some(ProjectileInfo { delta: e.delta, pierce_level: 0, is_arrow: false });
    a
}

/// vanilla `BlockState.onProjectileHit` for the blocks mcrs reacts to (target blocks; the
/// other reactions — TNT lit by burning projectiles, bells, chorus flowers, pointed dripstone,
/// decorated pots — are logged).
pub fn projectile_hit_block(ctx: &mut Ctx, hit: &BlockHit, is_arrow: bool) {
    let state = ctx.block_state(hit.pos);
    if state.block() == crate::block::block("minecraft:target") {
        crate::redstone::misc::target_hit(ctx, hit.pos, hit.direction.to_direction(), hit.location, is_arrow);
    } else {
        once("block onProjectileHit reactions other than target blocks (TNT by burning projectiles, bells, chorus flowers, …)");
    }
}

/// A living entity seen by an area query (vanilla `getEntitiesOfClass(LivingEntity.class, box)`).
#[derive(Clone)]
pub struct LivingRef {
    pub target: Target,
    pub id: i32,
    pub kind: mc_data::EntityKind,
    pub pos: Vec3,
    pub bb: Aabb,
    pub dead_or_dying: bool,
    pub on_fire: bool,
    pub alive: bool,
    pub sensitive_to_water: bool,
}

/// Living entities (stored entities, then players; spectators excluded) whose box intersects
/// `b`.
pub fn living_in_box(ctx: &Ctx, b: &Aabb) -> Vec<LivingRef> {
    let mut out = Vec::new();
    ctx.level.entities.query(b, |h, o| {
        let e = &o.base;
        if e.living.is_some() && e.removed.is_none() && e.bb().intersects(b) {
            let fire_immune = e.kind.properties().fire_immune;
            out.push(LivingRef {
                target: Target::Entity(h),
                id: e.id,
                kind: e.kind,
                pos: e.pos,
                bb: e.bb(),
                dead_or_dying: e.is_dead_or_dying() || e.kind == super::kind("minecraft:armor_stand"),
                on_fire: !fire_immune && e.remaining_fire_ticks > 0,
                alive: e.is_alive_living(),
                sensitive_to_water: o.logic.is_sensitive_to_water(),
            });
        }
        out.len() < 4096
    });
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        if !p.is_spectator() && p.bounding_box().intersects(b) {
            out.push(LivingRef {
                target: Target::Player(i),
                id: p.entity_id,
                kind: super::kind("minecraft:player"),
                pos: p.pos,
                bb: p.bounding_box(),
                dead_or_dying: p.health <= 0.0,
                on_fire: p.combat.remaining_fire_ticks > 0 && !p.is_creative(),
                alive: p.health > 0.0,
                sensitive_to_water: false,
            });
        }
    }
    out
}

/// vanilla `AABB.distanceToSqr(AABB)`
pub fn aabb_distance_sqr(a: &Aabb, b: &Aabb) -> f64 {
    let dx = (a.min[0] - b.max[0]).max(b.min[0] - a.max[0]).max(0.0);
    let dy = (a.min[1] - b.max[1]).max(b.min[1] - a.max[1]).max(0.0);
    let dz = (a.min[2] - b.max[2]).max(b.min[2] - a.max[2]).max(0.0);
    dx * dx + dy * dy + dz * dz
}

/// vanilla `AbstractThrownPotion.affectEntitiesAround` (water: hurt water-sensitive mobs,
/// extinguish burning entities; axolotl rehydration is not simulated)
fn affect_entities_around(ctx: &mut Ctx, e: &EntityBase, pc: &PotionContents, owner: Option<Actor>) {
    let hurts = pc.is_tag("minecraft:hurts_water_sensitive_entities");
    let extinguishes = pc.is_tag("minecraft:extinguishes_entities");
    let b = e.bb().inflate(4.0, 2.0, 4.0);
    if hurts || extinguishes {
        for v in living_in_box(ctx, &b) {
            if !(v.sensitive_to_water || v.on_fire) {
                continue;
            }
            if vec::distance_to_sqr(e.pos, v.pos) < 16.0 {
                if hurts && v.sensitive_to_water {
                    let src = DamageSource::indirect("minecraft:indirect_magic", projectile_actor(e), owner.clone());
                    crate::combat::hurt(ctx, v.target, &src, 1.0);
                }
                if extinguishes && v.on_fire && v.alive {
                    extinguish_fire(ctx, v.target);
                }
            }
        }
    }
    if pc.is_tag("minecraft:rehydrates_axolotls") {
        let axolotl = super::kind("minecraft:axolotl");
        let mut found = false;
        ctx.level.entities.query(&b, |_, o| {
            found |= o.base.kind == axolotl;
            !found
        });
        if found {
            once("axolotl rehydration by water potions (axolotls not simulated)");
        }
    }
}

/// vanilla `Entity.extinguishFire` (sound when burning, then `clearFire`)
pub fn extinguish_fire(ctx: &mut Ctx, t: Target) {
    match t {
        Target::Player(i) => {
            let p = &mut ctx.players[i];
            if p.combat.remaining_fire_ticks > 0 {
                let at = p.pos;
                let pitch = 1.6 + (p.random.next_float() - p.random.next_float()) * 0.4;
                ctx.play_sound(None, at, "minecraft:entity.generic.extinguish_fire", sound_source::PLAYERS, 0.7, pitch);
            }
            let p = &mut ctx.players[i];
            p.combat.remaining_fire_ticks = p.combat.remaining_fire_ticks.min(0);
        }
        Target::Entity(h) => {
            let Some(o) = ctx.level.entities.get_mut(h) else { return };
            let burning = o.base.remaining_fire_ticks > 0 && !o.base.kind.properties().fire_immune;
            o.base.remaining_fire_ticks = o.base.remaining_fire_ticks.min(0);
            if burning {
                let (pos, kind) = (o.base.pos, o.base.kind);
                let r = o.base.living.as_deref_mut().map(|l| (l.random.next_float(), l.random.next_float())).unwrap_or((0.0, 0.0));
                ctx.play_sound(
                    None,
                    pos,
                    "minecraft:entity.generic.extinguish_fire",
                    crate::entity::living::hurt::sound_source(kind),
                    0.7,
                    1.6 + (r.0 - r.1) * 0.4,
                );
            }
        }
    }
}

/// vanilla `MobEffect.applyInstantaneousEffect(level, source, owner, mob, amplification,
/// scale)` (instant health / damage scaled, saturation for players).
pub fn apply_instantaneous(ctx: &mut Ctx, source: Option<Actor>, owner: Option<Actor>, target: Target, effect: u8, amp: i32, scale: f64) {
    match effects::def(effect).kind {
        effects::Kind::InstantHealth | effects::Kind::InstantDamage => {
            let is_harm = effects::def(effect).kind == effects::Kind::InstantDamage;
            let inverted = match target {
                Target::Player(_) => false,
                Target::Entity(h) => ctx
                    .level
                    .entities
                    .get(h)
                    .is_some_and(|o| crate::entity::living::entity_has_tag(o.base.kind, "minecraft:inverted_healing_and_harm")),
            };
            if is_harm == inverted {
                let amount = crate::loot::java_d2i(scale * 4i32.wrapping_shl(amp as u32) as f64 + 0.5) as f32;
                match target {
                    Target::Player(i) => crate::combat::player::heal(ctx, i, amount),
                    Target::Entity(h) => {
                        if let Some(o) = ctx.level.entities.get_mut(h) {
                            crate::entity::living::tick::heal(&mut o.base, amount);
                        }
                    }
                }
            } else {
                let amount = crate::loot::java_d2i(scale * 6i32.wrapping_shl(amp as u32) as f64 + 0.5) as f32;
                let src = match source {
                    None => DamageSource::of("minecraft:magic"),
                    Some(s) => DamageSource::indirect("minecraft:indirect_magic", s, owner),
                };
                crate::combat::hurt(ctx, target, &src, amount);
            }
        }
        effects::Kind::Saturation => {
            if let Target::Player(i) = target {
                crate::combat::food::eat(&mut ctx.players[i], amp + 1, 1.0);
            }
        }
        _ => {}
    }
}

/// A thrown item projectile at the shooter's eye height − 0.1 (vanilla
/// `ThrowableItemProjectile(type, owner, level, stack)`), owned by the shooter.
pub fn new_from_shooter(ctx: &mut Ctx, kind: ThrownKind, pos: Vec3, eye_y: f64, owner: (Uuid, i32), stack: &ItemStack) -> Entity {
    let seed: i64 = rand::random();
    let mut logic = Thrown::new(kind, seed);
    logic.core.set_owner(Some(owner));
    let id = ctx.ids.allocate();
    let p = Vec3::new(pos.x, eye_y - 0.10000000149011612, pos.z);
    let mut e = Entity::new(super::kind(kind.entity_name()), id, p, Box::new(logic));
    Thrown::set_item(&mut e.base, stack);
    e
}

/// A thrown item projectile at `pos` without owner (dispensers: `asProjectile`).
pub fn new_at(ctx: &mut Ctx, kind: ThrownKind, pos: Vec3, stack: &ItemStack) -> Entity {
    let seed: i64 = rand::random();
    let logic = Thrown::new(kind, seed);
    let id = ctx.ids.allocate();
    let mut e = Entity::new(super::kind(kind.entity_name()), id, pos, Box::new(logic));
    Thrown::set_item(&mut e.base, stack);
    e
}

/// Throw `stack` from player `i` like the item classes' `use` (`spawnProjectileFromRotation`).
pub fn throw_from_player(
    ctx: &mut Ctx,
    i: usize,
    kind: ThrownKind,
    stack: &ItemStack,
    y_offset: f32,
    pow: f32,
    uncertainty: f32,
) -> Option<crate::entity::Handle> {
    let p = &ctx.players[i];
    let owner = (p.profile.id, p.entity_id);
    let (pos, eye, x_rot, y_rot, known, on_ground) = (p.pos, p.eye_pos().y, p.x_rot, p.y_rot, p.combat.known_movement, p.on_ground);
    let mut e = new_from_shooter(ctx, kind, pos, eye, owner, stack);
    {
        let Entity { base, logic } = &mut e;
        let t = logic.as_any_mut().downcast_mut::<Thrown>()?;
        t.core.shoot_from_rotation(base, x_rot, y_rot, y_offset, pow, uncertainty, known, on_ground);
    }
    ctx.add_fresh_entity(e)
}

impl EntityLogic for Thrown {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(DATA_ITEM, DataValue::Item(ItemStack::of(self.kind.default_item(), 1).unwrap_or(ItemStack::EMPTY)));
    }
    fn default_gravity(&self) -> f64 {
        self.kind.gravity()
    }
    fn air_drag(&self) -> f32 {
        0.99
    }
    fn spawn_data(&self, _e: &EntityBase) -> i32 {
        self.core.owner_id.unwrap_or(0)
    }
    fn is_attackable(&self) -> bool {
        false
    }
    fn hurt(&mut self, e: &mut EntityBase, _ctx: &mut Ctx, source: &DamageSource, _amount: f32) -> bool {
        super::projectile::hurt_projectile(e, source)
    }
    /// vanilla `ThrowableProjectile.tick` (+ `ThrownEnderpearl.tick`)
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.kind == ThrownKind::EnderPearl
            && let Some(u) = self.core.owner
            && let Some(i) = ctx.players.iter().position(|p| p.profile.id == u && !p.removed)
            && ctx.players[i].health <= 0.0
            && ctx.rule_bool("minecraft:ender_pearls_vanish_on_death")
        {
            // vanilla: a dead owner (who has not won the game) makes the pearl vanish
            e.discard();
            return;
        }
        // handleFirstTickBubbleColumn: not modelled
        apply_gravity(e, self.kind.gravity());
        // applyInertia
        let inertia = if self.core.was_touching_water { 0.8f32 } else { 0.99f32 };
        e.delta = vec::scale(e.delta, inertia as f64);
        let hit = self.core.hit_on_move_vector(e, ctx, ClipBlock::Collider);
        let new_pos = hit.location().unwrap_or_else(|| vec::add(e.pos, e.delta));
        e.pos = new_pos;
        // updateRotation
        let m = e.delta;
        let sd = (m.x * m.x + m.z * m.z).sqrt();
        e.x_rot = lerp_rotation(e.x_rot, (crate::physics::mth_atan2(m.y, sd) * 57.2957763671875) as f32);
        e.y_rot = lerp_rotation(e.y_rot, (crate::physics::mth_atan2(m.x, m.z) * 57.2957763671875) as f32);
        crate::entity::living::travel::apply_effects_from_blocks(e, self, ctx);
        self.core.projectile_tick(e, ctx, true);
        if !hit.is_miss()
            && e.removed.is_none()
            && let Some(h) = self.core.deflect_or_hit(e, ctx, hit)
        {
            self.on_hit(e, ctx, h);
        }
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        self.core.save(out);
        if let Some(it) = Self::item(e).to_nbt() {
            out.insert("Item".into(), Tag::Compound(it));
        }
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        self.core.load(nbt);
        let item = nbt.get("Item").and_then(|v| v.as_compound()).and_then(ItemStack::from_nbt).filter(|s| !s.is_empty());
        let item = item.unwrap_or_else(|| ItemStack::of(self.kind.default_item(), 1).unwrap_or(ItemStack::EMPTY));
        Self::set_item(e, &item);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Owner", "LeftOwner", "HasBeenShot", "can_break", "Item"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in [
            ThrownKind::Snowball,
            ThrownKind::Egg,
            ThrownKind::EnderPearl,
            ThrownKind::ExperienceBottle,
            ThrownKind::SplashPotion,
            ThrownKind::LingeringPotion,
        ] {
            assert_eq!(ThrownKind::from_entity(k.entity_name()), Some(k));
            assert!(mc_data::EntityKind::from_name(k.entity_name()).is_some());
            assert!(ItemStack::of(k.default_item(), 1).is_some());
        }
    }

    #[test]
    fn aabb_distance() {
        let a = Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        let b = Aabb::new(3.0, 0.0, 0.0, 4.0, 1.0, 1.0);
        assert_eq!(aabb_distance_sqr(&a, &b), 4.0);
        assert_eq!(aabb_distance_sqr(&a, &a), 0.0);
    }

    #[test]
    fn nbt_round_trip_keeps_item_and_owner() {
        let mut t = Thrown::new(ThrownKind::SplashPotion, 1);
        let mut e = EntityBase::new(super::super::kind("minecraft:splash_potion"), 1, Uuid::nil(), Vec3::ZERO);
        t.define_data(&mut e.data);
        let mut s = ItemStack::of("minecraft:splash_potion", 3).unwrap();
        s.set(
            "minecraft:potion_contents",
            Tag::Compound({
                let mut c = Compound::new();
                c.insert("potion".into(), Tag::String("minecraft:healing".into()));
                c
            }),
        );
        Thrown::set_item(&mut e, &s);
        t.core.set_owner(Some((Uuid::from_u128(7), 5)));
        let mut out = Compound::new();
        t.save(&e, &mut out);
        let mut t2 = Thrown::new(ThrownKind::SplashPotion, 2);
        let mut e2 = EntityBase::new(super::super::kind("minecraft:splash_potion"), 2, Uuid::nil(), Vec3::ZERO);
        t2.define_data(&mut e2.data);
        t2.load(&mut e2, &out);
        assert_eq!(Thrown::item(&e2).count, 1);
        assert!(PotionContents::of_stack(&Thrown::item(&e2)).is_potion("minecraft:healing"));
        assert_eq!(t2.core.owner, Some(Uuid::from_u128(7)));
    }
}
