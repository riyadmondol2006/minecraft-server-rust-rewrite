//! vanilla `Projectile` for the non-arrow projectiles: owner by UUID (`EntityReference`),
//! leaving the owner (`checkLeftOwner`), `shoot` / `shootFromRotation`, `canHitEntity`,
//! `ProjectileUtil.getHitResultOnMoveVector` / `getEntityHitResult` (nearest entity, margin),
//! `hitTargetOrDeflectSelf` (deflection by `#deflects_projectiles`), NBT (`Owner`, `LeftOwner`,
//! `HasBeenShot`, `can_break`), and the parts of `Entity.baseTick` a non-living entity needs
//! (`updateFluidInteraction` with currents and the splash effect).
//!
//! Arrows keep their own copy in `types::arrow` (agent A); new projectile types build on this.
//! Not modelled (explicit): `clipIncludingBorder` world-border hits (the block clip ignores the
//! border), bubble columns on the first tick.
//!
//! OWNERSHIP: gameplay (entities).

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use mc_worldgen::random::LegacyRandom;
use uuid::Uuid;

use crate::combat::Target;
use crate::entity::EntityBase;
use crate::entity::damage::Actor;
use crate::entity::living::fluid::{self, Fluid, FluidInteraction};
use crate::game::ctx::Ctx;
use crate::physics::raycast::{BlockHit, ClipBlock, clip, clip_box};
use crate::physics::{Aabb, floor, vec};

/// The owner as seen from a projectile this tick.
#[derive(Clone)]
pub struct OwnerInfo {
    pub target: Target,
    pub actor: Actor,
    pub bb: Aabb,
    pub player: Option<usize>,
    pub living: bool,
    pub alive: bool,
    pub id: i32,
    /// network id of the owner's root vehicle (itself when not riding)
    pub root_vehicle: i32,
    pub pos: Vec3,
}

/// vanilla `HitResult` of a projectile move.
#[derive(Clone, Debug)]
pub enum Hit {
    Miss,
    Block(BlockHit),
    Entity { target: Target, id: i32, location: Vec3 },
}

impl Hit {
    pub fn is_miss(&self) -> bool {
        matches!(self, Hit::Miss)
    }
    pub fn location(&self) -> Option<Vec3> {
        match self {
            Hit::Miss => None,
            Hit::Block(b) => Some(b.location),
            Hit::Entity { location, .. } => Some(*location),
        }
    }
}

/// vanilla `Projectile` fields (+ the entity's own random and fluid state).
pub struct ProjectileCore {
    pub owner: Option<Uuid>,
    /// the owner's network id when last resolved (AddEntity data)
    pub owner_id: Option<i32>,
    pub left_owner: bool,
    left_owner_checked: bool,
    pub has_been_shot: bool,
    last_deflected_by: Option<i32>,
    /// vanilla `Entity.random`
    pub random: LegacyRandom,
    /// vanilla `wasTouchingWater` (`isInWater`)
    pub was_touching_water: bool,
    pub fluid: FluidInteraction,
    /// `can_break` (adventure-mode block predicate), kept verbatim
    can_break: Option<Tag>,
}

/// vanilla `RandomSource.triangle(mode, deviation)`
pub fn triangle(r: &mut LegacyRandom, mode: f64, deviation: f64) -> f64 {
    mode + deviation * (r.next_double() - r.next_double())
}

/// vanilla `Projectile.lerpRotation`
pub fn lerp_rotation(mut rot_o: f32, rot: f32) -> f32 {
    while rot - rot_o < -180.0 {
        rot_o -= 360.0;
    }
    while rot - rot_o >= 180.0 {
        rot_o += 360.0;
    }
    rot_o + 0.2 * (rot - rot_o)
}

/// Root vehicle (network id) of a player.
pub fn player_root_vehicle(ctx: &Ctx, i: usize) -> i32 {
    let mut id = ctx.players[i].entity_id;
    let mut next = ctx.players[i].combat.vehicle;
    let mut guard = 0;
    while let Some(v) = next {
        guard += 1;
        if guard > 16 {
            break;
        }
        id = v;
        next = ctx.level.entities.handle_of_id(v).and_then(|h| ctx.level.entities.get(h)).and_then(|o| o.base.vehicle);
    }
    id
}

