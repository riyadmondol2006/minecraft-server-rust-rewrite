//! vanilla `AreaEffectCloud`: lingering potion clouds (and creeper effect clouds, dragon's
//! breath once the dragon exists). Radius / waiting synched data, the `entity_effect` colour
//! particle, waiting time, radius per tick / on use, duration on use, the 5-tick application
//! cycle with per-victim reapplication delays (instantaneous effects at half strength), NBT.
//!
//! Not modelled (explicit): `custom_particle` values are kept in NBT verbatim but the client sees
//! the potion-colour particle.
//!
//! OWNERSHIP: gameplay (entities).

use std::any::Any;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use uuid::Uuid;

use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::effects::EffectInstance;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::item::potion::PotionContents;

pub const DATA_RADIUS: u8 = FIRST_SUBCLASS;
pub const DATA_WAITING: u8 = FIRST_SUBCLASS + 1;
pub const DATA_PARTICLE: u8 = FIRST_SUBCLASS + 2;

/// `EntityDataSerializers.PARTICLE` id
const PARTICLE_SERIALIZER: i32 = 16;

pub struct AreaEffectCloud {
    pub potion: PotionContents,
    pub potion_duration_scale: f32,
    /// vanilla `victims` (entity id → tick of the next application)
    victims: Vec<(i32, i32)>,
    pub duration: i32,
    pub wait_time: i32,
    pub reapplication_delay: i32,
    pub duration_on_use: i32,
    pub radius_on_use: f32,
    pub radius_per_tick: f32,
    pub owner: Option<Uuid>,
    custom_particle: Option<Tag>,
}

impl Default for AreaEffectCloud {
    fn default() -> Self {
        AreaEffectCloud {
            potion: PotionContents::default(),
            potion_duration_scale: 1.0,
            victims: Vec::new(),
            duration: -1,
            wait_time: 20,
            reapplication_delay: 20,
            duration_on_use: 0,
            radius_on_use: 0.0,
            radius_per_tick: 0.0,
            owner: None,
            custom_particle: None,
        }
    }
}

/// `ColorParticleOption(entity_effect, color)` encoded with `ParticleTypes.STREAM_CODEC`.
fn color_particle(color: i32) -> DataValue {
    let id = mc_data::registries::PARTICLE_TYPE.id_of("minecraft:entity_effect").unwrap_or(0) as i32;
    let mut w = Vec::new();
    mc_protocol::codec::WriteExt::put_varint(&mut w, id);
    w.extend_from_slice(&color.to_be_bytes());
    DataValue::Raw(PARTICLE_SERIALIZER, w)
}

