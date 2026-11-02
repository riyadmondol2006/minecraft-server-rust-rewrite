//! vanilla `AbstractArrow` / `Arrow` (`net.minecraft.world.entity.projectile.arrow`) with the
//! `Projectile` base (owner, leaving the owner, shooting) and `ProjectileUtil`'s many-entity hit
//! scan.
//!
//! Flight (water inertia 0.6, air drag 0.99, gravity 0.05), sticking in blocks (shake, despawn
//! after 1200 ticks, falling when the block goes away), entity hits (damage `ceil(speed ×
//! damage)`, crit bonus, piercing, fire, arrow count, the owner's hit sound), deflection when the
//! hurt fails (and breezes' `deflects_projectiles`), pickup, NBT.
//!
//! Not modelled (explicit): tipped-arrow potion contents (color -1, no effects; logged), block
//! `onProjectileHit` reactions (targets, TNT, bells… agent B; logged), enchantment effects of the
//! firing weapon (agent C's engine: power, punch, flame, piercing level), water currents pushing
//! arrows, the world-border bounce, portals.
//!
//! OWNERSHIP: agent A (entities / combat).

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use mc_worldgen::random::LegacyRandom;
use uuid::Uuid;

use crate::combat::Target;
use crate::entity::damage::{Actor, DamageSource, ProjectileInfo};
use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity, base_tick, motion};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::physics::raycast::{BlockHit, ClipBlock, clip, clip_box};
use crate::physics::{Aabb, vec};

/// AbstractArrow / Arrow synched data
pub mod data {
    use super::FIRST_SUBCLASS;
    pub const FLAGS: u8 = FIRST_SUBCLASS;
    pub const PIERCE_LEVEL: u8 = FIRST_SUBCLASS + 1;
    pub const IN_GROUND: u8 = FIRST_SUBCLASS + 2;
    pub const EFFECT_COLOR: u8 = FIRST_SUBCLASS + 3;
}

/// vanilla AbstractArrow.Pickup
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pickup {
    Disallowed = 0,
    Allowed = 1,
    CreativeOnly = 2,
}

impl Pickup {
    /// vanilla byOrdinal (out of range → DISALLOWED)
    fn from_byte(b: i32) -> Pickup {
        match b {
            1 => Pickup::Allowed,
            2 => Pickup::CreativeOnly,
            _ => Pickup::Disallowed,
        }
    }
}

const HIT_SOUND: &str = "minecraft:entity.arrow.hit";

pub struct ArrowEntity {
    /// vanilla Projectile.owner (an entity reference by UUID)
    pub owner: Option<Uuid>,
    /// the owner's network id when last resolved (AddEntity data)
    owner_id: Option<i32>,
    pub left_owner: bool,
    left_owner_checked: bool,
    pub has_been_shot: bool,
    pub in_ground_time: i32,
    pub pickup: Pickup,
    pub shake_time: i32,
    pub life: i32,
    pub base_damage: f64,
    pub sound_event: String,
    piercing_ignore: Option<Vec<i32>>,
    pierced_and_killed: Option<Vec<i32>>,
    pub pickup_item: ItemStack,
    pub weapon: Option<ItemStack>,
    /// effects added with vanilla Arrow.addEffect (stray / bogged arrows), applied on hit
    pub effects: Vec<crate::entity::effects::EffectInstance>,
    pub last_state: Option<BlockState>,
    pub no_physics: bool,
    last_deflected_by: Option<i32>,
    /// vanilla wasTouchingWater (updated at the end of the flying tick, like baseTick)
    was_touching_water: bool,
    random: LegacyRandom,
    /// `Some` for vanilla `ThrownTrident` (an `AbstractArrow` subclass)
    pub trident: Option<TridentState>,
}

/// vanilla `ThrownTrident` fields
#[derive(Clone, Debug, Default)]
pub struct TridentState {
    pub dealt_damage: bool,
    /// vanilla clientSideReturnTridentTickCount (the return sound plays once)
    pub return_ticks: i32,
}

/// ThrownTrident synched data (after AbstractArrow's)
pub mod trident_data {
    pub const LOYALTY: u8 = super::FIRST_SUBCLASS + 3;
    pub const FOIL: u8 = super::FIRST_SUBCLASS + 4;
}

/// Who the owner is right now.
#[derive(Clone)]
struct OwnerInfo {
    target: Target,
    actor: Actor,
    bb: Aabb,
    player: Option<usize>,
    living: bool,
    living_alive: bool,
    spectator: bool,
    eye: Vec3,
    width: f32,
}

/// vanilla Mth.ceil(double)
fn ceil_i(v: f64) -> i32 {
    let i = v as i32;
    if v > i as f64 { i.wrapping_add(1) } else { i }
}

/// vanilla Math.signum (0 and NaN map to themselves)
fn signum(v: f64) -> f64 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        v
    }
}

/// vanilla AABB.contains(Vec3) (half-open)
fn contains(b: &Aabb, p: Vec3) -> bool {
    p.x >= b.min[0] && p.x < b.max[0] && p.y >= b.min[1] && p.y < b.max[1] && p.z >= b.min[2] && p.z < b.max[2]
}

/// vanilla Projectile.lerpRotation
fn lerp_rotation(mut rot_o: f32, rot: f32) -> f32 {
    while rot - rot_o < -180.0 {
        rot_o -= 360.0;
    }
    while rot - rot_o >= 180.0 {
        rot_o += 360.0;
    }
    rot_o + 0.2 * (rot - rot_o)
}

/// vanilla RandomSource.triangle(mode, deviation)
fn triangle(r: &mut LegacyRandom, mode: f64, deviation: f64) -> f64 {
    mode + deviation * (r.next_double() - r.next_double())
}