/// Root vehicle (network id) of a stored entity (or the one being ticked).
pub fn entity_root_vehicle(ctx: &Ctx, e: &EntityBase) -> i32 {
    let mut id = e.id;
    let mut next = e.vehicle;
    let mut guard = 0;
    while let Some(v) = next {
        guard += 1;
        if guard > 16 {
            break;
        }
        id = v;
        next = ctx.level.entities.handle_of_id(v).and_then(|h| ctx.level.entities.get(h)).and_then(|o| o.base.vehicle);
    }
    id
}

impl ProjectileCore {
    pub fn new(seed: i64) -> ProjectileCore {
        ProjectileCore {
            owner: None,
            owner_id: None,
            left_owner: false,
            left_owner_checked: false,
            has_been_shot: false,
            last_deflected_by: None,
            random: LegacyRandom::new(seed),
            was_touching_water: false,
            fluid: FluidInteraction::default(),
            can_break: None,
        }
    }

    /// vanilla `setOwner(Entity)`
    pub fn set_owner(&mut self, owner: Option<(Uuid, i32)>) {
        self.owner = owner.map(|o| o.0);
        self.owner_id = owner.map(|o| o.1);
    }

    /// vanilla `getOwner()`: the entity with the owner's UUID in this level.
    pub fn owner_info(&mut self, ctx: &Ctx) -> Option<OwnerInfo> {
        let u = self.owner?;
        if let Some(i) = ctx.level_players().find(|&i| ctx.players[i].profile.id == u) {
            let p = &ctx.players[i];
            self.owner_id = Some(p.entity_id);
            return Some(OwnerInfo {
                target: Target::Player(i),
                actor: crate::combat::actor_of_player(p),
                bb: p.bounding_box(),
                player: Some(i),
                living: true,
                alive: p.health > 0.0 && !p.removed,
                id: p.entity_id,
                root_vehicle: player_root_vehicle(ctx, i),
                pos: p.pos,
            });
        }
        let h = ctx.level.entities.handle_of_uuid(&u)?;
        let o = ctx.level.entities.get(h)?;
        if o.base.removed.is_some() {
            return None;
        }
        self.owner_id = Some(o.base.id);
        Some(OwnerInfo {
            target: Target::Entity(h),
            actor: crate::combat::actor_of_entity(&o.base),
            bb: o.base.bb(),
            player: None,
            living: o.base.living.is_some(),
            alive: o.base.is_alive_living(),
            id: o.base.id,
            root_vehicle: entity_root_vehicle(ctx, &o.base),
            pos: o.base.pos,
        })
    }

    /// vanilla `checkLeftOwner` / `isOutsideOwnerCollisionRange`
    pub fn check_left_owner(&mut self, e: &EntityBase, ctx: &Ctx) {
        if self.left_owner || self.left_owner_checked {
            return;
        }
        self.left_owner = match self.owner_info(ctx) {
            Some(o) => {
                let area = e.bb().expand_towards(e.delta).inflate(1.0, 1.0, 1.0);
                // owner.getRootVehicle().getSelfAndPassengers() filtered by CAN_BE_PICKED
                !self_and_passengers_boxes(ctx, o.root_vehicle).iter().any(|b| area.intersects(b))
            }
            None => true,
        };
        self.left_owner_checked = true;
    }

    /// vanilla `Projectile.getMovementToShoot` + `shoot`: sets motion and rotation.
    pub fn shoot(&mut self, e: &mut EntityBase, xd: f64, yd: f64, zd: f64, pow: f32, uncertainty: f32) {
        let n = vec::normalize(Vec3::new(xd, yd, zd));
        let dev = 0.0172275 * uncertainty as f64;
        let a = triangle(&mut self.random, 0.0, dev);
        let b = triangle(&mut self.random, 0.0, dev);
        let c = triangle(&mut self.random, 0.0, dev);
        let movement = vec::scale(Vec3::new(n.x + a, n.y + b, n.z + c), pow as f64);
        e.delta = movement;
        e.needs_sync = true;
        let sd = (movement.x * movement.x + movement.z * movement.z).sqrt();
        e.y_rot = (crate::physics::mth_atan2(movement.x, movement.z) * 57.2957763671875) as f32;
        e.x_rot = (crate::physics::mth_atan2(movement.y, sd) * 57.2957763671875) as f32;
    }

