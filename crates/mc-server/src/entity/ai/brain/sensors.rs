//! vanilla `Sensor` and the generic sensors (`NearestLivingEntitySensor`, `PlayerSensor`,
//! `NearestItemSensor`, `HurtBySensor`, `VillagerHostilesSensor`, `VillagerBabiesSensor`,
//! `GolemSensor`, `NearestBedSensor`, `AdultSensor`).
//!
//! OWNERSHIP: agent A2 (brain AI).

use mc_protocol::types::Vec3;

use super::BrainMob;
use super::memory::{Mem, MemVal, Visible};
use crate::entity::EntityBase;
use crate::entity::ai::sensing::{self, TargetInfo};
use crate::entity::attributes::attr;
use crate::game::ctx::Ctx;

/// vanilla `Sensor` (scan rate; `requires` registers memories).
pub trait Sensor<T>: Send {
    fn scan_rate(&self) -> i32 {
        20
    }
    fn requires(&self) -> &'static [Mem];
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx);
}

fn follow_range(e: &EntityBase) -> f64 {
    e.living.as_deref().map(|l| l.attributes.value(attr::FOLLOW_RANGE)).unwrap_or(16.0)
}

fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

/// vanilla `NearestLivingEntitySensor`: living entities in the box inflated by FOLLOW_RANGE,
/// alive, sorted by distance (stable) → NEAREST_LIVING_ENTITIES + NEAREST_VISIBLE.
pub struct NearestLivingEntities;

impl<T: BrainMob> Sensor<T> for NearestLivingEntities {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestLivingEntities, Mem::NearestVisibleLivingEntities]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let fr = follow_range(e);
        let area = e.bb().inflate(fr, fr, fr);
        let mut list: Vec<TargetInfo> = sensing::living_in(ctx, &area, e.id).into_iter().filter(|t| t.alive).collect();
        let p = e.pos;
        list.sort_by(|a, b| dist_sqr(p, a.pos).partial_cmp(&dist_sqr(p, b.pos)).unwrap_or(std::cmp::Ordering::Equal));
        let ids: Vec<i32> = list.iter().map(|t| t.id).collect();
        let st = m.brain();
        st.mem.set(Mem::NearestLivingEntities, MemVal::Entities(ids.clone()));
        st.mem.set(Mem::NearestVisibleLivingEntities, MemVal::Visible(Visible::new(ids)));
    }
}

/// vanilla `PlayerSensor`
pub struct NearestPlayers;

impl<T: BrainMob> Sensor<T> for NearestPlayers {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestPlayers, Mem::NearestVisiblePlayer, Mem::NearestVisibleAttackablePlayer, Mem::NearestVisibleAttackablePlayers]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let fr = follow_range(e);
        let mut players: Vec<TargetInfo> = ctx
            .level_players()
            .map(|i| sensing::info_player(ctx, i))
            .filter(|t| !t.spectator && dist_sqr(e.pos, t.pos) < fr * fr)
            .collect();
        players.sort_by(|a, b| dist_sqr(e.pos, a.pos).partial_cmp(&dist_sqr(e.pos, b.pos)).unwrap_or(std::cmp::Ordering::Equal));
        let at = m.brain_ref().mem.entity(Mem::AttackTarget);
        let visible: Vec<&TargetInfo> = players.iter().filter(|t| Visible::targetable(ctx, e, at, t)).collect();
        let range = super::memory::SENSOR_RANGE.with(|r| r.get());
        let attackable: Vec<i32> = visible
            .iter()
            .filter(|t| {
                // vanilla isEntityAttackable: forCombat().range(16 → follow range)
                let mut c = sensing::TargetingConditions::for_combat().range(range);
                if at == Some(t.id) {
                    c = c.ignore_invisibility_testing();
                }
                let mut s = sensing::Sensing::default();
                c.test(ctx, Some((e, Some(&mut s))), t, None)
            })
            .map(|t| t.id)
            .collect();
        let st = m.brain();
        st.mem.set(Mem::NearestPlayers, MemVal::Entities(players.iter().map(|t| t.id).collect()));
        st.mem.set_opt(Mem::NearestVisiblePlayer, visible.first().map(|t| MemVal::Entity(t.id)));
        st.mem.set_opt(Mem::NearestVisibleAttackablePlayer, attackable.first().map(|id| MemVal::Entity(*id)));
        st.mem.set(Mem::NearestVisibleAttackablePlayers, MemVal::Entities(attackable));
    }
}