impl ArrowEntity {
    pub fn new(seed: i64) -> ArrowEntity {
        ArrowEntity {
            owner: None,
            owner_id: None,
            left_owner: false,
            left_owner_checked: false,
            has_been_shot: false,
            in_ground_time: 0,
            pickup: Pickup::Disallowed,
            shake_time: 0,
            life: 0,
            base_damage: 2.0,
            sound_event: HIT_SOUND.into(),
            piercing_ignore: None,
            pierced_and_killed: None,
            pickup_item: ItemStack::of("minecraft:arrow", 1).unwrap_or(ItemStack::EMPTY),
            weapon: None,
            effects: Vec::new(),
            last_state: None,
            no_physics: false,
            last_deflected_by: None,
            was_touching_water: false,
            random: LegacyRandom::new(seed),
            trident: None,
        }
    }

    /// vanilla `new ThrownTrident(type, level)`: trident pickup item, `TRIDENT_HIT_GROUND`
    pub fn new_trident(seed: i64) -> ArrowEntity {
        let mut a = ArrowEntity::new(seed);
        a.trident = Some(TridentState::default());
        a.pickup_item = ItemStack::of("minecraft:trident", 1).unwrap_or(ItemStack::EMPTY);
        a.sound_event = "minecraft:item.trident.hit_ground".into();
        a
    }

    /// ThrownTrident.ID_LOYALTY
    pub fn loyalty(e: &EntityBase) -> i32 {
        e.data.byte(trident_data::LOYALTY) as i32
    }

    /// vanilla `ThrownTrident.getLoyaltyFromItem` (`trident_return_acceleration`, 0..127)
    pub fn loyalty_from_item(item: &ItemStack) -> i8 {
        let mut r = LegacyRandom::new(0);
        let v = crate::enchant::effects::modify(
            item,
            "minecraft:trident_return_acceleration",
            0.0,
            &mut r,
            crate::enchant::effects::Requirements::Unchecked,
        );
        (v as i32).clamp(0, 127) as i8
    }

    /// Set the trident item (loyalty + foil data like the vanilla constructor).
    pub fn set_trident_item(&mut self, e: &mut EntityBase, item: &ItemStack) {
        self.pickup_item = item.copy_with_count(1);
        e.data.set(trident_data::LOYALTY, DataValue::Byte(Self::loyalty_from_item(item)));
        e.data.set(
            trident_data::FOIL,
            DataValue::Bool(
                item.is_enchanted() || item.component("minecraft:enchantment_glint_override").and_then(|t| t.as_bool()).unwrap_or(false),
            ),
        );
    }

    fn owned_by(&self, uuid: &Uuid) -> bool {
        self.owner.as_ref() == Some(uuid)
    }