impl AreaEffectCloud {
    pub fn radius(e: &EntityBase) -> f32 {
        match e.data.get(DATA_RADIUS) {
            Some(DataValue::Float(f)) => *f,
            _ => 3.0,
        }
    }
    /// vanilla `setRadius` (clamped to 0..32, dimensions follow)
    pub fn set_radius(e: &mut EntityBase, r: f32) {
        let r = r.clamp(0.0, 32.0);
        e.data.set(DATA_RADIUS, DataValue::Float(r));
        // EntityDimensions.scalable(radius * 2, 0.5): eye height 0.85 × height
        e.dims_override = Some([r * 2.0, 0.5, 0.5 * 0.85]);
    }
    fn is_waiting(e: &EntityBase) -> bool {
        e.data.bool(DATA_WAITING)
    }
    /// vanilla `updateParticle`
    fn update_particle(&self, e: &mut EntityBase) {
        if self.custom_particle.is_some() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::info!("unimplemented: area effect cloud custom_particle on the wire (the potion colour particle is sent)")
            });
        }
        let color = self.potion.color() | (0xFF00_0000u32 as i32);
        e.data.set(DATA_PARTICLE, color_particle(color));
    }
    /// vanilla `setPotionContents`
    pub fn set_potion(&mut self, e: &mut EntityBase, pc: PotionContents) {
        self.potion = pc;
        self.update_particle(e);
    }
    /// vanilla `addEffect`
    pub fn add_effect(&mut self, e: &mut EntityBase, eff: EffectInstance) {
        let pc = self.potion.with_effect_added(eff);
        self.set_potion(e, pc);
    }

    /// vanilla `serverTick`
    fn server_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let tc = e.tick_count;
        if self.duration != -1 && tc - self.wait_time >= self.duration {
            e.discard();
            return;
        }
        let waiting = Self::is_waiting(e);
        let should_wait = tc < self.wait_time;
        if waiting != should_wait {
            e.data.set(DATA_WAITING, DataValue::Bool(should_wait));
        }
        if should_wait {
            return;
        }
        let mut radius = Self::radius(e);
        if self.radius_per_tick != 0.0 {
            radius += self.radius_per_tick;
            if radius < 0.5 {
                e.discard();
                return;
            }
            Self::set_radius(e, radius);
        }
        if tc % 5 != 0 {
            return;
        }
        self.victims.retain(|(_, until)| tc < *until);
        if !self.potion.has_effects() {
            self.victims.clear();
            return;
        }
        let all = self.potion.scaled_effects(self.potion_duration_scale);
        let owner = self.owner_actor(ctx);
        let me = crate::combat::actor_of_entity(e);
        let targets = super::thrown::living_in_box(ctx, &e.bb());
        for v in targets {
            if self.victims.iter().any(|(id, _)| *id == v.id) || v.dead_or_dying {
                continue;
            }
            if !all.iter().any(|x| crate::entity::living::LivingState::can_be_affected(v.kind, x)) {
                continue;
            }
            let xd = v.pos.x - e.pos.x;
            let zd = v.pos.z - e.pos.z;
            let dist = xd * xd + zd * zd;
            if dist > (radius * radius) as f64 {
                continue;
            }
            self.victims.push((v.id, tc + self.reapplication_delay));
            for eff in &all {
                if crate::entity::effects::is_instantaneous(eff.effect) {
                    super::thrown::apply_instantaneous(ctx, Some(me.clone()), owner.clone(), v.target, eff.effect, eff.amplifier, 0.5);
                } else {
                    crate::combat::add_effect_to(ctx, v.target, eff.clone(), Some(e.id));
                }
            }
            if self.radius_on_use != 0.0 {
                radius += self.radius_on_use;
                if radius < 0.5 {
                    e.discard();
                    return;
                }
                Self::set_radius(e, radius);
            }
            if self.duration_on_use != 0 && self.duration != -1 {
                self.duration += self.duration_on_use;
                if self.duration <= 0 {
                    e.discard();
                    return;
                }
            }
        }
    }

    /// vanilla `getOwner()` (a living entity, any dimension for players)
    fn owner_actor(&self, ctx: &Ctx) -> Option<crate::entity::damage::Actor> {
        let u = self.owner?;
        if let Some(p) = ctx.players.iter().find(|p| p.profile.id == u && !p.removed) {
            return Some(crate::combat::actor_of_player(p));
        }
        let h = ctx.level.entities.handle_of_uuid(&u)?;
        let o = ctx.level.entities.get(h)?;
        (o.base.living.is_some() && o.base.removed.is_none()).then(|| crate::combat::actor_of_entity(&o.base))
    }
}

/// vanilla `ThrownLingeringPotion.onHitAsPotion`'s cloud: radius 3, −0.5 on use, 600 ticks,
/// 10 ticks waiting, shrinking by radius / duration per tick, the potion item's components
/// (`potion_contents`, `potion_duration_scale`, `custom_name`, `custom_data`).
pub fn lingering_cloud(ctx: &mut Ctx, pos: Vec3, owner: Option<(Uuid, i32)>, item: &ItemStack) -> Entity {
    let mut logic = AreaEffectCloud { owner: owner.map(|o| o.0), ..Default::default() };
    let id = ctx.ids.allocate();
    let mut e = Entity::new(super::kind("minecraft:area_effect_cloud"), id, pos, Box::new(AreaEffectCloud::default()));
    e.base.no_physics = true;
    AreaEffectCloud::set_radius(&mut e.base, 3.0);
    logic.radius_on_use = -0.5;
    logic.duration = 600;
    logic.wait_time = 10;
    logic.radius_per_tick = -AreaEffectCloud::radius(&e.base) / logic.duration as f32;
    apply_item_components(&mut logic, &mut e.base, item);
    e.logic = Box::new(logic);
    e
}

/// vanilla `applyComponentsFromItemStack` for a cloud
pub fn apply_item_components(c: &mut AreaEffectCloud, e: &mut EntityBase, item: &ItemStack) {
    if let Some(name) = item.component("minecraft:custom_name").and_then(|t| mc_protocol::Component::from_nbt(&t).ok()) {
        e.data.set(crate::entity::data::base::CUSTOM_NAME, DataValue::OptComponent(Some(name)));
    }
    if let Some(cd) = item.component("minecraft:custom_data") {
        e.raw.insert("data".into(), cd.into_owned());
    }
    let pc = PotionContents::of_stack(item);
    c.potion_duration_scale = item.component("minecraft:potion_duration_scale").and_then(|t| t.as_f64()).unwrap_or(1.0) as f32;
    c.set_potion(e, pc);
}

