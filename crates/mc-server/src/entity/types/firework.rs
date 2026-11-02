//! vanilla `FireworkRocketEntity`: launched rockets (lifetime from `flight_duration`, upward
//! acceleration ×1.15 horizontally + 0.04 up), rockets shot at an angle (crossbows, dispensers:
//! straight flight), rockets attached to a gliding entity (elytra boosting: the boost itself is
//! simulated by the gliding client for players), the explosion (entity event 17, damage 5 + 2 per
//! explosion to the attached entity and to living entities within 5 blocks in line of sight),
//! NBT (`Life`, `LifeTime`, `FireworksItem`, `ShotAtAngle`).
//!
//! OWNERSHIP: gameplay (entities).

use std::any::Any;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use uuid::Uuid;

use super::projectile::{Hit, ProjectileCore, lerp_rotation, triangle};
use crate::combat::Target;
use crate::entity::damage::{DamageSource, ProjectileInfo};
use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData};
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;
use crate::physics::raycast::{ClipBlock, clip};
use crate::physics::vec;

pub const DATA_ITEM: u8 = FIRST_SUBCLASS;
pub const DATA_ATTACHED: u8 = FIRST_SUBCLASS + 1;
pub const DATA_SHOT_AT_ANGLE: u8 = FIRST_SUBCLASS + 2;

pub struct FireworkRocket {
    pub core: ProjectileCore,
    pub life: i32,
    pub lifetime: i32,
}

/// The `fireworks` component: (flight duration, number of explosions).
pub fn fireworks_of(s: &ItemStack) -> (i32, usize) {
    match s.component("minecraft:fireworks").as_deref().and_then(|t| t.as_compound().cloned()) {
        Some(c) => {
            let flight = c.get("flight_duration").and_then(|v| v.as_i32()).unwrap_or(0);
            let n = c.get("explosions").and_then(|v| v.as_list()).map(|l| l.len()).unwrap_or(0);
            (flight, n)
        }
        None => (0, 0),
    }
}

impl FireworkRocket {
    pub fn new(seed: i64) -> FireworkRocket {
        FireworkRocket { core: ProjectileCore::new(seed), life: 0, lifetime: 0 }
    }
    pub fn item(e: &EntityBase) -> ItemStack {
        match e.data.get(DATA_ITEM) {
            Some(DataValue::Item(s)) => s.clone(),
            _ => ItemStack::EMPTY,
        }
    }
    fn attached(e: &EntityBase) -> Option<i32> {
        match e.data.get(DATA_ATTACHED) {
            Some(DataValue::OptUnsignedInt(v)) => v.map(|v| v as i32),
            _ => None,
        }
    }
    pub fn is_shot_at_angle(e: &EntityBase) -> bool {
        e.data.bool(DATA_SHOT_AT_ANGLE)
    }

    /// vanilla `explode`
    fn explode(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        crate::combat::packets::broadcast_entity_event(e, 17);
        ctx.game_event("minecraft:explode", e.block_position(), None);
        self.deal_explosion_damage(e, ctx);
        e.discard();
    }

    /// vanilla `dealExplosionDamage`
    fn deal_explosion_damage(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let (_, n) = fireworks_of(&Self::item(e));
        if n == 0 {
            return;
        }
        let amount = 5.0f32 + (n as f32 * 2.0);
        let owner = self.core.owner_info(ctx).map(|o| o.actor);
        let attached_id = Self::attached(e);
        let attached = attached_id.and_then(|id| crate::combat::target_of_id(ctx, id));
        let source_for = |victim: Vec3, e: &EntityBase| {
            let mut me = crate::combat::actor_of_entity(e);
            // calculateHorizontalHurtKnockbackDirection: victim − rocket
            me.projectile = Some(ProjectileInfo { delta: vec::sub(victim, e.pos), pierce_level: 0, is_arrow: false });
            DamageSource::indirect("minecraft:fireworks", me, owner.clone())
        };
        if let Some(t) = attached
            && let Some(p) = crate::combat::target_pos(ctx, t)
        {
            let src = source_for(p, e);
            crate::combat::hurt(ctx, t, &src, amount);
        }
        let here = e.pos;
        let area = e.bb().inflate(5.0, 5.0, 5.0);
        for v in super::thrown::living_in_box(ctx, &area) {
            if Some(v.id) == attached_id || vec::distance_to_sqr(here, v.pos) > 25.0 {
                continue;
            }
            let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
            let height = v.bb.max[1] - v.bb.min[1];
            let can_see = (0..2).any(|step| {
                let to = Vec3::new(v.pos.x, v.pos.y + height * (0.5 * step as f64), v.pos.z);
                clip(&*ctx.level, here, to, ClipBlock::Collider, &cctx).miss
            });
            if can_see {
                let dist = vec::distance_to_sqr(here, v.pos).sqrt() as f32;
                let damage = amount * (((5.0 - dist as f64) / 5.0).sqrt() as f32);
                let src = source_for(v.pos, e);
                crate::combat::hurt(ctx, v.target, &src, damage);
            }
        }
    }