    /// vanilla `ThrownTrident.tick` before `super.tick()`: loyalty return to a living owner
    fn trident_pre_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some(t) = self.trident.as_mut() else { return true };
        if self.in_ground_time > 4 {
            t.dealt_damage = true;
        }
        let loyalty = Self::loyalty(e);
        let dealt = t.dealt_damage;
        if loyalty <= 0 || !(dealt || self.no_physics) {
            return true;
        }
        let Some(owner) = self.owner_info(ctx) else { return true };
        // isAcceptibleReturnOwner: alive, not a spectating player
        let acceptable = owner.living_alive && !owner.spectator;
        if !acceptable {
            if self.pickup == Pickup::Allowed {
                let stack = self.pickup_item.clone();
                spawn_at_location(ctx, e, stack, 0.1);
            }
            e.discard();
            return false;
        }
        let eye = owner.eye;
        if owner.player.is_none() && vec::length_sqr(vec::sub(e.pos, eye)).sqrt() < owner.width as f64 + 1.0 {
            e.discard();
            return false;
        }
        self.set_no_physics(e, true);
        let v = vec::sub(eye, e.pos);
        e.pos = Vec3::new(e.pos.x, e.pos.y + v.y * 0.015 * loyalty as f64, e.pos.z);
        let accel = 0.05 * loyalty as f64;
        e.delta = vec::add(vec::scale(e.delta, 0.95), vec::scale(vec::normalize(v), accel));
        if let Some(t) = self.trident.as_mut() {
            if t.return_ticks == 0 {
                crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:item.trident.return", 10.0, 1.0);
            }
            t.return_ticks += 1;
        }
        true
    }

    /// vanilla `AbstractArrow.findHitEntity` for tridents: the nearest entity on the segment
    /// (`ProjectileUtil.getEntityHitResult` with `computeMargin`), none once it dealt damage.
    fn find_hit_entity(&mut self, e: &EntityBase, ctx: &Ctx, from: Vec3, to: Vec3) -> Vec<(Target, i32, Vec3, Vec3)> {
        if self.trident.as_ref().is_some_and(|t| t.dealt_damage) {
            return Vec::new();
        }
        let area = e.bb().expand_towards(e.delta).inflate(1.0, 1.0, 1.0);
        let margin = crate::entity::types::projectile::compute_margin(e.tick_count) as f64;
        let owner = self.owner_info(ctx);
        let mut best: Option<(Target, i32, Vec3, Vec3)> = None;
        let mut nearest = f64::MAX;
        let mut cands: Vec<(Target, i32, Aabb, Vec3, Option<usize>)> = Vec::new();
        ctx.level.entities.query(&area, |h, o| {
            let b = &o.base;
            if b.id != e.id && b.removed.is_none() && b.is_alive_living() && o.logic.is_pickable(b) && b.bb().intersects(&area) {
                cands.push((Target::Entity(h), b.id, b.bb(), b.pos, None));
            }
            cands.len() < 1024
        });
        for i in ctx.level_players() {
            let p = &ctx.players[i];
            if !p.is_spectator() && p.health > 0.0 && p.bounding_box().intersects(&area) {
                cands.push((Target::Player(i), p.entity_id, p.bounding_box(), p.pos, Some(i)));
            }
        }
        for (t, id, bb, pos, player) in cands {
            if !self.can_hit(ctx, id, player, owner.as_ref()) {
                continue;
            }
            let b = bb.inflate(margin, margin, margin);
            if let Some(loc) = clip_box(b.min, b.max, from, to) {
                let d = vec::length_sqr(vec::sub(loc, from));
                if d < nearest {
                    nearest = d;
                    best = Some((t, id, loc, pos));
                }
            }
        }
        best.into_iter().collect()
    }

    /// vanilla `ThrownTrident.onHitEntity`
    fn trident_hit_entity(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: Target, _id: i32) {
        let owner = self.owner_info(ctx);
        let me = {
            let mut a = crate::combat::actor_of_entity(e);
            a.projectile = Some(ProjectileInfo { delta: e.delta, pierce_level: 0, is_arrow: true });
            a
        };
        // trident(this, owner == null ? this : owner)
        let causing = owner.as_ref().map(|o| o.actor.clone()).unwrap_or_else(|| me.clone());
        let src = DamageSource::indirect("minecraft:trident", me, Some(causing));
        let weapon = self.pickup_item.clone();
        let dmg = crate::combat::enchant::modify_damage(&weapon, 8.0);
        if let Some(t) = self.trident.as_mut() {
            t.dealt_damage = true;
        }
        let was_hurt = crate::combat::hurt(ctx, target, &src, dmg);
        if was_hurt {
            crate::combat::enchant::post_attack_effects(&weapon);
            let _ = crate::combat::enchant::modify_knockback(&weapon, 0.0);
        }
        // projectileReceivesSideEffectsOnHit: endermen only when hurt
        let enderman = matches!(target, Target::Entity(h) if ctx.level.entities.get(h).is_some_and(|o| o.base.kind == super::kind("minecraft:enderman")));
        if !enderman || was_hurt {
            crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:item.trident.hit", 1.0, 1.0);
            // deflect(REVERSE, entity, owner, false, (0.02, 0.2, 0.02))
            let rotation = 170.0 + self.random.next_float() * 20.0;
            e.delta = Vec3::new(e.delta.x * (-0.02 * 0.5), e.delta.y * (-0.2 * 0.5), e.delta.z * (-0.02 * 0.5));
            e.y_rot += rotation;
            e.needs_sync = true;
        }
    }

    pub fn is_in_ground(e: &EntityBase) -> bool {
        e.data.bool(data::IN_GROUND)
    }
    fn set_in_ground(e: &mut EntityBase, v: bool) {
        e.data.set(data::IN_GROUND, DataValue::Bool(v));
    }
    pub fn is_crit(e: &EntityBase) -> bool {
        e.data.byte(data::FLAGS) & 1 != 0
    }
    fn set_flag(e: &mut EntityBase, bit: i8, v: bool) {
        let f = e.data.byte(data::FLAGS);
        e.data.set(data::FLAGS, DataValue::Byte(if v { f | bit } else { f & !bit }));
    }
    pub fn set_crit(e: &mut EntityBase, v: bool) {
        Self::set_flag(e, 1, v);
    }
    pub fn pierce_level(e: &EntityBase) -> u8 {
        e.data.byte(data::PIERCE_LEVEL) as u8
    }
    pub fn set_pierce_level(e: &mut EntityBase, v: u8) {
        e.data.set(data::PIERCE_LEVEL, DataValue::Byte(v as i8));
    }
    /// vanilla setNoPhysics (flag 2 for the client)
    pub fn set_no_physics(&mut self, e: &mut EntityBase, v: bool) {
        self.no_physics = v;
        Self::set_flag(e, 2, v);
    }

    /// vanilla AbstractArrow.setOwner (players make arrows pickable)
    pub fn set_owner(&mut self, owner: Option<(Uuid, i32, bool)>) {
        self.owner = owner.map(|o| o.0);
        self.owner_id = owner.map(|o| o.1);
        if let Some((_, _, is_player)) = owner
            && is_player
            && self.pickup == Pickup::Disallowed
        {
            self.pickup = Pickup::Allowed;
        }
    }

    /// vanilla setBaseDamageFromMob(power): `power × 2 + triangle(difficulty × 0.11, 0.57425)`
    pub fn set_base_damage_from_mob(&mut self, power: f32, difficulty: i32) {
        self.base_damage = (power * 2.0) as f64 + triangle(&mut self.random, difficulty as f64 * 0.11, 0.57425);
    }

    /// vanilla Projectile.shoot (+ AbstractArrow: life = 0)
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
        self.life = 0;
    }

    /// vanilla getOwner (resolved by UUID in this level)
    fn owner_info(&mut self, ctx: &Ctx) -> Option<OwnerInfo> {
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
                living_alive: p.health > 0.0 && !p.removed,
                spectator: p.is_spectator(),
                eye: p.eye_pos(),
                width: 0.6,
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
            living_alive: o.base.is_alive_living(),
            spectator: false,
            eye: o.base.eye_pos(),
            width: o.base.dims()[0],
        })
    }

    /// vanilla Projectile.checkLeftOwner / isOutsideOwnerCollisionRange
    fn check_left_owner(&mut self, e: &EntityBase, ctx: &Ctx) {
        if self.left_owner || self.left_owner_checked {
            return;
        }
        self.left_owner = match self.owner_info(ctx) {
            Some(o) => {
                let area = e.bb().expand_towards(e.delta).inflate(1.0, 1.0, 1.0);
                // owner.getRootVehicle().getSelfAndPassengers() filtered by CAN_BE_PICKED (no
                // vehicles in mcrs: the owner alone)
                let pickable = match o.player {
                    Some(i) => !ctx.players[i].is_spectator(),
                    None => true,
                };
                !(pickable && area.intersects(&o.bb))
            }
            None => true,
        };
        self.left_owner_checked = true;
    }

    /// vanilla AbstractArrow.canHitEntity (+ Projectile.canHitEntity)
    fn can_hit(&self, ctx: &Ctx, id: i32, player: Option<usize>, owner: Option<&OwnerInfo>) -> bool {
        if let (Some(_), Some(o)) = (player, owner)
            && o.player.is_some()
            && !ctx.rule_bool("minecraft:pvp")
        {
            return false;
        }
        if let Some(o) = owner
            && !self.left_owner
            && o.actor.id == id
        {
            return false;
        }
        self.piercing_ignore.as_ref().is_none_or(|v| !v.contains(&id))
    }

    /// vanilla findHitEntities → ProjectileUtil.getManyEntityHitResult(level, this, from, to,
    /// bb.expandTowards(delta).inflate(1), canHitEntity, false, false)
    fn find_hit_entities(&mut self, e: &EntityBase, ctx: &Ctx, from: Vec3, to: Vec3) -> Vec<(Target, i32, Vec3, Vec3)> {
        let area = e.bb().expand_towards(e.delta).inflate(1.0, 1.0, 1.0);
        let margin = (0.3f32.min((e.tick_count - 2) as f32 / 20.0)).max(0.0) as f64;
        let owner = self.owner_info(ctx);
        let mut cands: Vec<(Target, i32, Aabb, Vec3, Option<usize>)> = Vec::new();
        ctx.level.entities.query(&area, |h, o| {
            let b = &o.base;
            // canBeHitByProjectile: isAlive && isPickable
            if b.id != e.id && b.removed.is_none() && b.is_alive_living() && o.logic.is_pickable(b) && b.bb().intersects(&area) {
                cands.push((Target::Entity(h), b.id, b.bb(), b.pos, None));
            }
            cands.len() < 1024
        });
        for i in ctx.level_players() {
            let p = &ctx.players[i];
            if !p.is_spectator() && p.health > 0.0 && p.bounding_box().intersects(&area) {
                cands.push((Target::Player(i), p.entity_id, p.bounding_box(), p.pos, Some(i)));
            }
        }
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
        let mut out = Vec::new();
        for (t, id, bb, pos, player) in cands {
            if !self.can_hit(ctx, id, player, owner.as_ref()) {
                continue;
            }
            if let Some(hit) = clip_box(bb.min, bb.max, from, to) {
                out.push((t, id, hit, pos));
            } else if margin > 0.0 {
                let infl = bb.inflate(margin, margin, margin);
                if let Some(outside) = clip_box(infl.min, infl.max, from, to) {
                    let mut towards = bb.center();
                    let bh = clip(&*ctx.level, outside, towards, ClipBlock::Collider, &cctx);
                    if !bh.miss {
                        towards = bh.location;
                    }
                    if clip_box(bb.min, bb.max, outside, towards).is_some() {
                        out.push((t, id, outside, pos));
                    }
                }
            }
        }
        out
    }

    fn arrow_actor(&self, e: &EntityBase) -> Actor {
        let mut a = crate::combat::actor_of_entity(e);
        a.projectile = Some(ProjectileInfo { delta: e.delta, pierce_level: Self::pierce_level(e), is_arrow: true });
        a
    }

    /// vanilla ProjectileDeflection.REVERSE
    fn deflect_reverse(&mut self, e: &mut EntityBase, owner_uuid: Option<Uuid>, power: f64) {
        let rotation = 170.0 + self.random.next_float() * 20.0;
        e.delta = Vec3::new(e.delta.x * (-power * 0.5), e.delta.y * (-power * 0.5), e.delta.z * (-power * 0.5));
        e.y_rot += rotation;
        e.needs_sync = true;
        // setOwner(newOwner) + onDeflection (nothing for arrows)
        self.owner = owner_uuid;
    }

    /// vanilla AbstractArrow.onHitEntity
    fn on_hit_entity(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: Target, id: i32) {
        if self.trident.is_some() {
            self.trident_hit_entity(e, ctx, target, id);
            return;
        }
        let pow = vec::length_sqr(e.delta).sqrt() as f32;
        let owner = self.owner_info(ctx);
        let me = self.arrow_actor(e);
        let causing = owner.as_ref().map(|o| o.actor.clone()).unwrap_or_else(|| me.clone());
        let src = DamageSource::indirect("minecraft:arrow", me, Some(causing));
        let mut arrow_damage = self.base_damage;
        if let Some(w) = &self.weapon {
            arrow_damage = crate::combat::enchant::modify_damage(w, arrow_damage as f32) as f64;
        }
        let mut damage = ceil_i((pow as f64 * arrow_damage).clamp(0.0, 2.147483647E9));
        let pierce = Self::pierce_level(e);
        if pierce > 0 {
            let ign = self.piercing_ignore.get_or_insert_with(Vec::new);
            self.pierced_and_killed.get_or_insert_with(Vec::new);
            if ign.len() < pierce as usize + 1 {
                ign.push(id);
            } else {
                e.discard();
                return;
            }
        }
        if Self::is_crit(e) {
            let inc = self.random.next_int_bound(damage / 2 + 2) as i64;
            damage = (inc + damage as i64).min(i32::MAX as i64) as i32;
        }
        if let Some(o) = &owner
            && o.living
        {
            // vanilla setLastHurtMob(entity)
            let gt = ctx.game_time() as i32;
            match o.target {
                Target::Player(i) => {
                    let st = &mut ctx.players[i].combat.living;
                    st.last_hurt_mob = Some(id);
                    st.last_hurt_mob_timestamp = gt;
                }
                Target::Entity(h) => {
                    if let Some(oe) = ctx.level.entities.get_mut(h)
                        && let Some(st) = oe.base.living.as_deref_mut()
                    {
                        st.last_hurt_mob = Some(id);
                        st.last_hurt_mob_timestamp = oe.base.tick_count;
                    }
                }
            }
        }
        let fire_before = match target {
            Target::Player(i) => ctx.players[i].combat.remaining_fire_ticks,
            Target::Entity(h) => ctx.level.entities.get(h).map(|o| o.base.remaining_fire_ticks).unwrap_or(0),
        };
        if e.remaining_fire_ticks > 0 {
            crate::combat::ignite_for_seconds(ctx, target, 5.0);
        }
        if crate::combat::hurt(ctx, target, &src, damage as f32) {
            let living = match target {
                Target::Player(_) => true,
                Target::Entity(h) => ctx.level.entities.get(h).is_some_and(|o| o.base.living.is_some()),
            };
            if living {
                if pierce == 0 {
                    match target {
                        Target::Entity(h) => {
                            if let Some(o) = ctx.level.entities.get_mut(h) {
                                let n = o.base.data.int(crate::entity::living::data::ARROW_COUNT);
                                o.base.data.set(crate::entity::living::data::ARROW_COUNT, DataValue::Int(n + 1));
                            }
                        }
                        Target::Player(i) => {
                            if let Some(p) = ctx.players.get_mut(i) {
                                p.combat.arrow_count += 1;
                            }
                        }
                    }
                }
                // doKnockback: punch (agent C's knockback effects) — 0 without it
                if let Some(w) = &self.weapon {
                    let _ = crate::combat::enchant::modify_knockback(w, 0.0);
                    crate::combat::enchant::post_attack_effects(w);
                }
                // doPostHurtEffects (Arrow): the added effects, source = owner or the arrow
                let source = owner.as_ref().map(|o| o.actor.id).unwrap_or(e.id);
                for eff in self.effects.clone() {
                    crate::combat::add_effect_to(ctx, target, eff, Some(source));
                }
                if self.pickup_item.get("minecraft:potion_contents").is_some() {
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| tracing::warn!("unimplemented: tipped arrow potion contents (item component effects / color)"));
                }
                if let (Target::Player(vi), Some(o)) = (target, &owner)
                    && let Some(oi) = o.player
                    && oi != vi
                    && !e.data.bool(crate::entity::data::base::SILENT)
                {
                    // ClientboundGameEventPacket.PLAY_ARROW_HIT_SOUND
                    ctx.players[oi].send(&mc_protocol::packets::play::GameEvent { event: 6, param: 0.0 });
                }
                let alive = match target {
                    Target::Player(i) => ctx.players.get(i).is_some_and(|p| p.health > 0.0),
                    Target::Entity(h) => ctx.level.entities.get(h).is_some_and(|o| o.base.is_alive_living()),
                };
                if !alive && let Some(v) = self.pierced_and_killed.as_mut() {
                    v.push(id);
                }
            }
            let pitch = 1.2 / (self.random.next_float() * 0.2 + 0.9);
            let sound = self.sound_event.clone();
            crate::entity::living::tick::play_entity_sound(e, ctx, &sound, 1.0, pitch);
            if pierce == 0 {
                e.discard();
            }
            return;
        }
        // the hurt failed: restore the target's fire, bounce back (projectileReceivesSideEffectsOnHit)
        match target {
            Target::Player(i) => ctx.players[i].combat.remaining_fire_ticks = fire_before,
            Target::Entity(h) => {
                if let Some(o) = ctx.level.entities.get_mut(h) {
                    o.base.remaining_fire_ticks = fire_before;
                }
            }
        }
        let ou = self.owner;
        self.deflect_reverse(e, ou, 0.2);
        if vec::length_sqr(e.delta) < 1.0E-7 {
            if self.pickup == Pickup::Allowed {
                let stack = self.pickup_item.clone();
                spawn_at_location(ctx, e, stack, 0.1);
            }
            e.discard();
        }
    }

    /// vanilla AbstractArrow.onHitBlock
    fn on_hit_block(&mut self, e: &mut EntityBase, ctx: &mut Ctx, hit: &BlockHit) {
        let state = ctx.block_state(hit.pos);
        self.last_state = Some(state);
        // Projectile.onHitBlock → state.onProjectileHit (block reactions are agent B's): target
        // blocks; the others are logged
        if state.block() == crate::block::block("minecraft:target") {
            crate::redstone::misc::target_hit(ctx, hit.pos, hit.direction.to_direction(), hit.location, true);
        } else {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::info!(
                    "unimplemented: block onProjectileHit reactions other than target blocks (TNT by fire arrows, bells, chorus flowers, …)"
                )
            });
        }
        let m = e.delta;
        let off = Vec3::new(signum(m.x) * 0.05000000074505806, signum(m.y) * 0.05000000074505806, signum(m.z) * 0.05000000074505806);
        e.pos = Vec3::new(e.pos.x - off.x, e.pos.y - off.y, e.pos.z - off.z);
        e.delta = Vec3::ZERO;
        let pitch = 1.2 / (self.random.next_float() * 0.2 + 0.9);
        let sound = self.sound_event.clone();
        crate::entity::living::tick::play_entity_sound(e, ctx, &sound, 1.0, pitch);
        Self::set_in_ground(e, true);
        self.shake_time = 7;
        Self::set_crit(e, false);
        Self::set_pierce_level(e, 0);
        self.sound_event = HIT_SOUND.into();
        if let Some(v) = self.pierced_and_killed.as_mut() {
            v.clear();
        }
        if let Some(v) = self.piercing_ignore.as_mut() {
            v.clear();
        }
    }

    /// vanilla stepMoveAndHit
    fn step_move_and_hit(&mut self, e: &mut EntityBase, ctx: &mut Ctx, block_hit: BlockHit) {
        let mut guard = 0;
        while e.removed.is_none() && guard < 64 {
            guard += 1;
            let initial = e.pos;
            let mut hits = if self.trident.is_some() {
                self.find_hit_entity(e, ctx, initial, block_hit.location)
            } else {
                self.find_hit_entities(e, ctx, initial, block_hit.location)
            };
            // stable sort by the distance to the entities' positions
            hits.sort_by(|a, b| {
                let da = vec::length_sqr(vec::sub(a.3, initial));
                let db = vec::length_sqr(vec::sub(b.3, initial));
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            });
            let next = hits.first().map(|h| h.2).unwrap_or(block_hit.location);
            e.pos = next;
            crate::entity::living::travel::check_inside_blocks(e, self, ctx, initial, next);
            if hits.is_empty() {
                if e.removed.is_none() && !block_hit.miss {
                    // hitTargetOrDeflectSelf(block): air hits are ignored
                    if !ctx.block_state(block_hit.pos).is_air() {
                        self.on_hit_block(e, ctx, &block_hit);
                    }
                    e.needs_sync = true;
                }
                return;
            }
            if e.removed.is_some() || self.no_physics {
                continue;
            }
            let mut deflected = false;
            for (t, id, _, _) in hits {
                // Entity.deflection: #deflects_projectiles (breezes) → REVERSE
                let deflects = match t {
                    Target::Entity(h) => ctx
                        .level
                        .entities
                        .get(h)
                        .is_some_and(|o| crate::entity::living::entity_has_tag(o.base.kind, "minecraft:deflects_projectiles")),
                    Target::Player(_) => false,
                };
                if deflects {
                    if self.last_deflected_by != Some(id) {
                        let ou = self.owner;
                        self.deflect_reverse(e, ou, 1.0);
                        self.last_deflected_by = Some(id);
                    }
                    deflected = true;
                    break;
                }
                self.on_hit_entity(e, ctx, t, id);
                if e.removed.is_some() {
                    break;
                }
            }
            e.needs_sync = true;
            if Self::pierce_level(e) == 0 || deflected {
                return;
            }
        }
    }

    /// vanilla shouldFall: in ground and no collision in a 0.06 box around the position
    fn should_fall(e: &EntityBase, ctx: &Ctx) -> bool {
        let p = e.pos;
        Self::is_in_ground(e) && motion::no_collision(e, ctx, &Aabb::new(p.x, p.y, p.z, p.x, p.y, p.z).inflate(0.06, 0.06, 0.06))
    }

    /// vanilla startFalling
    fn start_falling(&mut self, e: &mut EntityBase) {
        Self::set_in_ground(e, false);
        let d = e.delta;
        let a = self.random.next_float() * 0.2;
        let b = self.random.next_float() * 0.2;
        let c = self.random.next_float() * 0.2;
        e.delta = Vec3::new(d.x * a as f64, d.y * b as f64, d.z * c as f64);
        self.life = 0;
    }

    /// The arrow's item when it is picked up.
    fn try_pickup(&self, ctx: &mut Ctx, player: usize) -> bool {
        let base = self.try_pickup_base(ctx, player);
        if base || self.trident.is_none() {
            return base;
        }
        // ThrownTrident.tryPickup: a returning trident goes to its owner's inventory
        let uuid = ctx.players[player].profile.id;
        if self.no_physics && self.owned_by(&uuid) {
            let mut s = self.pickup_item.clone();
            return crate::menu::inventory::add(&mut ctx.players[player], &mut s);
        }
        false
    }

    fn try_pickup_base(&self, ctx: &mut Ctx, player: usize) -> bool {
        match self.pickup {
            Pickup::Disallowed => false,
            Pickup::Allowed => {
                let mut s = self.pickup_item.clone();
                crate::menu::inventory::add(&mut ctx.players[player], &mut s)
            }
            Pickup::CreativeOnly => ctx.players[player].abilities.instabuild,
        }
    }
}

