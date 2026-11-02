//! vanilla `ExperienceOrb` (follow, merge, pickup). Mending repair is not implemented
//! (enchantment effects are agent C's), so all value goes to the player's experience.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::any::Any;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;
use mc_worldgen::random::LegacyRandom;

use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity, base_tick, motion};
use crate::game::ctx::Ctx;
use crate::physics::{Aabb, vec};

pub const DATA_VALUE: u8 = FIRST_SUBCLASS;
const LIFETIME: i32 = 6000;

pub struct ExperienceOrb {
    pub age: i32,
    pub health: i32,
    pub count: i32,
    /// index into ctx.players of the followed player (re-resolved every tick)
    following: Option<uuid::Uuid>,
    random: LegacyRandom,
}

impl ExperienceOrb {
    pub fn new(seed: i64) -> Self {
        ExperienceOrb { age: 0, health: 5, count: 1, following: None, random: LegacyRandom::new(seed) }
    }
    pub fn value(e: &EntityBase) -> i32 {
        e.data.int(DATA_VALUE)
    }
}

/// vanilla ExperienceOrb.getExperienceValue (split into orb sizes)
pub fn experience_value(max: i32) -> i32 {
    for v in [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3] {
        if max >= v {
            return v;
        }
    }
    1
}

/// vanilla ExperienceOrb.award(level, pos, amount)
pub fn award(ctx: &mut Ctx, pos: Vec3, amount: i32) {
    award_with_direction(ctx, pos, Vec3::ZERO, amount);
}

/// vanilla ExperienceOrb.awardWithDirection(level, pos, roughDirection, amount)
pub fn award_with_direction(ctx: &mut Ctx, pos: Vec3, rough: Vec3, mut amount: i32) {
    while amount > 0 {
        let v = experience_value(amount);
        amount -= v;
        if !try_merge_to_existing(ctx, pos, v) {
            let e = new_orb_with_direction(ctx, pos, rough, v);
            ctx.add_fresh_entity(e);
        }
    }
}

fn try_merge_to_existing(ctx: &mut Ctx, pos: Vec3, value: i32) -> bool {
    let b = Aabb::new(pos.x - 0.5, pos.y - 0.5, pos.z - 0.5, pos.x + 0.5, pos.y + 0.5, pos.z + 0.5);
    let id = ctx.level.random.next_int_bound(40);
    let kind = crate::entity::types::kind("minecraft:experience_orb");
    let mut found = None;
    ctx.level.entities.query(&b, |h, o| {
        if o.base.kind == kind && o.base.is_alive() && (o.base.id - id) % 40 == 0 && ExperienceOrb::value(&o.base) == value {
            found = Some(h);
            return false;
        }
        true
    });
    if let Some(h) = found
        && let Some(o) = ctx.level.entities.get_mut(h)
        && let Some(orb) = o.logic_as_mut::<ExperienceOrb>()
    {
        orb.count += 1;
        orb.age = 0;
        return true;
    }
    false
}

/// vanilla `new ExperienceOrb(level, pos, Vec3.ZERO, value)` (server branch).
pub fn new_orb(ctx: &mut Ctx, pos: Vec3, value: i32) -> Entity {
    new_orb_with_direction(ctx, pos, Vec3::ZERO, value)
}