/// vanilla `NearestItemSensor`: the closest wanted, reachable (≤ 32) item in line of sight.
pub struct NearestItems;

impl<T: BrainMob> Sensor<T> for NearestItems {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestVisibleWantedItem]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let area = e.bb().inflate(32.0, 16.0, 32.0);
        let item_kind = crate::entity::types::kind("minecraft:item");
        let mut items: Vec<(i32, Vec3, f64, crate::item::ItemStack)> = Vec::new();
        ctx.level.entities.query(&area, |_, x| {
            if x.base.kind == item_kind
                && x.base.bb().intersects(&area)
                && let Some(it) = x.logic_as::<crate::entity::types::item::ItemEntity>()
            {
                items.push((x.base.id, x.base.pos, x.base.eye_y(), it.item.clone()));
            }
            items.len() < 4096
        });
        items.sort_by(|a, b| dist_sqr(e.pos, a.1).partial_cmp(&dist_sqr(e.pos, b.1)).unwrap_or(std::cmp::Ordering::Equal));
        let mut found = None;
        for (id, pos, eye, stack) in &items {
            if !m.wants_to_pick_up(e, ctx, stack) {
                continue;
            }
            // vanilla itemEntity.closerThan(body, 32): distanceToSqr < 32²
            if dist_sqr(*pos, e.pos) >= 32.0 * 32.0 {
                continue;
            }
            if sensing::has_line_of_sight_to(e, ctx, pos.x, *eye, pos.z) {
                found = Some(*id);
                break;
            }
        }
        m.brain().mem.set_opt(Mem::NearestVisibleWantedItem, found.map(MemVal::Entity));
    }
}

/// vanilla `HurtBySensor`
pub struct HurtBy;

impl<T: BrainMob> Sensor<T> for HurtBy {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::HurtBy, Mem::HurtByEntity]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        // vanilla getLastDamageSource: forgotten 40 ticks after the hit
        let gt = ctx.game_time();
        let src = e.living.as_deref_mut().and_then(|l| {
            if gt - l.last_damage_stamp > 40 {
                l.last_damage_source = None;
            }
            l.last_damage_source.clone()
        });
        let st = m.brain();
        match src {
            Some(s) => {
                let cause = s.causing.clone();
                st.mem.set(Mem::HurtBy, MemVal::Damage(Box::new(s)));
                if let Some(c) = cause
                    && c.is_living
                {
                    st.mem.set(Mem::HurtByEntity, MemVal::Entity(c.id));
                }
            }
            None => st.mem.erase(Mem::HurtBy),
        }
        if let Some(id) = m.brain_ref().mem.entity(Mem::HurtByEntity) {
            let alive = sensing::info(ctx, id).is_some_and(|t| t.alive);
            if !alive {
                m.brain().mem.erase(Mem::HurtByEntity);
            }
        }
    }
}

/// vanilla `VillagerHostilesSensor`: the closest visible hostile within its type's distance.
pub struct VillagerHostiles;

/// vanilla ACCEPTABLE_DISTANCE_FROM_HOSTILES
pub fn hostile_distance(kind: mc_data::EntityKind) -> Option<f32> {
    Some(match mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32)? {
        "minecraft:drowned" | "minecraft:husk" | "minecraft:vex" | "minecraft:zombie" | "minecraft:zombie_villager" => 8.0,
        "minecraft:evoker" | "minecraft:illusioner" | "minecraft:ravager" => 12.0,
        "minecraft:pillager" => 15.0,
        "minecraft:vindicator" | "minecraft:zoglin" => 10.0,
        _ => return None,
    })
}

impl<T: BrainMob> Sensor<T> for VillagerHostiles {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestHostile, Mem::NearestVisibleLivingEntities]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let found = m.brain_ref().mem.find_closest_visible(ctx, e, |t| match hostile_distance(t.kind) {
            Some(d) => dist_sqr(t.pos, e.pos) <= (d * d) as f64,
            None => false,
        });
        m.brain().mem.set_opt(Mem::NearestHostile, found.map(|t| MemVal::Entity(t.id)));
    }
}