    /// vanilla `shootFromRotation(source, xRot, yRot, yOffset, pow, uncertainty)`; `known` and
    /// `on_ground` are the shooter's `getKnownMovement()` / `onGround()`.
    #[allow(clippy::too_many_arguments)]
    pub fn shoot_from_rotation(
        &mut self,
        e: &mut EntityBase,
        x_rot: f32,
        y_rot: f32,
        y_offset: f32,
        pow: f32,
        uncertainty: f32,
        known: Vec3,
        on_ground: bool,
    ) {
        let d = 0.017453292f32;
        let xd = -crate::physics::mth_sin((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
        let yd = -crate::physics::mth_sin(((x_rot + y_offset) * d) as f64);
        let zd = crate::physics::mth_cos((y_rot * d) as f64) * crate::physics::mth_cos((x_rot * d) as f64);
        self.shoot(e, xd as f64, yd as f64, zd as f64, pow, uncertainty);
        e.delta = Vec3::new(e.delta.x + known.x, e.delta.y + if on_ground { 0.0 } else { known.y }, e.delta.z + known.z);
    }

    /// vanilla `Projectile.canHitEntity` (candidate: alive, pickable — checked by the caller —
    /// and not riding with the owner while the projectile has not left it)
    fn can_hit(&self, owner: Option<&OwnerInfo>, cand_root: i32) -> bool {
        match owner {
            None => true,
            Some(o) => self.left_owner || o.root_vehicle != cand_root,
        }
    }

    /// vanilla `ProjectileUtil.getHitResultOnMoveVector(this, this::canHitEntity, clipType)`:
    /// the block clip along the motion, then the nearest entity whose box (inflated by
    /// `computeMargin`) the segment crosses.
    pub fn hit_on_move_vector(&mut self, e: &EntityBase, ctx: &Ctx, clip_block: ClipBlock) -> Hit {
        let from = e.pos;
        let delta = e.delta;
        let mut to = vec::add(from, delta);
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
        let block = clip(&*ctx.level, from, to, clip_block, &cctx);
        let mut hit = Hit::Miss;
        if !block.miss {
            to = block.location;
            hit = Hit::Block(block);
        }
        let area = e.bb().expand_towards(delta).inflate(1.0, 1.0, 1.0);
        if let Some((target, id, location)) = self.entity_hit(e, ctx, from, to, &area) {
            hit = Hit::Entity { target, id, location };
        }
        hit
    }

    /// vanilla `ProjectileUtil.getEntityHitResult(level, source, from, to, area, canHitEntity,
    /// computeMargin(source))`
    pub fn entity_hit(&mut self, e: &EntityBase, ctx: &Ctx, from: Vec3, to: Vec3, area: &Aabb) -> Option<(Target, i32, Vec3)> {
        let margin = compute_margin(e.tick_count) as f64;
        let owner = self.owner_info(ctx);
        let mut best: Option<(Target, i32, Vec3)> = None;
        let mut nearest = f64::MAX;
        let mut cands: Vec<(Target, i32, Aabb, i32)> = Vec::new();
        ctx.level.entities.query(area, |h, o| {
            let b = &o.base;
            // canBeHitByProjectile: isAlive && isPickable
            if b.id != e.id && b.removed.is_none() && b.is_alive_living() && o.logic.is_pickable(b) && b.bb().intersects(area) {
                cands.push((Target::Entity(h), b.id, b.bb(), entity_root_vehicle(ctx, b)));
            }
            cands.len() < 1024
        });
        for i in ctx.level_players() {
            let p = &ctx.players[i];
            if !p.is_spectator() && p.health > 0.0 && p.bounding_box().intersects(area) {
                cands.push((Target::Player(i), p.entity_id, p.bounding_box(), player_root_vehicle(ctx, i)));
            }
        }
        for (t, id, bb, root) in cands {
            if !self.can_hit(owner.as_ref(), root) {
                continue;
            }
            let b = bb.inflate(margin, margin, margin);
            if let Some(loc) = clip_box(b.min, b.max, from, to) {
                let dd = vec::length_sqr(vec::sub(loc, from));
                if dd < nearest {
                    nearest = dd;
                    best = Some((t, id, loc));
                }
            }
        }
        best
    }

    /// vanilla `hitTargetOrDeflectSelf` up to the deflection: `Some(hit)` when `onHit` must
    /// run, `None` when the hit was ignored (air) or deflected.
    pub fn deflect_or_hit(&mut self, e: &mut EntityBase, ctx: &Ctx, hit: Hit) -> Option<Hit> {
        match &hit {
            Hit::Entity { target, id, .. } => {
                let deflects = match target {
                    Target::Entity(h) => ctx
                        .level
                        .entities
                        .get(*h)
                        .is_some_and(|o| crate::entity::living::entity_has_tag(o.base.kind, "minecraft:deflects_projectiles")),
                    Target::Player(_) => false,
                };
                if deflects {
                    if self.last_deflected_by != Some(*id) {
                        let ou = self.owner;
                        self.deflect_reverse(e, ou, 1.0);
                        self.last_deflected_by = Some(*id);
                    }
                    return None;
                }
                Some(hit)
            }
            Hit::Block(b) => {
                if ctx.block_state(b.pos).is_air() {
                    return None;
                }
                Some(hit)
            }
            Hit::Miss => None,
        }
    }

    /// vanilla `ProjectileDeflection.REVERSE` + `setOwner(newOwner)`
    pub fn deflect_reverse(&mut self, e: &mut EntityBase, owner: Option<Uuid>, power: f64) {
        let rotation = 170.0 + self.random.next_float() * 20.0;
        e.delta = Vec3::new(e.delta.x * (-power * 0.5), e.delta.y * (-power * 0.5), e.delta.z * (-power * 0.5));
        e.y_rot += rotation;
        e.needs_sync = true;
        self.owner = owner;
    }

    /// vanilla `Projectile.tick` around `Entity.tick`: the shoot game event once, the owner
    /// check, `baseTick` (fluids, portal, fire, void), then `leftOwnerChecked = false`.
    pub fn projectile_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pushed_by_fluid: bool) {
        if !self.has_been_shot {
            ctx.game_event("minecraft:projectile_shoot", e.block_position(), None);
            self.has_been_shot = true;
        }
        self.check_left_owner(e, ctx);
        self.base_tick(e, ctx, pushed_by_fluid);
        self.left_owner_checked = false;
    }

    /// vanilla `Entity.baseTick` for a non-living entity (fluid interaction, then the shared
    /// `entity::base_tick`).
    pub fn base_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pushed_by_fluid: bool) {
        self.update_fluid_interaction(e, ctx, pushed_by_fluid);
        if self.fluid.in_fluid(Fluid::Lava) {
            e.fall_distance *= 0.5;
        }
        crate::entity::base_tick(e, ctx);
    }