/// vanilla `new ExperienceOrb(level, pos, roughly, value)` (server branch): random yaw and
/// motion (flipped to agree with `roughly`), moved half its size along `roughly`, unstuck from
/// blocks when needed.
pub fn new_orb_with_direction(ctx: &mut Ctx, pos: Vec3, rough: Vec3, value: i32) -> Entity {
    let kind = crate::entity::types::kind("minecraft:experience_orb");
    let mut logic = ExperienceOrb::new(ctx.level.random.next_long());
    let mut e = Entity::new(kind, ctx.ids.allocate(), pos, Box::new(ExperienceOrb::new(0)));
    e.base.y_rot = logic.random.next_float() * 360.0;
    let r = &mut logic.random;
    let mut m = Vec3::new((r.next_double() * 0.2 - 0.1) * 2.0, r.next_double() * 0.2 * 2.0, (r.next_double() * 0.2 - 0.1) * 2.0);
    let rl = crate::physics::vec::length_sqr(rough);
    if rl > 0.0 && rough.x * m.x + rough.y * m.y + rough.z * m.z < 0.0 {
        m = crate::physics::vec::scale(m, -1.0);
    }
    let size = e.base.bb().size();
    let n = crate::physics::vec::normalize(rough);
    e.base.pos = Vec3::new(pos.x + n.x * (size * 0.5), pos.y + n.y * (size * 0.5), pos.z + n.z * (size * 0.5));
    e.base.old_pos = e.base.pos;
    e.base.delta = m;
    if !crate::entity::motion::no_collision(&e.base, ctx, &e.base.bb()) {
        // vanilla unstuckIfPossible(size)
        let [w, h, _] = e.base.dims();
        let center = Vec3::new(e.base.pos.x, e.base.pos.y + h as f64 / 2.0, e.base.pos.z);
        let allowed = crate::entity::free_position::aabb_of_size(center, size, size, size);
        if let Some(p) = crate::entity::free_position::find_free_position(ctx, &allowed, center, [w as f64, h as f64, w as f64]) {
            e.base.pos = Vec3::new(p.x, p.y + (-(h as f64)) / 2.0, p.z);
            e.base.old_pos = e.base.pos;
        }
    }
    e.base.data.set(DATA_VALUE, DataValue::Int(value));
    e.logic = Box::new(logic);
    e
}