/// vanilla `VillagerBabiesSensor`
pub struct VillagerBabies;

impl<T: BrainMob> Sensor<T> for VillagerBabies {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::VisibleVillagerBabies]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let villager = crate::entity::types::kind("minecraft:villager");
        let babies: Vec<i32> =
            m.brain_ref().mem.find_all_visible(ctx, e, |t| t.kind == villager && t.baby).into_iter().map(|t| t.id).collect();
        m.brain().mem.set(Mem::VisibleVillagerBabies, MemVal::Entities(babies));
    }
}

/// vanilla `GolemSensor` (scan rate 200; also called directly when a golem spawns).
pub struct GolemDetected;

pub fn golem_detected(st: &mut super::BrainState) {
    st.mem.set_with_expiry(Mem::GolemDetectedRecently, MemVal::Bool(true), 599);
}

/// vanilla GolemSensor.checkForNearbyGolem
pub fn check_for_nearby_golem(st: &mut super::BrainState, ctx: &Ctx) {
    let golem = crate::entity::types::kind("minecraft:iron_golem");
    let present = st.mem.get(Mem::NearestLivingEntities).is_some()
        && st.mem.entities(Mem::NearestLivingEntities).iter().any(|id| sensing::info(ctx, *id).is_some_and(|t| t.kind == golem));
    if present {
        golem_detected(st);
    }
}

impl<T: BrainMob> Sensor<T> for GolemDetected {
    fn scan_rate(&self) -> i32 {
        200
    }
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestLivingEntities, Mem::GolemDetectedRecently]
    }
    fn do_tick(&mut self, m: &mut T, _e: &mut EntityBase, ctx: &mut Ctx) {
        check_for_nearby_golem(m.brain(), ctx);
    }
}

/// vanilla `NearestBedSensor` (babies only): the reachable home POI the path ends at.
#[derive(Default)]
pub struct NearestBed {
    batch_cache: std::collections::HashMap<i64, i64>,
    tried: i32,
    last_update: i64,
}

impl<T: BrainMob> Sensor<T> for NearestBed {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestBed]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        if !m.is_baby(e) {
            return;
        }
        self.tried = 0;
        self.last_update = ctx.game_time() + ctx.level.random.next_int_bound(20) as i64;
        let center = e.block_position();
        let mut cache = std::mem::take(&mut self.batch_cache);
        let lu = self.last_update;
        let mut tried = 0;
        let pois = crate::entity::poi::find_all_with_type(
            ctx,
            |t| t == crate::entity::poi::types::HOME,
            center,
            48,
            crate::entity::poi::Occupancy::Any,
            |p| {
                let key = crate::entity::poi::pos_key(p);
                if cache.contains_key(&key) {
                    return false;
                }
                tried += 1;
                if tried >= 5 {
                    return false;
                }
                cache.insert(key, lu + 40);
                true
            },
        );
        self.tried = tried;
        let path = super::behaviors::find_path_to_pois(m, e, ctx, &pois);
        match path {
            Some(p) if p.can_reach() => {
                let t = p.target;
                if crate::entity::poi::get_type(ctx, t).is_some() {
                    m.brain().mem.set(Mem::NearestBed, MemVal::Pos(t));
                }
            }
            _ => {
                if self.tried < 5 {
                    cache.retain(|_, v| *v >= lu);
                }
            }
        }
        self.batch_cache = cache;
    }
}

/// vanilla `AdultSensor`: the closest visible adult of the same type (NEAREST_VISIBLE_ADULT).
pub struct Adult;

impl<T: BrainMob> Sensor<T> for Adult {
    fn requires(&self) -> &'static [Mem] {
        &[Mem::NearestVisibleAdult, Mem::NearestVisibleLivingEntities]
    }
    fn do_tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let k = e.kind;
        let found = m.brain_ref().mem.find_closest_visible(ctx, e, |t| t.kind == k && !t.baby);
        m.brain().mem.set_opt(Mem::NearestVisibleAdult, found.map(|t| MemVal::Entity(t.id)));
    }
}