    fn on_hit(&mut self, e: &mut EntityBase, ctx: &mut Ctx, hit: Hit) {
        match hit {
            Hit::Entity { .. } => {
                // onHitEntity → explode (then Projectile.onHit's game event)
                self.explode(e, ctx);
                ctx.game_event("minecraft:projectile_land", e.block_position(), None);
            }
            Hit::Block(b) => {
                // entityInside of the hit block is not applied for rockets (no effect in vanilla's
                // blocks except bubble columns / portals on contact)
                if fireworks_of(&Self::item(e)).1 > 0 {
                    self.explode(e, ctx);
                }
                super::thrown::projectile_hit_block(ctx, &b, false);
                ctx.game_event("minecraft:projectile_land", b.pos, None);
            }
            Hit::Miss => {}
        }
    }
}

/// vanilla `new FireworkRocketEntity(level, x, y, z, stack)` (+ owner / shot-at-angle variants)
pub fn new_rocket(ctx: &mut Ctx, pos: Vec3, stack: &ItemStack, owner: Option<(Uuid, i32)>, shot_at_angle: bool) -> Entity {
    let seed: i64 = rand::random();
    let mut logic = FireworkRocket::new(seed);
    logic.core.set_owner(owner);
    let id = ctx.ids.allocate();
    let mut e = Entity::new(super::kind("minecraft:firework_rocket"), id, pos, Box::new(FireworkRocket::new(0)));
    e.base.data.set(DATA_ITEM, DataValue::Item(stack.copy_with_count(stack.count.max(1))));
    let (flight, _) = fireworks_of(stack);
    let flight_count = 1 + flight;
    let r = &mut logic.core.random;
    let dx = triangle(r, 0.0, 0.002297);
    let dz = triangle(r, 0.0, 0.002297);
    e.base.delta = Vec3::new(dx, 0.05, dz);
    logic.lifetime = 10 * flight_count + r.next_int_bound(6) + r.next_int_bound(7);
    e.base.data.set(DATA_SHOT_AT_ANGLE, DataValue::Bool(shot_at_angle));
    e.logic = Box::new(logic);
    e
}

/// vanilla `new FireworkRocketEntity(level, stack, stuckTo)` for a gliding player.
pub fn new_attached_to_player(ctx: &mut Ctx, i: usize, stack: &ItemStack) -> Entity {
    let p = &ctx.players[i];
    let (pos, owner) = (p.pos, (p.profile.id, p.entity_id));
    let mut e = new_rocket(ctx, pos, stack, Some(owner), false);
    e.base.data.set(DATA_ATTACHED, DataValue::OptUnsignedInt(Some(owner.1 as u32)));
    e
}