    /// vanilla `Entity.updateFluidInteraction` (+ `doWaterSplashEffect` draws)
    pub fn update_fluid_interaction(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pushed: bool) -> bool {
        let bb = e.bb();
        let eye = (floor(e.pos.x), e.eye_y(), floor(e.pos.z));
        let any = self.fluid.update(&*ctx.level, &bb, eye, !pushed);
        let in_water = self.fluid.in_fluid(Fluid::Water);
        let in_lava = self.fluid.in_fluid(Fluid::Lava);
        if in_water {
            crate::entity::motion::reset_fall_distance(e);
            if !self.was_touching_water && !e.first_tick {
                self.water_splash_effect(e, ctx);
            }
        }
        self.was_touching_water = in_water;
        if pushed {
            if in_water {
                e.delta = self.fluid.apply_current(Fluid::Water, e.delta, fluid::WATER_FLOW_SCALE, false);
            }
            if in_lava {
                let scale =
                    if ctx.level.name == "minecraft:the_nether" { fluid::LAVA_FAST_FLOW_SCALE } else { fluid::LAVA_SLOW_FLOW_SCALE };
                e.delta = self.fluid.apply_current(Fluid::Lava, e.delta, scale, false);
            }
        }
        any
    }

    /// vanilla `doWaterSplashEffect` (no controlling passenger): sound + the particle draws.
    fn water_splash_effect(&mut self, e: &EntityBase, ctx: &mut Ctx) {
        let m = e.delta;
        let speed = ((((m.x * m.x * 0.20000000298023224) + m.y * m.y + (m.z * m.z * 0.20000000298023224)).sqrt() as f32) * 0.2).min(1.0);
        let pitch = 1.0 + (self.random.next_float() - self.random.next_float()) * 0.4;
        crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.generic.splash", speed, pitch);
        let w = e.dims()[0];
        let n = 1.0f32 + w * 20.0;
        let mut i = 0;
        while (i as f32) < n {
            // bubble: x, z offsets + the y speed draw
            self.random.next_double();
            self.random.next_double();
            self.random.next_double();
            i += 1;
        }
        let mut i = 0;
        while (i as f32) < n {
            self.random.next_double();
            self.random.next_double();
            i += 1;
        }
        ctx.game_event("minecraft:splash", e.block_position(), None);
    }