/// vanilla Entity.spawnAtLocation(level, stack, yOffset)
fn spawn_at_location(ctx: &mut Ctx, e: &EntityBase, stack: ItemStack, y_offset: f32) {
    crate::entity::living::hurt::spawn_at_location(ctx, e, stack, y_offset);
}

/// A new arrow at the shooter's eye height − 0.1 (vanilla `new Arrow(level, owner, pickup,
/// weapon)`), owned by the shooter.
pub fn new_from_shooter(
    ctx: &mut Ctx,
    pos: Vec3,
    eye_y: f64,
    owner: (Uuid, i32, bool),
    pickup: ItemStack,
    weapon: Option<ItemStack>,
) -> Entity {
    let seed: i64 = rand::random();
    let mut logic = ArrowEntity::new(seed);
    if !pickup.is_empty() {
        logic.pickup_item = pickup.copy_with_count(1);
    }
    logic.weapon = weapon.filter(|w| !w.is_empty());
    logic.set_owner(Some(owner));
    if logic.pickup_item.get("minecraft:intangible_projectile").is_some() {
        logic.pickup = Pickup::CreativeOnly;
    }
    let id = ctx.ids.allocate();
    let p = Vec3::new(pos.x, eye_y - 0.10000000149011612, pos.z);
    Entity::new(super::kind("minecraft:arrow"), id, p, Box::new(logic))
}

