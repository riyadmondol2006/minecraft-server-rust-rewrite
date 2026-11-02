//! vanilla `PrimedTnt` (`net.minecraft.world.entity.item.PrimedTnt`): gravity 0.04, air drag
//! 0.98, ground bounce (×0.7, ×−0.5), the fuse (default 80), the TNT explosion (power 4, fire off,
//! `Level.ExplosionInteraction.TNT`, the owner as the indirect source → `player_explosion`).
//!
//! Not modelled: portals (`usedPortal` damage calculator), water state updates (TNT ignores
//! water pushing in mcrs).
//!
//! OWNERSHIP: agent A (entities / combat). Agent B's `TntBlock` priming creates this type through
//! `entity::types::create("minecraft:tnt")`; [`spawn`] is the vanilla constructor.

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use uuid::Uuid;

use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity, motion};
use crate::game::ctx::Ctx;
use crate::physics::vec;

pub mod data {
    use super::FIRST_SUBCLASS;
    pub const FUSE: u8 = FIRST_SUBCLASS;
    pub const BLOCK_STATE: u8 = FIRST_SUBCLASS + 1;
}

pub const DEFAULT_FUSE: i32 = 80;

pub struct PrimedTnt {
    /// vanilla owner (an EntityReference to a living entity)
    pub owner: Option<Uuid>,
    pub explosion_power: f32,
}

impl Default for PrimedTnt {
    fn default() -> Self {
        PrimedTnt { owner: None, explosion_power: 4.0 }
    }
}

impl PrimedTnt {
    pub fn fuse(e: &EntityBase) -> i32 {
        e.data.int(data::FUSE)
    }
    pub fn set_fuse(e: &mut EntityBase, fuse: i32) {
        e.data.set(data::FUSE, DataValue::Int(fuse));
    }
    /// vanilla getRandomShortFuse (explosion chains)
    pub fn random_short_fuse(fuse: i32, r: &mut mc_worldgen::random::LegacyRandom) -> i32 {
        r.next_int_bound((fuse / 4).max(1)) + fuse / 8
    }
    /// The owner as an explosion actor (resolved in this level).
    fn owner_actor(&self, ctx: &Ctx) -> Option<crate::entity::damage::Actor> {
        let u = self.owner?;
        if let Some(i) = ctx.level_players().find(|&i| ctx.players[i].profile.id == u) {
            return Some(crate::combat::actor_of_player(&ctx.players[i]));
        }
        let h = ctx.level.entities.handle_of_uuid(&u)?;
        let o = ctx.level.entities.get(h)?;
        o.base.living.as_ref()?;
        Some(crate::combat::actor_of_entity(&o.base))
    }
    /// vanilla PrimedTnt.explode
    fn explode(&self, e: &EntityBase, ctx: &mut Ctx) {
        if !ctx.rule_bool("minecraft:tnt_explodes") {
            return;
        }
        let actor = crate::combat::actor_of_entity(e);
        let src = crate::combat::explosion::Source {
            id: e.id,
            kind: e.kind,
            indirect: self.owner_actor(ctx),
            actor,
            silent: e.data.bool(crate::entity::data::base::SILENT),
            in_water: false,
        };
        // getY(0.0625): y + height × 0.0625
        let center = Vec3::new(e.pos.x, e.pos.y + e.dims()[1] as f64 * 0.0625, e.pos.z);
        crate::combat::explosion::explode(ctx, Some(src), center, self.explosion_power, false, crate::combat::explosion::Interaction::Tnt);
    }
}

/// vanilla `new PrimedTnt(level, x, y, z, owner)`: the level-random kick, fuse 80, old position.
pub fn spawn(ctx: &mut Ctx, pos: Vec3, owner: Option<Uuid>, fuse: Option<i32>) -> Option<crate::entity::Handle> {
    let logic = PrimedTnt { owner, explosion_power: 4.0 };
    let id = ctx.ids.allocate();
    let mut e = Entity::new(super::kind("minecraft:tnt"), id, pos, Box::new(logic));
    let rot = ctx.level.random.next_double() * 6.2831854820251465;
    e.base.delta = Vec3::new(-rot.sin() * 0.02, 0.20000000298023224, -rot.cos() * 0.02);
    e.base.old_pos = pos;
    PrimedTnt::set_fuse(&mut e.base, DEFAULT_FUSE);
    if let Some(f) = fuse {
        PrimedTnt::set_fuse(&mut e.base, f);
    }
    ctx.add_fresh_entity(e)
}

impl EntityLogic for PrimedTnt {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(data::FUSE, DataValue::Int(DEFAULT_FUSE));
        let tnt = crate::block::ids::TNT.default_state();
        d.define(data::BLOCK_STATE, DataValue::BlockState(tnt));
    }
    fn default_gravity(&self) -> f64 {
        0.04
    }
    fn is_pickable(&self, e: &EntityBase) -> bool {
        e.removed.is_none()
    }
    /// vanilla PrimedTnt.tick (no Entity.baseTick)
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        apply_gravity(e, self.default_gravity());
        let d = e.delta;
        motion::move_self(e, self, ctx, d, 0.500001);
        crate::entity::living::travel::apply_effects_from_blocks(e, self, ctx);
        e.delta = vec::scale(e.delta, self.air_drag() as f64);
        if e.on_ground {
            e.delta = vec::mul(e.delta, 0.7, -0.5, 0.7);
        }
        let fuse = Self::fuse(e) - 1;
        Self::set_fuse(e, fuse);
        if fuse <= 0 {
            e.discard();
            self.explode(e, ctx);
        }
        e.requires_precise_position = e.horizontal_collision || e.vertical_collision;
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("fuse".into(), Tag::Short(Self::fuse(e) as i16));
        let state = match e.data.get(data::BLOCK_STATE) {
            Some(DataValue::BlockState(s)) => *s,
            _ => crate::block::ids::TNT.default_state(),
        };
        out.insert("block_state".into(), crate::entity::persist::block_state_tag(state));
        if self.explosion_power != 4.0 {
            out.insert("explosion_power".into(), Tag::Float(self.explosion_power));
        }
        if let Some(u) = &self.owner {
            out.insert("owner".into(), crate::entity::persist::uuid_tag(u));
        }
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        let fuse = nbt.get("fuse").and_then(|v| v.as_i32()).map(|v| v as i16 as i32).unwrap_or(DEFAULT_FUSE);
        Self::set_fuse(e, fuse);
        let state: BlockState = nbt
            .get("block_state")
            .and_then(crate::entity::persist::block_state_from_tag)
            .unwrap_or_else(|| crate::block::ids::TNT.default_state());
        e.data.set(data::BLOCK_STATE, DataValue::BlockState(state));
        self.explosion_power = match nbt.get("explosion_power") {
            Some(Tag::Float(f)) => f.clamp(0.0, 128.0),
            _ => 4.0,
        };
        self.owner = nbt.get("owner").and_then(crate::entity::persist::uuid_from_tag);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["fuse", "block_state", "explosion_power", "owner"]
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
    #[test]
    fn short_fuse_range() {
        let mut r = mc_worldgen::random::LegacyRandom::new(5);
        for _ in 0..100 {
            let f = super::PrimedTnt::random_short_fuse(80, &mut r);
            assert!((10..30).contains(&f));
        }
    }
}