impl EntityLogic for ExperienceOrb {
    fn define_data(&self, data: &mut SynchedData) {
        data.define(DATA_VALUE, DataValue::Int(0));
    }
    fn default_gravity(&self) -> f64 {
        0.03
    }
    /// vanilla ExperienceOrb.hurtServer
    fn hurt(&mut self, e: &mut EntityBase, _ctx: &mut Ctx, source: &crate::entity::damage::DamageSource, amount: f32) -> bool {
        if crate::entity::living::hurt::is_invulnerable_to_base(e, source) {
            return false;
        }
        e.sync_velocity = true;
        self.health = (self.health as f32 - amount) as i32;
        if self.health <= 0 {
            e.discard();
        }
        true
    }
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        base_tick(e, ctx);
        let colliding = !motion::no_collision(e, ctx, &e.bb());
        if motion::fluid_height(e, ctx, true) > e.eye_height() as f64 {
            // isEyeInFluid(WATER) approximation: water above the eyes
            let d = e.delta;
            e.delta = Vec3::new(d.x * 0.9900000095367432, (d.y + 5.000000237487257E-4).min(0.05999999865889549), d.z * 0.9900000095367432);
        } else if !colliding {
            apply_gravity(e, self.default_gravity());
        }
        if e.tick_count % 20 == 1 {
            self.scan_for_merges(e, ctx);
        }
        self.follow_nearby_player(e, ctx);
        if self.following.is_none() && colliding {
            let next = e.bb().moved(e.delta);
            if !motion::no_collision(e, ctx, &next) {
                let bb = e.bb();
                let (x, y, z) = (e.pos.x, (bb.min[1] + bb.max[1]) / 2.0, e.pos.z);
                let mut r = std::mem::replace(&mut self.random, LegacyRandom::new(0));
                motion::move_towards_closest_space(e, ctx, x, y, z, &mut r);
                self.random = r;
                e.needs_sync = true;
            }
        }
        let fall_speed = e.delta.y;
        let d = e.delta;
        motion::move_self(e, self, ctx, d, 0.999999);
        let mut friction = self.air_drag();
        if e.on_ground {
            let below = motion::on_pos(e, &*ctx.level, 0.999999);
            friction *= crate::block::registry::movement(ctx.block_state(below).block()).0;
        }
        e.delta = vec::scale(e.delta, friction as f64);
        let gravity = if e.is_no_gravity() { 0.0 } else { self.default_gravity() };
        if e.vertical_collision_below && fall_speed < -gravity {
            e.delta = Vec3::new(e.delta.x, -fall_speed * 0.4, e.delta.z);
        }
        self.age += 1;
        if self.age >= LIFETIME {
            e.discard();
        }
    }
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {
        let p = &mut ctx.players[player];
        if p.take_xp_delay != 0 {
            return;
        }
        p.take_xp_delay = 2;
        let pid = p.entity_id;
        e.tracked.broadcast(&mc_protocol::packets::play::TakeItemEntity { item_id: e.id, player_id: pid, amount: 1 });
        let value = ExperienceOrb::value(e);
        if value > 0 {
            ctx.players[player].give_experience_points(value);
        }
        self.count -= 1;
        if self.count == 0 {
            e.discard();
        }
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("Health".into(), Tag::Short(self.health as i16));
        out.insert("Age".into(), Tag::Short(self.age as i16));
        out.insert("Value".into(), Tag::Short(ExperienceOrb::value(e) as i16));
        out.insert("Count".into(), Tag::Int(self.count));
    }
    fn load(&mut self, e: &mut EntityBase, nbt: &Compound) {
        self.health = nbt.get("Health").and_then(|v| v.as_i32()).unwrap_or(5) as i16 as i32;
        self.age = nbt.get("Age").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32;
        e.data.set(DATA_VALUE, DataValue::Int(nbt.get("Value").and_then(|v| v.as_i32()).unwrap_or(0) as i16 as i32));
        self.count = nbt.get("Count").and_then(|v| v.as_i32()).filter(|c| *c > 0).unwrap_or(1);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Health", "Age", "Value", "Count"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl ExperienceOrb {
    fn scan_for_merges(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let area = e.bb().inflate(0.5, 0.5, 0.5);
        let (my_id, my_value, kind) = (e.id, ExperienceOrb::value(e), e.kind);
        let mut merge = Vec::new();
        ctx.level.entities.query(&area, |h, o| {
            if o.base.kind == kind && o.base.is_alive() && (o.base.id - my_id) % 40 == 0 && ExperienceOrb::value(&o.base) == my_value {
                merge.push(h);
            }
            true
        });
        for h in merge {
            if let Some(o) = ctx.level.entities.get_mut(h)
                && let Some(orb) = o.logic.as_any_mut().downcast_mut::<ExperienceOrb>()
            {
                self.count += orb.count;
                self.age = self.age.min(orb.age);
                o.base.discard();
            }
        }
    }
    fn follow_nearby_player(&mut self, e: &mut EntityBase, ctx: &Ctx) {
        let li = ctx.li;
        let find = |id: uuid::Uuid| ctx.players.iter().find(|p| p.profile.id == id && p.level == li);
        let far = match self.following.and_then(find) {
            Some(p) => p.is_spectator() || vec::distance_to_sqr(p.pos, e.pos) > 64.0,
            None => true,
        };
        if far {
            // vanilla getNearestPlayer(this, 8.0): nearest non-spectator within 8 blocks
            let mut best: Option<(&crate::game::player::Player, f64)> = None;
            for p in ctx.players.iter().filter(|p| p.level == li && !p.is_spectator()) {
                let d = vec::distance_to_sqr(p.pos, e.pos);
                if d < 64.0 && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((p, d));
                }
            }
            self.following = best.filter(|(p, _)| p.health > 0.0).map(|(p, _)| p.profile.id);
        }
        if let Some(p) = self.following.and_then(find) {
            let delta = Vec3::new(p.pos.x - e.pos.x, p.pos.y + p.eye_height() as f64 / 2.0 - e.pos.y, p.pos.z - e.pos.z);
            let len = vec::length_sqr(delta);
            let power = 1.0 - len.sqrt() / 8.0;
            e.delta = vec::add(e.delta, vec::scale(vec::normalize(delta), power * power * 0.1));
        }
    }
}