impl EntityLogic for AreaEffectCloud {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(DATA_RADIUS, DataValue::Float(3.0));
        d.define(DATA_WAITING, DataValue::Bool(false));
        d.define(DATA_PARTICLE, color_particle(-1));
    }
    fn default_gravity(&self) -> f64 {
        0.0
    }
    fn is_attackable(&self) -> bool {
        false
    }
    fn hurt(&mut self, _e: &mut EntityBase, _ctx: &mut Ctx, _source: &crate::entity::damage::DamageSource, _amount: f32) -> bool {
        false
    }
    fn is_pushed_by_fluid(&self, _e: &EntityBase) -> bool {
        false
    }
    /// vanilla `AreaEffectCloud.tick` (Entity.tick → baseTick, then serverTick)
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        e.no_physics = true;
        crate::entity::base_tick(e, ctx);
        if e.removed.is_none() {
            self.server_tick(e, ctx);
        }
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("Age".into(), Tag::Int(e.tick_count));
        out.insert("Duration".into(), Tag::Int(self.duration));
        out.insert("WaitTime".into(), Tag::Int(self.wait_time));
        out.insert("ReapplicationDelay".into(), Tag::Int(self.reapplication_delay));
        out.insert("DurationOnUse".into(), Tag::Int(self.duration_on_use));
        out.insert("RadiusOnUse".into(), Tag::Float(self.radius_on_use));
        out.insert("RadiusPerTick".into(), Tag::Float(self.radius_per_tick));
        out.insert("Radius".into(), Tag::Float(Self::radius(e)));
        if let Some(p) = &self.custom_particle {
            out.insert("custom_particle".into(), p.clone());
        }
        if let Some(u) = &self.owner {
            out.insert("Owner".into(), crate::entity::persist::uuid_tag(u));
        }
        if !self.potion.is_empty() {
            out.insert("potion_contents".into(), self.potion.to_tag());
        }
        if self.potion_duration_scale != 1.0 {
            out.insert("potion_duration_scale".into(), Tag::Float(self.potion_duration_scale));
        }
    }
    fn load(&mut self, e: &mut EntityBase, c: &Compound) {
        let int = |k: &str, d: i32| c.get(k).and_then(|v| v.as_i32()).unwrap_or(d);
        let float = |k: &str, d: f32| c.get(k).and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(d);
        e.tick_count = int("Age", 0);
        self.duration = int("Duration", -1);
        self.wait_time = int("WaitTime", 20);
        self.reapplication_delay = int("ReapplicationDelay", 20);
        self.duration_on_use = int("DurationOnUse", 0);
        self.radius_on_use = float("RadiusOnUse", 0.0);
        self.radius_per_tick = float("RadiusPerTick", 0.0);
        Self::set_radius(e, float("Radius", 3.0));
        self.owner = c.get("Owner").and_then(crate::entity::persist::uuid_from_tag);
        self.custom_particle = c.get("custom_particle").cloned();
        let pc = c.get("potion_contents").map(PotionContents::from_tag).unwrap_or_default();
        self.set_potion(e, pc);
        self.potion_duration_scale = float("potion_duration_scale", 1.0);
        e.no_physics = true;
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &[
            "Age",
            "Duration",
            "WaitTime",
            "ReapplicationDelay",
            "DurationOnUse",
            "RadiusOnUse",
            "RadiusPerTick",
            "Radius",
            "custom_particle",
            "Owner",
            "potion_contents",
            "potion_duration_scale",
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
    fn nbt_round_trip() {
        let mut c = AreaEffectCloud::default();
        let mut e = EntityBase::new(super::super::kind("minecraft:area_effect_cloud"), 1, Uuid::nil(), Vec3::ZERO);
        c.define_data(&mut e.data);
        let mut nbt = Compound::new();
        nbt.insert("Radius".into(), Tag::Float(2.5));
        nbt.insert("Duration".into(), Tag::Int(100));
        nbt.insert("potion_contents".into(), Tag::String("minecraft:poison".into()));
        c.load(&mut e, &nbt);
        assert_eq!(AreaEffectCloud::radius(&e), 2.5);
        assert_eq!(e.dims_override.unwrap()[0], 5.0);
        let mut out = Compound::new();
        c.save(&e, &mut out);
        assert_eq!(out.get("Duration").and_then(|v| v.as_i32()), Some(100));
        let pc = PotionContents::from_tag(out.get("potion_contents").unwrap());
        assert!(pc.is_potion("minecraft:poison"));
    }
}