impl EntityLogic for ArrowEntity {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(data::FLAGS, DataValue::Byte(0));
        d.define(data::PIERCE_LEVEL, DataValue::Byte(0));
        d.define(data::IN_GROUND, DataValue::Bool(false));
        if self.trident.is_some() {
            d.define(trident_data::LOYALTY, DataValue::Byte(0));
            d.define(trident_data::FOIL, DataValue::Bool(false));
        } else {
            d.define(data::EFFECT_COLOR, DataValue::Int(-1));
        }
    }
    fn default_gravity(&self) -> f64 {
        0.05
    }
    fn air_drag(&self) -> f32 {
        0.99
    }
    fn spawn_data(&self, _e: &EntityBase) -> i32 {
        self.owner_id.unwrap_or(0)
    }
    fn is_attackable(&self) -> bool {
        false
    }
    fn is_pushed_by_fluid(&self, e: &EntityBase) -> bool {
        !Self::is_in_ground(e)
    }
    /// vanilla Projectile.hurtServer: never damaged (velocity resync unless invulnerable)
    fn hurt(&mut self, e: &mut EntityBase, _ctx: &mut Ctx, source: &DamageSource, _amount: f32) -> bool {
        if !crate::entity::living::hurt::is_invulnerable_to_base(e, source) {
            e.sync_velocity = true;
        }
        false
    }
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {
        // ThrownTrident.playerTouch: only its owner (or anyone when ownerless)
        if self.trident.is_some() && !(self.owner.is_none() || self.owned_by(&ctx.players[player].profile.id)) {
            return;
        }
        if (Self::is_in_ground(e) || self.no_physics) && self.shake_time <= 0 && self.try_pickup(ctx, player) {
            let pid = ctx.players[player].entity_id;
            e.tracked.broadcast(&mc_protocol::packets::play::TakeItemEntity { item_id: e.id, player_id: pid, amount: 1 });
            e.discard();
        }
    }
    /// vanilla AbstractArrow.tick (+ Projectile.tick + Entity.tick)
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if !self.trident_pre_tick(e, ctx) {
            return;
        }
        let physics = !self.no_physics;
        let movement = e.delta;
        let bp = e.block_position();
        let bs = ctx.block_state(bp);
        if !bs.is_air() && physics {
            let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
            let shape = crate::block::collision_shape(bs, bp, &cctx);
            if !shape.is_empty() && shape.cells_world().any(|b| contains(&b, e.pos)) {
                e.delta = Vec3::ZERO;
                Self::set_in_ground(e, true);
            }
        }
        if self.shake_time > 0 {
            self.shake_time -= 1;
        }
        if self.was_touching_water || crate::entity::living::travel::is_in_rain(e, ctx) {
            // clearFire
            e.remaining_fire_ticks = e.remaining_fire_ticks.min(0);
        }
        if Self::is_in_ground(e) && physics {
            if self.last_state != Some(bs) && Self::should_fall(e, ctx) {
                self.start_falling(e);
            } else {
                // tickDespawn (ThrownTrident: never for a pickable loyal trident)
                if !(self.trident.is_some() && self.pickup == Pickup::Allowed && Self::loyalty(e) > 0) {
                    self.life += 1;
                    if self.life >= 1200 {
                        e.discard();
                    }
                }
            }
            self.in_ground_time += 1;
            if e.removed.is_none() {
                let p = e.pos;
                crate::entity::living::travel::check_inside_blocks(e, self, ctx, e.old_pos, p);
            }
            let on_fire = e.remaining_fire_ticks > 0;
            crate::entity::set_shared_flag(e, 0, on_fire);
            return;
        }
        self.in_ground_time = 0;
        let original = e.pos;
        if self.was_touching_water {
            // getWaterInertia: 0.6 (ThrownTrident 0.99)
            let inertia = if self.trident.is_some() { 0.99f32 } else { 0.6f32 };
            e.delta = vec::scale(e.delta, inertia as f64);
        }
        let y_rot = (crate::physics::mth_atan2(movement.x, movement.z) * 57.2957763671875) as f32;
        let y_rot = if physics { y_rot } else { (crate::physics::mth_atan2(-movement.x, -movement.z) * 57.2957763671875) as f32 };
        let hd = (movement.x * movement.x + movement.z * movement.z).sqrt();
        let x_rot = (crate::physics::mth_atan2(movement.y, hd) * 57.2957763671875) as f32;
        e.x_rot = lerp_rotation(e.x_rot, x_rot);
        e.y_rot = lerp_rotation(e.y_rot, y_rot);
        self.check_left_owner(e, ctx);
        let to = vec::add(original, movement);
        if physics {
            let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
            let hit = clip(&*ctx.level, original, to, ClipBlock::Collider, &cctx);
            self.step_move_and_hit(e, ctx, hit);
        } else {
            e.pos = to;
            crate::entity::living::travel::check_inside_blocks(e, self, ctx, original, to);
        }
        if !self.was_touching_water {
            e.delta = vec::scale(e.delta, 0.9900000095367432);
        }
        if physics && !Self::is_in_ground(e) {
            apply_gravity(e, 0.05);
        }
        // Projectile.tick → Entity.tick → baseTick
        self.has_been_shot = true;
        self.check_left_owner(e, ctx);
        base_tick(e, ctx);
        self.was_touching_water = motion::fluid_height(e, ctx, true) > 0.0;
        self.left_owner_checked = false;
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        if let Some(u) = &self.owner {
            out.insert("Owner".into(), crate::entity::persist::uuid_tag(u));
        }
        if self.left_owner {
            out.insert("LeftOwner".into(), Tag::Byte(1));
        }
        out.insert("HasBeenShot".into(), Tag::Byte(self.has_been_shot as i8));
        out.insert("life".into(), Tag::Short(self.life as i16));
        if let Some(s) = self.last_state {
            out.insert("inBlockState".into(), crate::entity::persist::block_state_tag(s));
        }
        out.insert("shake".into(), Tag::Byte(self.shake_time as i8));
        out.insert("inGround".into(), Tag::Byte(Self::is_in_ground(e) as i8));
        out.insert("pickup".into(), Tag::Byte(self.pickup as i8));
        out.insert("damage".into(), Tag::Double(self.base_damage));
        out.insert("crit".into(), Tag::Byte(Self::is_crit(e) as i8));
        out.insert("PierceLevel".into(), Tag::Byte(Self::pierce_level(e) as i8));
        out.insert("SoundEvent".into(), Tag::String(self.sound_event.clone()));
        if let Some(it) = self.pickup_item.to_nbt() {
            out.insert("item".into(), Tag::Compound(it));
        }
        if let Some(w) = self.weapon.as_ref().and_then(|w| w.to_nbt()) {
            out.insert("weapon".into(), Tag::Compound(w));
        }
        if let Some(t) = &self.trident {
            out.insert("DealtDamage".into(), Tag::Byte(t.dealt_damage as i8));
        }
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        self.owner = nbt.get("Owner").and_then(crate::entity::persist::uuid_from_tag);
        self.left_owner = nbt.get("LeftOwner").and_then(|v| v.as_bool()).unwrap_or(false);
        self.has_been_shot = nbt.get("HasBeenShot").and_then(|v| v.as_bool()).unwrap_or(false);
        self.life = nbt.get("life").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
        self.last_state = nbt.get("inBlockState").and_then(crate::entity::persist::block_state_from_tag);
        self.shake_time = nbt.get("shake").and_then(|v| v.as_i32()).unwrap_or(0) & 255;
        Self::set_in_ground(e, nbt.get("inGround").and_then(|v| v.as_bool()).unwrap_or(false));
        self.base_damage = match nbt.get("damage") {
            Some(Tag::Double(d)) => *d,
            _ => 2.0,
        };
        self.pickup = Pickup::from_byte(nbt.get("pickup").and_then(|v| v.as_i32()).unwrap_or(0));
        Self::set_crit(e, nbt.get("crit").and_then(|v| v.as_bool()).unwrap_or(false));
        Self::set_pierce_level(e, nbt.get("PierceLevel").and_then(|v| v.as_i32()).unwrap_or(0) as u8);
        self.sound_event = match nbt.get("SoundEvent") {
            Some(Tag::String(s)) if mc_data::registries::SOUND_EVENT.id_of(&mc_registry::qualified(s)).is_some() => {
                mc_registry::qualified(s)
            }
            _ => HIT_SOUND.into(),
        };
        let item = nbt.get("item").and_then(|v| v.as_compound()).and_then(ItemStack::from_nbt).unwrap_or(ItemStack::EMPTY);
        if !item.is_empty() {
            self.pickup_item = item;
        }
        self.weapon = nbt.get("weapon").and_then(|v| v.as_compound()).and_then(ItemStack::from_nbt);
        if let Some(t) = self.trident.as_mut() {
            t.dealt_damage = nbt.get("DealtDamage").and_then(|v| v.as_bool()).unwrap_or(false);
            let item = self.pickup_item.clone();
            e.data.set(trident_data::LOYALTY, DataValue::Byte(Self::loyalty_from_item(&item)));
        }
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        if self.trident.is_some() {
            return &[
                "Owner",
                "LeftOwner",
                "HasBeenShot",
                "life",
                "inBlockState",
                "shake",
                "inGround",
                "pickup",
                "damage",
                "crit",
                "PierceLevel",
                "SoundEvent",
                "item",
                "weapon",
                "DealtDamage",
            ];
        }
        &[
            "Owner",
            "LeftOwner",
            "HasBeenShot",
            "life",
            "inBlockState",
            "shake",
            "inGround",
            "pickup",
            "damage",
            "crit",
            "PierceLevel",
            "SoundEvent",
            "item",
            "weapon",
        ]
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
    fn java_helpers() {
        assert_eq!(ceil_i(2.0), 2);
        assert_eq!(ceil_i(2.0000001), 3);
        assert_eq!(ceil_i(-0.5), 0);
        assert_eq!(signum(0.0), 0.0);
        assert_eq!(signum(-3.0), -1.0);
        // vanilla lerpRotation(170, -170): rotO wraps to -190, then lerp(0.2) → -186
        assert_eq!(lerp_rotation(170.0, -170.0), -186.0);
    }

    #[test]
    fn shoot_sets_rotation_and_speed() {
        let mut a = ArrowEntity::new(1);
        let mut e = EntityBase::new(super::super::kind("minecraft:arrow"), 1, Uuid::nil(), Vec3::ZERO);
        a.shoot(&mut e, 0.0, 0.0, 1.0, 1.6, 0.0);
        // the speed is the float 1.6f widened
        assert!((vec::length_sqr(e.delta).sqrt() - 1.6f32 as f64).abs() < 1e-12);
        assert_eq!(e.y_rot, 0.0);
        assert_eq!(e.x_rot, 0.0);
    }
}