    pub fn save(&self, out: &mut Compound) {
        if let Some(u) = &self.owner {
            out.insert("Owner".into(), crate::entity::persist::uuid_tag(u));
        }
        if self.left_owner {
            out.insert("LeftOwner".into(), Tag::Byte(1));
        }
        out.insert("HasBeenShot".into(), Tag::Byte(self.has_been_shot as i8));
        if let Some(cb) = &self.can_break {
            out.insert("can_break".into(), cb.clone());
        }
    }
    pub fn load(&mut self, nbt: &Compound) {
        self.owner = nbt.get("Owner").and_then(crate::entity::persist::uuid_from_tag);
        self.left_owner = nbt.get("LeftOwner").and_then(|v| v.as_bool()).unwrap_or(false);
        self.has_been_shot = nbt.get("HasBeenShot").and_then(|v| v.as_bool()).unwrap_or(false);
        self.can_break = nbt.get("can_break").cloned();
    }
}

/// NBT keys written by [`ProjectileCore::save`].
pub const CORE_KEYS: [&str; 4] = ["Owner", "LeftOwner", "HasBeenShot", "can_break"];

/// vanilla `ProjectileUtil.computeMargin`
pub fn compute_margin(tick_count: i32) -> f32 {
    0.0f32.max(0.3f32.min((tick_count - 2) as f32 / 20.0))
}

/// Boxes of `root` and its passengers (recursive) that can be picked (vanilla
/// `getSelfAndPassengers().filter(CAN_BE_PICKED)`).
fn self_and_passengers_boxes(ctx: &Ctx, root: i32) -> Vec<Aabb> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    let mut guard = 0;
    while let Some(id) = stack.pop() {
        guard += 1;
        if guard > 64 {
            break;
        }
        if let Some(i) = ctx.players.iter().position(|p| p.entity_id == id && !p.removed && p.level == ctx.li) {
            let p = &ctx.players[i];
            if !p.is_spectator() {
                out.push(p.bounding_box());
            }
            continue;
        }
        if let Some(o) = ctx.level.entities.handle_of_id(id).and_then(|h| ctx.level.entities.get(h)) {
            if o.base.removed.is_none() && o.logic.is_pickable(&o.base) {
                out.push(o.base.bb());
            }
            stack.extend(o.base.passengers.iter().copied());
        }
    }
    out
}

/// vanilla `Entity.isInWater()` for a projectile core.
pub fn in_water(core: &ProjectileCore) -> bool {
    core.was_touching_water
}

/// Default projectile logic hooks shared by the projectile types.
pub fn hurt_projectile(e: &mut EntityBase, source: &crate::entity::damage::DamageSource) -> bool {
    // vanilla Projectile.hurtServer: never damaged (velocity resync unless invulnerable)
    if !crate::entity::living::hurt::is_invulnerable_to_base(e, source) {
        e.sync_velocity = true;
    }
    false
}

/// Spawn a projectile entity the vanilla way (`spawnProjectile`: shoot → `addFreshEntity` →
/// `applyOnProjectileSpawned`; the enchantment `projectile_spawned` effects are agent C's
/// engine and are not applied).
pub fn spawn(ctx: &mut Ctx, e: crate::entity::Entity) -> Option<crate::entity::Handle> {
    ctx.add_fresh_entity(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margin_and_rotation_helpers() {
        assert_eq!(compute_margin(1), 0.0);
        assert_eq!(compute_margin(2), 0.0);
        assert_eq!(compute_margin(4), 0.1);
        assert_eq!(compute_margin(100), 0.3);
        assert_eq!(lerp_rotation(170.0, -170.0), -186.0);
    }

    #[test]
    fn shoot_is_normalized_times_power() {
        let mut c = ProjectileCore::new(7);
        let mut e = EntityBase::new(crate::entity::types::kind("minecraft:snowball"), 1, Uuid::nil(), Vec3::ZERO);
        c.shoot(&mut e, 0.0, 0.0, 2.0, 1.5, 0.0);
        assert!((vec::length_sqr(e.delta).sqrt() - 1.5).abs() < 1e-12);
        assert_eq!(e.y_rot, 0.0);
    }
}