impl EntityLogic for FireworkRocket {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(DATA_ITEM, DataValue::Item(ItemStack::of("minecraft:firework_rocket", 1).unwrap_or(ItemStack::EMPTY)));
        d.define(DATA_ATTACHED, DataValue::OptUnsignedInt(None));
        d.define(DATA_SHOT_AT_ANGLE, DataValue::Bool(false));
    }
    fn default_gravity(&self) -> f64 {
        0.0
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
    /// vanilla `FireworkRocketEntity.tick`
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // super.tick(): Projectile.tick (owner checks, baseTick)
        self.core.projectile_tick(e, ctx, true);
        if e.removed.is_some() {
            return;
        }
        let hit;
        if let Some(id) = Self::attached(e) {
            match crate::combat::target_of_id(ctx, id) {
                Some(Target::Player(i)) => {
                    let p = &ctx.players[i];
                    // getHandHoldingItemAngle(FIREWORK_ROCKET) while gliding (the boost is the
                    // gliding client's own simulation)
                    let hand = if p.combat.fall_flying {
                        let main = p.inventory[p.selected_storage_slot()].is("minecraft:firework_rocket");
                        let right = p.info.main_hand == 1;
                        let arm_right = if main { right } else { !right };
                        let yr = p.y_rot + if arm_right { 80.0 } else { -80.0 };
                        let v = view_vector(0.0, yr);
                        vec::scale(v, 0.5)
                    } else {
                        Vec3::ZERO
                    };
                    e.pos = vec::add(p.pos, hand);
                    e.delta = p.combat.known_movement;
                }
                Some(Target::Entity(h)) => {
                    if let Some(o) = ctx.level.entities.get(h) {
                        e.pos = o.base.pos;
                        e.delta = o.base.delta;
                    }
                }
                None => {}
            }
            hit = self.core.hit_on_move_vector(e, ctx, ClipBlock::Collider);
        } else {
            if !Self::is_shot_at_angle(e) {
                let h = if e.horizontal_collision { 1.0 } else { 1.15 };
                e.delta = Vec3::new(e.delta.x * h, e.delta.y + 0.04, e.delta.z * h);
            }
            let movement = e.delta;
            hit = self.core.hit_on_move_vector(e, ctx, ClipBlock::Collider);
            crate::entity::motion::move_self(e, self, ctx, movement, 0.0);
            crate::entity::living::travel::apply_effects_from_blocks(e, self, ctx);
            e.delta = movement;
        }
        if !e.no_physics
            && e.removed.is_none()
            && !hit.is_miss()
            && let Some(h) = self.core.deflect_or_hit(e, ctx, hit)
        {
            self.on_hit(e, ctx, h);
            e.needs_sync = true;
        }
        // updateRotation
        let m = e.delta;
        let sd = (m.x * m.x + m.z * m.z).sqrt();
        e.x_rot = lerp_rotation(e.x_rot, (crate::physics::mth_atan2(m.y, sd) * 57.2957763671875) as f32);
        e.y_rot = lerp_rotation(e.y_rot, (crate::physics::mth_atan2(m.x, m.z) * 57.2957763671875) as f32);
        if self.life == 0 && !e.data.bool(crate::entity::data::base::SILENT) {
            ctx.play_sound(None, e.pos, "minecraft:entity.firework_rocket.launch", sound_source::AMBIENT, 3.0, 1.0);
        }
        self.life += 1;
        if self.life > self.lifetime && e.removed.is_none() {
            self.explode(e, ctx);
        }
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        self.core.save(out);
        out.insert("Life".into(), Tag::Int(self.life));
        out.insert("LifeTime".into(), Tag::Int(self.lifetime));
        if let Some(it) = Self::item(e).to_nbt() {
            out.insert("FireworksItem".into(), Tag::Compound(it));
        }
        out.insert("ShotAtAngle".into(), Tag::Byte(Self::is_shot_at_angle(e) as i8));
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        self.core.load(nbt);
        self.life = nbt.get("Life").and_then(|v| v.as_i32()).unwrap_or(0);
        self.lifetime = nbt.get("LifeTime").and_then(|v| v.as_i32()).unwrap_or(0);
        let item = nbt.get("FireworksItem").and_then(|v| v.as_compound()).and_then(ItemStack::from_nbt).filter(|s| !s.is_empty());
        e.data.set(
            DATA_ITEM,
            DataValue::Item(item.unwrap_or_else(|| ItemStack::of("minecraft:firework_rocket", 1).unwrap_or(ItemStack::EMPTY))),
        );
        e.data.set(DATA_SHOT_AT_ANGLE, DataValue::Bool(nbt.get("ShotAtAngle").and_then(|v| v.as_bool()).unwrap_or(false)));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Owner", "LeftOwner", "HasBeenShot", "can_break", "Life", "LifeTime", "FireworksItem", "ShotAtAngle"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// vanilla `Entity.calculateViewVector(xRot, yRot)` (lookup-table trigonometry)
pub fn view_vector(x_rot: f32, y_rot: f32) -> Vec3 {
    let rx = x_rot * 0.017453292;
    let ry = -y_rot * 0.017453292;
    let ycos = crate::physics::mth_cos(ry as f64);
    let ysin = crate::physics::mth_sin(ry as f64);
    let xcos = crate::physics::mth_cos(rx as f64);
    let xsin = crate::physics::mth_sin(rx as f64);
    Vec3::new((ysin * xcos) as f64, (-xsin) as f64, (ycos * xcos) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fireworks_component_and_nbt() {
        let mut s = ItemStack::of("minecraft:firework_rocket", 1).unwrap();
        let mut c = Compound::new();
        c.insert("flight_duration".into(), Tag::Byte(2));
        s.set("minecraft:fireworks", Tag::Compound(c));
        assert_eq!(fireworks_of(&s), (2, 0));
        let mut f = FireworkRocket::new(1);
        let mut e = EntityBase::new(super::super::kind("minecraft:firework_rocket"), 1, Uuid::nil(), Vec3::ZERO);
        f.define_data(&mut e.data);
        f.lifetime = 33;
        let mut out = Compound::new();
        f.save(&e, &mut out);
        let mut g = FireworkRocket::new(2);
        g.load(&mut e, &out);
        assert_eq!(g.lifetime, 33);
    }
}
