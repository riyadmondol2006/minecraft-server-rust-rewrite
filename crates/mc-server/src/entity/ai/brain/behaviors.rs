//! Generic vanilla brain behaviours (`net.minecraft.world.entity.ai.behavior`): walking
//! (`MoveToTargetSink`, strolls, `SetWalkTargetAwayFrom`, `VillageBoundRandomStroll`), looking
//! (`LookAtTargetSink`, `SetEntityLookTarget`), interaction (`InteractWith`,
//! `SetLookAndInteract`, `GoToWantedItem`, `InteractWithDoor`), POIs (`AcquirePoi`,
//! `ValidateNearbyPoi`, `SetClosestHomeAsWalkTarget`, `LocateHidingPlace`), schedule
//! (`UpdateActivityFromSchedule`), sleep (`SleepInBed`, `WakeUp`), bells and raids (`ReactToBell`,
//! `SetHiddenState`, `RingBell`, `SetRaidStatus`, `ResetRaidStatus` — no raids exist in mcrs yet,
//! `getRaidAt` is always null), `Swim`, `JumpOnBed`, `MoveToSkySeeingSpot`,
//! `InsideBrownianWalk`, `GoToClosestVillage`.
//!
//! OWNERSHIP: agent A2 (brain AI).
#![allow(clippy::new_ret_no_self)] // behaviour constructors return boxed trait objects

use mc_protocol::types::{BlockPos, Vec3};

use super::behavior::{Behavior, OneShot, Task, Timed};
use super::memory::{self, Cond, GlobalPos, Mem, MemVal, Tracker, WalkTarget};
use super::{Activity, BrainMob, absent, present, registered};
use crate::block::StateExt;
use crate::entity::EntityBase;
use crate::entity::ai::nav::Path;
use crate::entity::ai::random_pos;
use crate::entity::ai::sensing::{self, TargetInfo};
use crate::entity::poi;
use crate::game::ctx::Ctx;

fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

/// vanilla `AcquirePoi.findPathToPois(body, pois)`: a path to any of the positions, reach =
/// the largest `validRange` among their types.
pub fn find_path_to_pois<T: BrainMob>(m: &mut T, e: &EntityBase, ctx: &Ctx, pois: &[(u8, BlockPos)]) -> Option<Path> {
    if pois.is_empty() {
        return None;
    }
    let mut range = 1;
    let mut targets = Vec::new();
    for (t, p) in pois {
        range = range.max(poi::valid_range(*t));
        if !targets.contains(p) {
            targets.push(*p);
        }
    }
    let malus = m.ai().malus.clone();
    m.ai_mut().nav.create_path_to_any(e, ctx, &malus, &targets, range)
}

/// vanilla `navigation.createPath(pos, reach)` (ground: surface-adjusted)
pub fn create_path<T: BrainMob>(m: &mut T, e: &EntityBase, ctx: &Ctx, pos: BlockPos, reach: i32) -> Option<Path> {
    let malus = m.ai().malus.clone();
    m.ai_mut().nav.create_path_to(e, ctx, &malus, pos, reach)
}

/// vanilla `BehaviorUtils.setWalkAndLookTargetMemories(walker, target, speed, closeEnough)`
pub fn set_walk_and_look<T: BrainMob>(m: &mut T, target: Tracker, speed: f32, close: i32) {
    let st = m.brain();
    st.mem.set(Mem::LookTarget, MemVal::Look(target.clone()));
    st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target, speed, close_enough: close }));
}

/// vanilla `BehaviorUtils.lookAtEntity(looker, target)`
pub fn look_at_entity<T: BrainMob>(m: &mut T, target: i32) {
    m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(target, true)));
}

// ---- MoveToTargetSink --------------------------------------------------------------------------

/// vanilla `MoveToTargetSink(minTimeout = 150, maxTimeout = 250)`
pub struct MoveToTargetSink {
    min: i32,
    max: i32,
    remaining_cooldown: i32,
    /// identity (navigation serial) of vanilla `this.path` once handed to the navigation
    path: Option<u32>,
    /// vanilla `this.path` computed by tryComputePath, before `start` installs it
    computed: Option<Path>,
    last_target: Option<BlockPos>,
    speed: f32,
}

impl MoveToTargetSink {
    pub fn new<T: BrainMob>() -> Box<dyn Behavior<T>> {
        Self::with_timeout::<T>(150, 250)
    }
    pub fn with_timeout<T: BrainMob>(min: i32, max: i32) -> Box<dyn Behavior<T>> {
        Timed::new::<T>(MoveToTargetSink { min, max, remaining_cooldown: 0, path: None, computed: None, last_target: None, speed: 0.0 })
    }
    fn reached(e: &EntityBase, ctx: &Ctx, w: &WalkTarget) -> bool {
        match w.target.current_block_position(ctx) {
            Some(p) => memory::dist_manhattan(p, e.block_position()) <= w.close_enough,
            // a removed entity target: vanilla keeps its last block position
            None => false,
        }
    }
    /// vanilla tryComputePath
    fn try_compute_path<T: BrainMob>(&mut self, m: &mut T, e: &mut EntityBase, ctx: &Ctx, w: &WalkTarget, time: i64) -> bool {
        let Some(target) = w.target.current_block_position(ctx) else { return false };
        let path = create_path(m, e, ctx, target, 0);
        self.speed = w.speed;
        self.computed = path.clone();
        if Self::reached(e, ctx, w) {
            m.brain().mem.erase(Mem::CantReachWalkTargetSince);
            return false;
        }
        let can_reach = path.as_ref().is_some_and(|p| p.can_reach());
        if can_reach {
            m.brain().mem.erase(Mem::CantReachWalkTargetSince);
        } else if !m.brain_ref().mem.has(Mem::CantReachWalkTargetSince) {
            m.brain().mem.set(Mem::CantReachWalkTargetSince, MemVal::Long(time));
        }
        if path.is_some() {
            return true;
        }
        let towards = memory::bottom_center(target);
        let wfn = m.walk_weight();
        let step = random_pos::default_pos_towards(e, m.ai(), ctx, 10, 7, towards, 1.5707963705062866, &wfn);
        if let Some(s) = step {
            let p = create_path(m, e, ctx, memory::containing(s), 0);
            let ok = p.is_some();
            self.computed = p;
            return ok;
        }
        false
    }
}

impl<T: BrainMob> Task<T> for MoveToTargetSink {
    fn name(&self) -> &'static str {
        "MoveToTargetSink"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![registered(Mem::CantReachWalkTargetSince), absent(Mem::Path), present(Mem::WalkTarget)]
    }
    fn duration(&self) -> (i32, i32) {
        (self.min, self.max)
    }
    fn check_extra(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if self.remaining_cooldown > 0 {
            self.remaining_cooldown -= 1;
            return false;
        }
        let Some(w) = m.brain_ref().mem.walk().cloned() else { return false };
        let reached = Self::reached(e, ctx, &w);
        let gt = ctx.game_time();
        if !reached && self.try_compute_path(m, e, ctx, &w, gt) {
            self.last_target = w.target.current_block_position(ctx);
            return true;
        }
        m.brain().mem.erase(Mem::WalkTarget);
        if reached {
            m.brain().mem.erase(Mem::CantReachWalkTargetSince);
        }
        false
    }
    fn can_still_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) -> bool {
        if self.path.is_none() || self.last_target.is_none() {
            return false;
        }
        let w = m.brain_ref().mem.walk().cloned();
        let spectator = w.as_ref().and_then(|w| w.target.entity_id()).and_then(|id| sensing::info(ctx, id)).is_some_and(|t| t.spectator);
        let Some(w) = w else { return false };
        !(m.ai().nav.is_done() || Self::reached(e, ctx, &w) || spectator)
    }
    fn stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) {
        if let Some(w) = m.brain_ref().mem.walk().cloned()
            && !Self::reached(e, ctx, &w)
            && m.ai().nav.is_stuck()
        {
            self.remaining_cooldown = ctx.level.random.next_int_bound(40);
        }
        m.ai_mut().nav.stop();
        m.brain().mem.erase(Mem::WalkTarget);
        m.brain().mem.erase(Mem::Path);
        self.path = None;
    }
    fn start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) {
        let p = self.computed.take();
        let speed = self.speed as f64;
        m.ai_mut().nav.move_to_path(e, ctx, p, speed);
        let serial = m.ai().nav.path_serial;
        let has = m.ai().nav.path.is_some();
        self.path = has.then_some(serial);
        if has {
            m.brain().mem.set(Mem::Path, MemVal::Path(serial));
        } else {
            m.brain().mem.erase(Mem::Path);
        }
    }
    fn tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        let has = m.ai().nav.path.is_some();
        let serial = m.ai().nav.path_serial;
        let cur = has.then_some(serial);
        if self.path != cur {
            self.path = cur;
            match cur {
                Some(s) => m.brain().mem.set(Mem::Path, MemVal::Path(s)),
                None => m.brain().mem.erase(Mem::Path),
            }
        }
        if cur.is_none() || self.last_target.is_none() {
            return;
        }
        let Some(w) = m.brain_ref().mem.walk().cloned() else { return };
        let Some(now) = w.target.current_block_position(ctx) else { return };
        if memory::dist_sqr(now, self.last_target.expect("checked")) > 4.0 && self.try_compute_path(m, e, ctx, &w, ctx.game_time()) {
            self.last_target = Some(now);
            Task::<T>::start(self, m, e, ctx, time);
        }
    }
}

// ---- looking ------------------------------------------------------------------------------------

/// vanilla `LookAtTargetSink(min, max)`
pub struct LookAtTargetSink {
    min: i32,
    max: i32,
}

impl LookAtTargetSink {
    pub fn new<T: BrainMob>(min: i32, max: i32) -> Box<dyn Behavior<T>> {
        Timed::new::<T>(LookAtTargetSink { min, max })
    }
}

impl<T: BrainMob> Task<T> for LookAtTargetSink {
    fn name(&self) -> &'static str {
        "LookAtTargetSink"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::LookTarget)]
    }
    fn duration(&self) -> (i32, i32) {
        (self.min, self.max)
    }
    fn can_still_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) -> bool {
        let st = m.brain_ref();
        st.mem.look().is_some_and(|t| t.is_visible_by(ctx, e, &st.mem))
    }
    fn stop(&mut self, m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        m.brain().mem.erase(Mem::LookTarget);
    }
    fn tick(&mut self, m: &mut T, _e: &mut EntityBase, ctx: &mut Ctx, _time: i64) {
        if let Some(t) = m.brain_ref().mem.look().cloned()
            && let Some(p) = t.current_position(ctx)
        {
            m.ai_mut().look_at(p);
        }
    }
}

/// vanilla `SetEntityLookTarget.create(predicate, maxDist)`
pub fn set_entity_look_target<T: BrainMob>(
    name: &'static str,
    pred: impl Fn(&TargetInfo) -> bool + Send + 'static,
    max_dist: f32,
) -> Box<dyn Behavior<T>> {
    let max_sqr = max_dist * max_dist;
    OneShot::new(
        name,
        &[absent(Mem::LookTarget), present(Mem::NearestVisibleLivingEntities)],
        move |m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _t| {
            let found = m
                .brain_ref()
                .mem
                .find_closest_visible(ctx, e, |t| pred(t) && dist_sqr(t.pos, e.pos) <= max_sqr as f64 && !e.passengers.contains(&t.id));
            match found {
                Some(t) => {
                    m.brain().mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(t.id, true)));
                    true
                }
                None => false,
            }
        },
    )
}

/// `SetEntityLookTarget.create(EntityType, maxDist)`
pub fn look_at_type<T: BrainMob>(kind: &'static str, max_dist: f32) -> Box<dyn Behavior<T>> {
    let k = crate::entity::types::kind(kind);
    set_entity_look_target("SetEntityLookTarget", move |t| t.kind == k, max_dist)
}

/// `SetEntityLookTarget.create(MobCategory, maxDist)`
pub fn look_at_category<T: BrainMob>(category: &'static str, max_dist: f32) -> Box<dyn Behavior<T>> {
    set_entity_look_target("SetEntityLookTarget", move |t| t.player.is_none() && sensing::category_of(t.kind).name == category, max_dist)
}

/// vanilla `SetWalkTargetFromLookTarget.create(speed, closeEnough)`
pub fn set_walk_target_from_look_target<T: BrainMob>(speed: f32, close: i32) -> Box<dyn Behavior<T>> {
    OneShot::new("SetWalkTargetFromLookTarget", &[absent(Mem::WalkTarget), present(Mem::LookTarget)], move |m: &mut T, _e, _ctx, _t| {
        let Some(look) = m.brain_ref().mem.look().cloned() else { return false };
        m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget { target: look, speed, close_enough: close }));
        true
    })
}

// ---- interaction --------------------------------------------------------------------------------

/// vanilla `InteractWith.of(type, range, selfFilter, targetFilter, memory, speed, stopDistance)`
#[allow(clippy::too_many_arguments)]
pub fn interact_with<T: BrainMob>(
    kind: &'static str,
    range: i32,
    self_filter: impl Fn(&T, &EntityBase, &Ctx) -> bool + Send + 'static,
    target_filter: impl Fn(&Ctx, &TargetInfo) -> bool + Send + 'static,
    target_mem: Mem,
    speed: f32,
    stop: i32,
) -> Box<dyn Behavior<T>> {
    let k = crate::entity::types::kind(kind);
    let range_sqr = (range * range) as f64;
    OneShot::new(
        "InteractWith",
        &[registered(target_mem), registered(Mem::LookTarget), absent(Mem::WalkTarget), present(Mem::NearestVisibleLivingEntities)],
        move |m: &mut T, e, ctx, _t| {
            let valid = |t: &TargetInfo| t.kind == k && target_filter(ctx, t);
            let any = m.brain_ref().mem.find_closest_visible(ctx, e, valid).is_some();
            if !self_filter(m, e, ctx) || !any {
                return false;
            }
            let closest = m
                .brain_ref()
                .mem
                .find_closest_visible(ctx, e, |t| dist_sqr(t.pos, e.pos) <= range_sqr && t.kind == k && target_filter(ctx, t));
            if let Some(t) = closest {
                let st = m.brain();
                st.mem.set(target_mem, MemVal::Entity(t.id));
                st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(t.id, true)));
                st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_entity(t.id, speed, stop)));
            }
            true
        },
    )
}

/// vanilla `SetLookAndInteract.create(type, interactionRange)`
pub fn set_look_and_interact<T: BrainMob>(kind: &'static str, range: i32) -> Box<dyn Behavior<T>> {
    let k = crate::entity::types::kind(kind);
    let r2 = (range * range) as f64;
    OneShot::new(
        "SetLookAndInteract",
        &[registered(Mem::LookTarget), absent(Mem::InteractionTarget), present(Mem::NearestVisibleLivingEntities)],
        move |m: &mut T, e, ctx, _t| {
            let Some(t) = m.brain_ref().mem.find_closest_visible(ctx, e, |t| dist_sqr(t.pos, e.pos) <= r2 && t.kind == k) else {
                return false;
            };
            let st = m.brain();
            st.mem.set(Mem::InteractionTarget, MemVal::Entity(t.id));
            st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(t.id, true)));
            true
        },
    )
}

/// vanilla `GoToWantedItem.create(speed, interruptOngoingWalk, maxDistToWalk)`
pub fn go_to_wanted_item<T: BrainMob>(speed: f32, interrupt: bool, max_dist: i32) -> Box<dyn Behavior<T>> {
    let walk = if interrupt { registered(Mem::WalkTarget) } else { absent(Mem::WalkTarget) };
    OneShot::new(
        "GoToWantedItem",
        &[registered(Mem::LookTarget), walk, present(Mem::NearestVisibleWantedItem), registered(Mem::ItemPickupCooldownTicks)],
        move |m: &mut T, e, ctx, _t| {
            let Some(item) = m.brain_ref().mem.entity(Mem::NearestVisibleWantedItem) else { return false };
            let Some(h) = ctx.level.entities.handle_of_id(item) else { return false };
            let Some(ip) = ctx.level.entities.get(h).map(|x| x.base.pos) else { return false };
            let cooldown = m.brain_ref().mem.has(Mem::ItemPickupCooldownTicks);
            // vanilla item.closerThan(body, maxDist): distanceToSqr < maxDist²
            let close = dist_sqr(ip, e.pos) < (max_dist * max_dist) as f64;
            let border = ctx.level.border_box().is_within_bounds(ip.x.floor() + 0.5, ip.z.floor() + 0.5, 0.0);
            if !cooldown && close && border && m.ai().can_pick_up_loot {
                let st = m.brain();
                st.mem.set(Mem::LookTarget, MemVal::Look(Tracker::entity(item, true)));
                st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_entity(item, speed, 0)));
                return true;
            }
            false
        },
    )
}

/// vanilla `InteractWithDoor.create()`: opens doors on the path, closes the ones passed.
pub fn interact_with_door<T: BrainMob>() -> Box<dyn Behavior<T>> {
    let mut last_node: Option<BlockPos> = None;
    let mut cooldown = 0i32;
    OneShot::new(
        "InteractWithDoor",
        &[present(Mem::Path), registered(Mem::DoorsToClose), registered(Mem::NearestLivingEntities)],
        move |m: &mut T, e, ctx, _t| {
            let Some(MemVal::Path(serial)) = m.brain_ref().mem.get(Mem::Path).cloned() else { return false };
            let Some(path) = m.ai().nav.path_by_serial(serial).cloned() else { return false };
            if path.not_started() || path.is_done() {
                return false;
            }
            let next = path.next_node_pos();
            if last_node == Some(next) {
                cooldown = 20;
            } else {
                cooldown -= 1;
                if cooldown > 0 {
                    return false;
                }
            }
            last_node = Some(next);
            let from = path.node_pos(path.next - 1);
            let dim = ctx.level.dim.name.clone();
            let mut doors: Option<Vec<GlobalPos>> = match m.brain_ref().mem.get(Mem::DoorsToClose) {
                Some(MemVal::GlobalPosSet(v)) => Some(v.clone()),
                _ => None,
            };
            let interactable = |s: mc_data::BlockState| {
                crate::block::tags::state_has(s, "minecraft:mob_interactable_doors")
                    && crate::block::registry::is_instance(s.block(), "DoorBlock")
            };
            let fs = ctx.block_state(from);
            if interactable(fs) {
                if fs.get("open") != Some("true") {
                    set_door_open(ctx, fs, from, true);
                }
                remember_door(&mut doors, &dim, from);
            }
            let ts = ctx.block_state(next);
            if interactable(ts) && ts.get("open") != Some("true") {
                set_door_open(ctx, ts, next, true);
                remember_door(&mut doors, &dim, next);
            }
            if let Some(mut set) = doors {
                let nearest = m
                    .brain_ref()
                    .mem
                    .get(Mem::NearestLivingEntities)
                    .map(|_| m.brain_ref().mem.entities(Mem::NearestLivingEntities).to_vec());
                close_doors_passed(ctx, e, Some(from), Some(next), &mut set, nearest.as_deref());
                m.brain().mem.set(Mem::DoorsToClose, MemVal::GlobalPosSet(set));
            }
            true
        },
    )
}

/// vanilla `DoorBlock.setOpen(entity, level, state, pos, open)`: flags 10, open/close sound
/// with the level-random pitch (game events have no listeners in mcrs).
pub fn set_door_open(ctx: &mut Ctx, state: mc_data::BlockState, pos: BlockPos, open: bool) {
    if !crate::block::registry::is_instance(state.block(), "DoorBlock") || state.bool_prop("open") == open {
        return;
    }
    let flags = crate::block::flags::UPDATE_CLIENTS | crate::block::flags::UPDATE_IMMEDIATE;
    ctx.set_block(pos, state.with_bool("open", open), flags);
    let pitch = crate::block::behaviours::random_pitch(ctx);
    if let Some((o, c, _)) = crate::block::behaviours::interaction_sounds(state) {
        ctx.play_block_sound(None, pos, if open { o } else { c }, crate::game::ctx::sound_source::BLOCKS, 1.0, pitch);
    }
}

fn remember_door(doors: &mut Option<Vec<GlobalPos>>, dim: &str, pos: BlockPos) {
    let g = GlobalPos::new(dim, pos);
    let v = doors.get_or_insert_with(Vec::new);
    if !v.contains(&g) {
        v.push(g);
    }
}

/// vanilla `InteractWithDoor.closeDoorsThatIHaveOpenedOrPassedThrough`
pub fn close_doors_passed(
    ctx: &mut Ctx,
    e: &EntityBase,
    from: Option<BlockPos>,
    to: Option<BlockPos>,
    doors: &mut Vec<GlobalPos>,
    nearest: Option<&[i32]>,
) {
    let dim = ctx.level.dim.name.clone();
    let mut keep = Vec::new();
    for g in std::mem::take(doors) {
        let p = g.pos;
        if from == Some(p) || to == Some(p) {
            keep.push(g);
            continue;
        }
        // vanilla isDoorTooFarAway: other dimension or not within 3 blocks of the centre
        if g.dimension != dim || !memory::closer_to_center_than(p, e.pos, 3.0) {
            continue;
        }
        let s = ctx.block_state(p);
        if !(crate::block::tags::state_has(s, "minecraft:mob_interactable_doors")
            && crate::block::registry::is_instance(s.block(), "DoorBlock"))
        {
            continue;
        }
        if s.get("open") != Some("true") {
            continue;
        }
        if others_coming_through(ctx, e, p, nearest) {
            continue;
        }
        set_door_open(ctx, s, p, false);
    }
    *doors = keep;
}

/// vanilla areOtherMobsComingThroughDoor (same type, within 2 blocks, PATH through the door)
fn others_coming_through(ctx: &Ctx, e: &EntityBase, door: BlockPos, nearest: Option<&[i32]>) -> bool {
    let Some(list) = nearest else { return false };
    for id in list {
        let Some(h) = ctx.level.entities.handle_of_id(*id) else { continue };
        let Some(o) = ctx.level.entities.get(h) else { continue };
        if o.base.kind != e.kind || !memory::closer_to_center_than(door, o.base.pos, 2.0) {
            continue;
        }
        if let Some(true) = o.logic.mob().map(|mob| mob_coming_through(o.logic.as_ref(), mob, door)) {
            return true;
        }
    }
    false
}

fn mob_coming_through(logic: &dyn crate::entity::EntityLogic, mob: &crate::entity::ai::Mob, door: BlockPos) -> bool {
    let Some(serial) = logic.brain_path_serial() else { return false };
    let Some(path) = mob.nav.path_by_serial(serial) else { return false };
    if path.is_done() || path.next == 0 {
        return false;
    }
    door == path.node_pos(path.next - 1) || door == path.next_node_pos()
}

// ---- walking away / strolls ----------------------------------------------------------------------

/// vanilla `SetWalkTargetAwayFrom.entity(memory, speed, desiredDistance, interrupt)`
pub fn walk_away_from_entity<T: BrainMob>(from: Mem, speed: f32, desired: i32, interrupt: bool) -> Box<dyn Behavior<T>> {
    OneShot::new("SetWalkTargetAwayFrom", &[registered(Mem::WalkTarget), present(from)], move |m: &mut T, e, ctx, _t| {
        let target = m.brain_ref().mem.walk().cloned();
        if target.is_some() && !interrupt {
            return false;
        }
        let Some(id) = m.brain_ref().mem.entity(from) else { return false };
        let Some(avoid) = sensing::info(ctx, id).map(|t| t.pos) else { return false };
        // vanilla bodyPosition.closerThan(avoid, desired)
        if dist_sqr(e.pos, avoid) >= (desired * desired) as f64 {
            return false;
        }
        if let Some(t) = &target
            && t.speed == speed
            && let Some(tp) = t.target.current_position(ctx)
        {
            let cur = crate::physics::vec::sub(tp, e.pos);
            let away = crate::physics::vec::sub(avoid, e.pos);
            if cur.x * away.x + cur.y * away.y + cur.z * away.z < 0.0 {
                return false;
            }
        }
        let w = m.walk_weight();
        for _ in 0..10 {
            if let Some(p) = random_pos::land_pos_away(e, m.ai(), ctx, 16.0, 16.0, 7, avoid, &w) {
                m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_vec(p, speed, 0)));
                return true;
            }
        }
        true
    })
}

/// vanilla `BehaviorUtils.findSectionClosestToVillage(level, center, radius)`
pub fn section_closest_to_village(ctx: &mut Ctx, c: (i32, i32, i32), radius: i32) -> (i32, i32, i32) {
    let base = poi::sections_to_village(ctx, c.0, c.1, c.2);
    let mut best: Option<((i32, i32, i32), i32)> = None;
    // vanilla SectionPos.cube(center, radius): betweenClosed order (x fastest, then y, then z)
    for z in c.2 - radius..=c.2 + radius {
        for y in c.1 - radius..=c.1 + radius {
            for x in c.0 - radius..=c.0 + radius {
                let d = poi::sections_to_village(ctx, x, y, z);
                if d < base && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some(((x, y, z), d));
                }
            }
        }
    }
    best.map(|(s, _)| s).unwrap_or(c)
}

/// vanilla `VillageBoundRandomStroll.create(speed, maxXzDist = 10, maxYDist = 7)`
pub fn village_bound_random_stroll<T: BrainMob>(speed: f32, xz: i32, y: i32) -> Box<dyn Behavior<T>> {
    OneShot::new("VillageBoundRandomStroll", &[absent(Mem::WalkTarget)], move |m: &mut T, e, ctx, _t| {
        let bp = e.block_position();
        let sec = (bp.x >> 4, bp.y >> 4, bp.z >> 4);
        let w = m.walk_weight();
        let land = if !poi::is_village(ctx, bp) {
            let best = section_closest_to_village(ctx, sec, 2);
            if best != sec {
                let center = Vec3::new(best.0 as f64 * 16.0 + 8.0, best.1 as f64 * 16.0 + 8.0, best.2 as f64 * 16.0 + 8.0);
                // vanilla Vec3.atBottomCenterOf(sectionPos.center()): center block (x+8, y+8, z+8) + 0.5
                let towards = Vec3::new(center.x + 0.5, center.y, center.z + 0.5);
                random_pos::default_pos_towards(e, m.ai(), ctx, xz, y, towards, 1.5707963705062866, &w)
            } else {
                random_pos::land_pos(e, m.ai(), ctx, xz, y, &w)
            }
        } else {
            random_pos::land_pos(e, m.ai(), ctx, xz, y, &w)
        };
        m.brain().mem.set_opt(Mem::WalkTarget, land.map(|p| MemVal::Walk(WalkTarget::to_vec(p, speed, 0))));
        true
    })
}

/// vanilla `StrollAroundPoi.create(memory, speed, maxDistanceFromPoi)`
pub fn stroll_around_poi<T: BrainMob>(mem: Mem, speed: f32, max_dist: i32) -> Box<OneShot<T>> {
    let mut next_ok = 0i64;
    OneShot::new("StrollAroundPoi", &[registered(Mem::WalkTarget), present(mem)], move |m: &mut T, e, ctx, t| {
        let Some(g) = m.brain_ref().mem.global_pos(mem).cloned() else { return false };
        if g.dimension != ctx.level.dim.name || !memory::closer_to_center_than(g.pos, e.pos, max_dist as f64) {
            return false;
        }
        if t <= next_ok {
            return true;
        }
        let w = m.walk_weight();
        let land = random_pos::land_pos(e, m.ai(), ctx, 8, 6, &w);
        m.brain().mem.set_opt(Mem::WalkTarget, land.map(|p| MemVal::Walk(WalkTarget::to_vec(p, speed, 1))));
        next_ok = t + 180;
        true
    })
}

/// vanilla `StrollToPoi.create(memory, speed, closeEnough, maxDistanceFromPoi)`
pub fn stroll_to_poi<T: BrainMob>(mem: Mem, speed: f32, close: i32, max_dist: i32) -> Box<dyn Behavior<T>> {
    let mut next_ok = 0i64;
    OneShot::new("StrollToPoi", &[registered(Mem::WalkTarget), present(mem)], move |m: &mut T, e, ctx, t| {
        let Some(g) = m.brain_ref().mem.global_pos(mem).cloned() else { return false };
        if g.dimension != ctx.level.dim.name || !memory::closer_to_center_than(g.pos, e.pos, max_dist as f64) {
            return false;
        }
        if t <= next_ok {
            return true;
        }
        m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(g.pos, speed, close)));
        next_ok = t + 80;
        true
    })
}

/// vanilla `StrollToPoiList.create(listMemory, speed, closeEnough, maxDistance, mustBeCloseTo)`
pub fn stroll_to_poi_list<T: BrainMob>(list: Mem, speed: f32, close: i32, max_dist: i32, must_be_close: Mem) -> Box<dyn Behavior<T>> {
    let mut next_ok = 0i64;
    OneShot::new("StrollToPoiList", &[registered(Mem::WalkTarget), present(list), present(must_be_close)], move |m: &mut T, e, ctx, t| {
        let v = m.brain_ref().mem.global_pos_list(list).to_vec();
        let Some(stay) = m.brain_ref().mem.global_pos(must_be_close).cloned() else { return false };
        if v.is_empty() {
            return false;
        }
        let target = v[ctx.level.random.next_int_bound(v.len() as i32) as usize].clone();
        if ctx.level.dim.name != target.dimension || !memory::closer_to_center_than(stay.pos, e.pos, max_dist as f64) {
            return false;
        }
        if t > next_ok {
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(target.pos, speed, close)));
            next_ok = t + 100;
        }
        true
    })
}

// ---- POIs ---------------------------------------------------------------------------------------

/// vanilla `AcquirePoi.JitteredLinearRetry`
struct Retry {
    previous: i64,
    next: i64,
    delay: i32,
}

impl Retry {
    fn new(ctx: &mut Ctx, t: i64) -> Retry {
        let mut r = Retry { previous: 0, next: 0, delay: 0 };
        r.mark(ctx, t);
        r
    }
    fn mark(&mut self, ctx: &mut Ctx, t: i64) {
        self.previous = t;
        let suggested = self.delay + ctx.level.random.next_int_bound(40) + 40;
        self.delay = suggested.min(400);
        self.next = t + self.delay as i64;
    }
    fn still_valid(&self, t: i64) -> bool {
        t - self.previous < 400
    }
}

/// vanilla `AcquirePoi.create(poiType, memoryToValidate, memoryToAcquire, onlyIfAdult,
/// onPoiAcquisitionEvent, validPoi)`
#[allow(clippy::too_many_arguments)]
pub fn acquire_poi<T: BrainMob>(
    pred: impl Fn(&mut Ctx, &T, u8) -> bool + Send + Sync + 'static,
    validate: Mem,
    acquire: Mem,
    only_adult: bool,
    event: Option<i8>,
    valid: impl Fn(&Ctx, BlockPos) -> bool + Send + 'static,
) -> Box<dyn Behavior<T>> {
    let mut next_start = 0i64;
    let mut cache: Vec<(i64, Retry)> = Vec::new();
    let mut conds = vec![absent(acquire)];
    if validate != acquire {
        // vanilla wraps the OneShot in a second builder checking the validated memory first
        conds.insert(0, absent(validate));
    }
    let pred = std::sync::Arc::new(pred);
    OneShot::new("AcquirePoi", &conds, move |m: &mut T, e, ctx, t| {
        if only_adult && m.is_baby(e) {
            return false;
        }
        if next_start == 0 {
            next_start = ctx.game_time() + ctx.level.random.next_int_bound(20) as i64;
            return false;
        }
        if ctx.game_time() < next_start {
            return false;
        }
        next_start = t + 20 + ctx.level.random.next_int_bound(20) as i64;
        cache.retain(|(_, r)| r.still_valid(t));
        let center = e.block_position();
        let p2 = pred.clone();
        let mob: &T = m;
        // the POI type predicate may need the mob (profession); evaluate it per type up front
        let mut allowed = [false; poi::types::COUNT];
        for (ti, a) in allowed.iter_mut().enumerate() {
            *a = p2(ctx, mob, ti as u8);
        }
        let mut attempts: Vec<i64> = Vec::new();
        let list = poi::find_all_closest_first_with_type(
            ctx,
            |ty| allowed[ty as usize],
            center,
            48,
            poi::Occupancy::HasSpace,
            |p| {
                let key = poi::pos_key(p);
                match cache.iter().find(|(k, _)| *k == key) {
                    None => true,
                    Some((_, r)) => {
                        if t < r.next {
                            false
                        } else {
                            attempts.push(key);
                            true
                        }
                    }
                }
            },
        );
        for key in attempts {
            if let Some((_, r)) = cache.iter_mut().find(|(k, _)| *k == key) {
                r.mark(ctx, t);
            }
        }
        let pois: Vec<(u8, BlockPos)> = list.into_iter().take(5).filter(|(_, p)| valid(ctx, *p)).collect();
        let path = find_path_to_pois(m, e, ctx, &pois);
        if let Some(path) = path.filter(|p| p.can_reach()) {
            let target = path.target;
            if poi::get_type(ctx, target).is_some() {
                let allowed2 = allowed;
                poi::take_at(ctx, |ty| allowed2[ty as usize], target);
                let dim = ctx.level.dim.name.clone();
                m.brain().mem.set(acquire, MemVal::GlobalPos(GlobalPos::new(&dim, target)));
                if let Some(ev) = event {
                    crate::combat::packets::broadcast_entity_event(e, ev);
                }
                cache.clear();
            }
            return true;
        }
        for (_, p) in &pois {
            let key = poi::pos_key(*p);
            if !cache.iter().any(|(k, _)| *k == key) {
                let r = Retry::new(ctx, t);
                cache.push((key, r));
            }
        }
        true
    })
}

/// vanilla `ValidateNearbyPoi.create(poiType, memory)`
pub fn validate_nearby_poi<T: BrainMob>(pred: impl Fn(&T, u8) -> bool + Send + 'static, mem: Mem) -> Box<dyn Behavior<T>> {
    OneShot::new("ValidateNearbyPoi", &[present(mem)], move |m: &mut T, e, ctx, _t| {
        let Some(g) = m.brain_ref().mem.global_pos(mem).cloned() else { return false };
        let pos = g.pos;
        if ctx.level.dim.name != g.dimension || !memory::closer_to_center_than(pos, e.pos, 16.0) {
            return false;
        }
        let ok = poi::get_type(ctx, pos).is_some_and(|t| pred(m, t));
        if !ok {
            m.brain().mem.erase(mem);
            return true;
        }
        if bed_is_occupied(ctx, pos, e) {
            m.brain().mem.erase(mem);
            if !bed_is_occupied_by_villager(ctx, pos) {
                poi::release(ctx, pos);
            }
        }
        true
    })
}

fn bed_is_occupied(ctx: &Ctx, pos: BlockPos, e: &EntityBase) -> bool {
    let s = ctx.block_state(pos);
    crate::block::tags::state_has(s, "minecraft:villagers_can_sleep_on_bed")
        && s.get("occupied") == Some("true")
        && !crate::entity::living::sleep::is_sleeping(e)
}

/// vanilla bedIsOccupiedByVillager: a sleeping villager whose box intersects the block
fn bed_is_occupied_by_villager(ctx: &Ctx, pos: BlockPos) -> bool {
    let villager = crate::entity::types::kind("minecraft:villager");
    let area =
        crate::physics::Aabb::new(pos.x as f64, pos.y as f64, pos.z as f64, pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0);
    let mut found = false;
    ctx.level.entities.query(&area, |_, x| {
        if x.base.kind == villager && x.base.bb().intersects(&area) && crate::entity::living::sleep::is_sleeping(&x.base) {
            found = true;
            return false;
        }
        true
    });
    found
}

/// vanilla `SetClosestHomeAsWalkTarget.create(speed)`
pub fn set_closest_home_as_walk_target<T: BrainMob>(speed: f32) -> Box<dyn Behavior<T>> {
    let mut cache: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    let mut last_update = 0i64;
    OneShot::new("SetClosestHomeAsWalkTarget", &[absent(Mem::WalkTarget), absent(Mem::Home)], move |m: &mut T, e, ctx, _t| {
        if ctx.game_time() - last_update < 20 {
            return false;
        }
        let center = e.block_position();
        let closest = poi::find_closest(ctx, |t| t == poi::types::HOME, center, 48, poi::Occupancy::Any);
        match closest {
            Some(c) if memory::dist_sqr(c, center) > 4.0 => {}
            _ => return false,
        }
        let mut tried = 0;
        last_update = ctx.game_time() + ctx.level.random.next_int_bound(20) as i64;
        let lu = last_update;
        let pois = poi::find_all_with_type(
            ctx,
            |t| t == poi::types::HOME,
            center,
            48,
            poi::Occupancy::Any,
            |p| {
                let key = poi::pos_key(p);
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
        let path = find_path_to_pois(m, e, ctx, &pois);
        match path {
            Some(p) if p.can_reach() => {
                let target = p.target;
                if poi::get_type(ctx, target).is_some() {
                    m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(target, speed, 1)));
                }
                true
            }
            _ => {
                if tried < 5 {
                    cache.retain(|_, v| *v >= lu);
                }
                true
            }
        }
    })
}

/// vanilla `LocateHidingPlace.create(radius, speed, closeEnoughDist)`
pub fn locate_hiding_place<T: BrainMob>(radius: i32, speed: f32, close: i32) -> Box<OneShot<T>> {
    OneShot::new(
        "LocateHidingPlace",
        &[
            absent(Mem::WalkTarget),
            registered(Mem::Home),
            registered(Mem::HidingPlace),
            registered(Mem::Path),
            registered(Mem::LookTarget),
            registered(Mem::BreedTarget),
            registered(Mem::InteractionTarget),
        ],
        move |m: &mut T, e, ctx, _t| {
            let center = e.block_position();
            let near = poi::find(ctx, |t| t == poi::types::HOME, |_| true, center, close + 1, poi::Occupancy::Any)
                .filter(|p| memory::closer_to_center_than(*p, e.pos, close as f64));
            let pos = match near {
                Some(p) => Some(p),
                None => {
                    let mut r = std::mem::replace(&mut e.liv().random, mc_worldgen::random::LegacyRandom::new(0));
                    let got = poi::get_random(ctx, |t| t == poi::types::HOME, |_| true, poi::Occupancy::Any, center, radius, &mut r);
                    e.liv().random = r;
                    got.or_else(|| m.brain_ref().mem.global_pos(Mem::Home).map(|g| g.pos))
                }
            };
            if let Some(pos) = pos {
                let dim = ctx.level.dim.name.clone();
                let st = m.brain();
                st.mem.erase(Mem::Path);
                st.mem.erase(Mem::LookTarget);
                st.mem.erase(Mem::BreedTarget);
                st.mem.erase(Mem::InteractionTarget);
                st.mem.set(Mem::HidingPlace, MemVal::GlobalPos(GlobalPos::new(&dim, pos)));
                if !memory::closer_to_center_than(pos, e.pos, close as f64) {
                    st.mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(pos, speed, close)));
                }
            }
            true
        },
    )
}

/// vanilla `SetHiddenState.create(seconds, closeEnoughDist)`
pub fn set_hidden_state<T: BrainMob>(seconds: i32, close: i32) -> Box<dyn Behavior<T>> {
    let stay = seconds * 20;
    let mut hidden = 0i32;
    OneShot::new("SetHiddenState", &[present(Mem::HidingPlace), present(Mem::HeardBellTime)], move |m: &mut T, e, ctx, t| {
        let triggered = m.brain_ref().mem.long(Mem::HeardBellTime).unwrap_or(0);
        let timed_out = triggered + 300 <= t;
        if hidden > stay || timed_out {
            m.brain().mem.erase(Mem::HeardBellTime);
            m.brain().mem.erase(Mem::HidingPlace);
            m.brain().update_activity_from_schedule(ctx);
            hidden = 0;
            return true;
        }
        let Some(hp) = m.brain_ref().mem.global_pos(Mem::HidingPlace).map(|g| g.pos) else { return true };
        if memory::block_closer_than(hp, e.block_position(), close as f64) {
            hidden += 1;
        }
        true
    })
}

// ---- schedule / sleep / misc ----------------------------------------------------------------------

/// vanilla `UpdateActivityFromSchedule.create()`
pub fn update_activity_from_schedule<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("UpdateActivityFromSchedule", &[], |m: &mut T, _e, ctx, _t| {
        m.brain().update_activity_from_schedule(ctx);
        true
    })
}

/// vanilla `WakeUp.create()`
pub fn wake_up<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("WakeUp", &[], |m: &mut T, e, ctx, _t| {
        if m.brain_ref().is_active(Activity::Rest) || !crate::entity::living::sleep::is_sleeping(e) {
            return false;
        }
        m.stop_sleeping(e, ctx);
        true
    })
}

/// vanilla `ReactToBell.create()` (no raids in mcrs: always the HIDE activity)
pub fn react_to_bell<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("ReactToBell", &[present(Mem::HeardBellTime)], |m: &mut T, _e, _ctx, _t| {
        // vanilla: level.getRaidAt(pos) == null → setActiveActivityIfPossible(HIDE)
        m.brain().set_active_activity_if_possible(Activity::Hide);
        true
    })
}

/// vanilla `SetRaidStatus.create()` (raids are not simulated: only the random draw happens)
pub fn set_raid_status<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("SetRaidStatus", &[], |_m: &mut T, _e, ctx, _t| ctx.level.random.next_int_bound(20) == 0)
}

/// vanilla `ResetRaidStatus.create()` (no raid → default IDLE + schedule)
pub fn reset_raid_status<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("ResetRaidStatus", &[], |m: &mut T, _e, ctx, _t| {
        if ctx.level.random.next_int_bound(20) != 0 {
            return false;
        }
        let st = m.brain();
        st.set_default_activity(Activity::Idle);
        st.update_activity_from_schedule(ctx);
        true
    })
}

/// vanilla `SleepInBed`
pub struct SleepInBed {
    next_ok: i64,
}

impl SleepInBed {
    pub fn new<T: BrainMob>() -> Box<dyn Behavior<T>> {
        Timed::new::<T>(SleepInBed { next_ok: 0 })
    }
}

impl<T: BrainMob> Task<T> for SleepInBed {
    fn name(&self) -> &'static str {
        "SleepInBed"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![
            present(Mem::Home),
            registered(Mem::LastWoken),
            registered(Mem::LastSlept),
            registered(Mem::WalkTarget),
            registered(Mem::CantReachWalkTargetSince),
        ]
    }
    fn never_times_out(&self) -> bool {
        true
    }
    fn check_extra(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if e.vehicle.is_some() {
            return false;
        }
        let Some(home) = m.brain_ref().mem.global_pos(Mem::Home).cloned() else { return false };
        if ctx.level.dim.name != home.dimension {
            return false;
        }
        if let Some(w) = m.brain_ref().mem.long(Mem::LastWoken) {
            let since = ctx.game_time() - w;
            if since > 0 && since < 100 {
                return false;
            }
        }
        let s = ctx.block_state(home.pos);
        memory::closer_to_center_than(home.pos, e.pos, 2.0)
            && crate::block::tags::state_has(s, "minecraft:villagers_can_sleep_on_bed")
            && s.get("occupied") != Some("true")
    }
    fn can_still_use(&mut self, m: &mut T, e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) -> bool {
        let Some(home) = m.brain_ref().mem.global_pos(Mem::Home).cloned() else { return false };
        m.brain_ref().is_active(Activity::Rest) && e.pos.y > home.pos.y as f64 + 0.4 && memory::closer_to_center_than(home.pos, e.pos, 1.14)
    }
    fn start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        if time <= self.next_ok {
            return;
        }
        if let Some(MemVal::GlobalPosSet(doors)) = m.brain_ref().mem.get(Mem::DoorsToClose).cloned() {
            let mut doors = doors;
            let nearest =
                m.brain_ref().mem.get(Mem::NearestLivingEntities).map(|_| m.brain_ref().mem.entities(Mem::NearestLivingEntities).to_vec());
            close_doors_passed(ctx, e, None, None, &mut doors, nearest.as_deref());
            m.brain().mem.set(Mem::DoorsToClose, MemVal::GlobalPosSet(doors));
        }
        let Some(home) = m.brain_ref().mem.global_pos(Mem::Home).map(|g| g.pos) else { return };
        if crate::entity::living::sleep::start_sleeping(e, ctx, home) {
            m.brain().mem.set(Mem::LastSlept, MemVal::Long(time));
        }
        m.brain().mem.erase(Mem::WalkTarget);
        m.brain().mem.erase(Mem::CantReachWalkTargetSince);
    }
    fn stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        if crate::entity::living::sleep::is_sleeping(e) {
            m.stop_sleeping(e, ctx);
            self.next_ok = time + 40;
        }
    }
}

/// vanilla `InsideBrownianWalk.create(speed)`
pub fn inside_brownian_walk<T: BrainMob>(speed: f32) -> Box<dyn Behavior<T>> {
    OneShot::new("InsideBrownianWalk", &[absent(Mem::WalkTarget)], move |m: &mut T, e, ctx, _t| {
        let bp = e.block_position();
        if ctx.level.can_see_sky(bp) {
            return false;
        }
        let mut poses = Vec::with_capacity(27);
        // BlockPos.betweenClosedStream order: x fastest, then y, then z
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    poses.push(BlockPos::new(bp.x + dx, bp.y + dy, bp.z + dz));
                }
            }
        }
        // vanilla Collections.shuffle(list): java.util.Random (a fresh unseeded one)
        java_collections_shuffle(&mut poses);
        let bb = e.bb();
        let free = crate::entity::motion::no_collision(e, ctx, &bb);
        let found = poses.into_iter().find(|p| !ctx.level.can_see_sky(*p) && loaded_and_can_stand_on(ctx, *p, e) && free);
        if let Some(t) = found {
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(t, speed, 0)));
        }
        true
    })
}

/// vanilla `Collections.shuffle(list)` with its own `java.util.Random`.
fn java_collections_shuffle<U>(v: &mut [U]) {
    let mut r = mc_worldgen::random::LegacyRandom::new(rand::random());
    for i in (1..v.len()).rev() {
        let j = r.next_int_bound((i + 1) as i32) as usize;
        v.swap(i, j);
    }
}

/// vanilla `Level.loadedAndEntityCanStandOn(pos, entity)`: loaded and the block's top face is
/// sturdy for the entity (`isFaceSturdy(UP)` approximated by the collision shape's top).
fn loaded_and_can_stand_on(ctx: &Ctx, pos: BlockPos, _e: &EntityBase) -> bool {
    ctx.is_loaded(pos) && crate::block::shapes::is_face_sturdy(ctx.block_state(pos), pos, mc_protocol::types::Direction::Up)
}

/// vanilla `GoToClosestVillage.create(speed, closeEnough)`
pub fn go_to_closest_village<T: BrainMob>(speed: f32, close: i32) -> Box<dyn Behavior<T>> {
    OneShot::new("GoToClosestVillage", &[absent(Mem::WalkTarget)], move |m: &mut T, e, ctx, _t| {
        let bp = e.block_position();
        if poi::is_village(ctx, bp) {
            return false;
        }
        let here = poi::sections_to_village(ctx, bp.x >> 4, bp.y >> 4, bp.z >> 4);
        // pre-compute the village distances the weight function needs (read-only during the draw)
        let mut target = None;
        for _ in 0..5 {
            let candidates = village_weights(ctx, bp, 15, 7);
            let w = move |_c: &Ctx, p: BlockPos| -> f64 {
                -(candidates.iter().find(|(k, _)| *k == (p.x >> 4, p.y >> 4, p.z >> 4)).map(|(_, d)| *d).unwrap_or(7) as f64)
            };
            if let Some(land) = random_pos::land_pos(e, m.ai(), ctx, 15, 7, &w) {
                let lp = memory::containing(land);
                let d = poi::sections_to_village(ctx, lp.x >> 4, lp.y >> 4, lp.z >> 4);
                if d < here {
                    target = Some(land);
                    break;
                }
                if d == here {
                    target = Some(land);
                }
            }
        }
        if let Some(t) = target {
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_vec(t, speed, close)));
        }
        true
    })
}

/// sectionsToVillage for every section a land position within (h, v) of `bp` can fall in
fn village_weights(ctx: &mut Ctx, bp: BlockPos, h: i32, v: i32) -> Vec<((i32, i32, i32), i32)> {
    let mut out = Vec::new();
    for sx in ((bp.x - h - 1) >> 4)..=((bp.x + h + 1) >> 4) {
        for sy in ((bp.y - v - 10) >> 4)..=((bp.y + v + 10) >> 4) {
            for sz in ((bp.z - h - 1) >> 4)..=((bp.z + h + 1) >> 4) {
                let d = poi::sections_to_village(ctx, sx, sy, sz);
                out.push(((sx, sy, sz), d));
            }
        }
    }
    out
}

/// vanilla `MoveToSkySeeingSpot.create(speed)`
pub fn move_to_sky_seeing_spot<T: BrainMob>(speed: f32) -> Box<OneShot<T>> {
    OneShot::new("MoveToSkySeeingSpot", &[absent(Mem::WalkTarget)], move |m: &mut T, e, ctx, _t| {
        let bp = e.block_position();
        if ctx.level.can_see_sky(bp) {
            return false;
        }
        let mut found = None;
        for _ in 0..10 {
            let r = &mut e.liv().random;
            let p = BlockPos::new(bp.x + r.next_int_bound(20) - 10, bp.y + r.next_int_bound(6) - 3, bp.z + r.next_int_bound(20) - 10);
            if has_no_blocks_above(ctx, e, p) {
                found = Some(memory::bottom_center(p));
                break;
            }
        }
        if let Some(p) = found {
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_vec(p, speed, 0)));
        }
        true
    })
}

/// vanilla `MoveToSkySeeingSpot.hasNoBlocksAbove`
pub fn has_no_blocks_above(ctx: &Ctx, e: &EntityBase, p: BlockPos) -> bool {
    ctx.level.can_see_sky(p) && ctx.motion_blocking_height(p.x, p.z) as f64 <= e.pos.y
}

/// vanilla `RingBell.create()` (the bell's `attemptToRing` is B's bell block; rung through its
/// block event when available)
pub fn ring_bell<T: BrainMob>() -> Box<dyn Behavior<T>> {
    OneShot::new("RingBell", &[present(Mem::MeetingPoint)], |m: &mut T, e, ctx, _t| {
        if ctx.level.random.next_float() <= 0.95 {
            return false;
        }
        let Some(pos) = m.brain_ref().mem.global_pos(Mem::MeetingPoint).map(|g| g.pos) else { return true };
        if memory::block_closer_than(pos, e.block_position(), 3.0) && ctx.block_state(pos).block().name() == "minecraft:bell" {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: BellBlock.attemptToRing from a villager (pre-raid bell ringing)"));
        }
        true
    })
}

/// vanilla `Swim(chance)` (fluid tag `#entity_floatable` or lava)
pub struct Swim {
    chance: f32,
}

impl Swim {
    pub fn new<T: BrainMob>(chance: f32) -> Box<dyn Behavior<T>> {
        Timed::new::<T>(Swim { chance })
    }
    fn should(e: &EntityBase) -> bool {
        let Some(l) = e.living.as_deref() else { return false };
        let threshold = crate::entity::living::travel::fluid_jump_threshold(e);
        use crate::entity::living::fluid::Fluid;
        l.fluid.height(Fluid::Water) > threshold || l.fluid.in_fluid(Fluid::Lava)
    }
}

impl<T: BrainMob> Task<T> for Swim {
    fn name(&self) -> &'static str {
        "Swim"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        Vec::new()
    }
    fn check_extra(&mut self, _m: &mut T, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        Self::should(e)
    }
    fn can_still_use(&mut self, _m: &mut T, e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) -> bool {
        Self::should(e)
    }
    fn tick(&mut self, m: &mut T, e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        if e.liv().random.next_float() < self.chance {
            m.ai_mut().jump = true;
        }
    }
}

/// vanilla `JumpOnBed(speed)` (babies)
pub struct JumpOnBed {
    speed: f32,
    target: Option<BlockPos>,
    time_to_reach: i32,
    jumps: i32,
    cooldown: i32,
}

impl JumpOnBed {
    pub fn new<T: BrainMob>(speed: f32) -> Box<dyn Behavior<T>> {
        Timed::new::<T>(JumpOnBed { speed, target: None, time_to_reach: 0, jumps: 0, cooldown: 0 })
    }
    fn jumpable(ctx: &Ctx, p: BlockPos) -> bool {
        crate::block::tags::state_has(ctx.block_state(p), "minecraft:villager_babies_can_jump_on_bed")
    }
    fn on_or_over(ctx: &Ctx, e: &EntityBase) -> bool {
        let p = e.block_position();
        Self::jumpable(ctx, p) || Self::jumpable(ctx, BlockPos::new(p.x, p.y - 1, p.z))
    }
}

impl<T: BrainMob> Task<T> for JumpOnBed {
    fn name(&self) -> &'static str {
        "JumpOnBed"
    }
    fn entry(&self) -> Vec<(Mem, Cond)> {
        vec![present(Mem::NearestBed), absent(Mem::WalkTarget)]
    }
    fn never_times_out(&self) -> bool {
        true
    }
    fn check_extra(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        m.is_baby(e) && (Self::on_or_over(ctx, e) || m.brain_ref().mem.pos(Mem::NearestBed).is_some())
    }
    fn start(&mut self, m: &mut T, _e: &mut EntityBase, ctx: &mut Ctx, _time: i64) {
        if let Some(bed) = m.brain_ref().mem.pos(Mem::NearestBed) {
            self.target = Some(bed);
            self.time_to_reach = 100;
            self.jumps = 3 + ctx.level.random.next_int_bound(4);
            self.cooldown = 0;
            m.brain().mem.set(Mem::WalkTarget, MemVal::Walk(WalkTarget::to_block(bed, self.speed, 0)));
        }
    }
    fn stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        self.target = None;
        self.time_to_reach = 0;
        self.jumps = 0;
        self.cooldown = 0;
    }
    fn can_still_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) -> bool {
        let Some(t) = self.target else { return false };
        let over = Self::on_or_over(ctx, e);
        m.is_baby(e) && Self::jumpable(ctx, t) && !(!over && self.time_to_reach <= 0) && !(over && self.jumps <= 0)
    }
    fn tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, _time: i64) {
        if !Self::on_or_over(ctx, e) {
            self.time_to_reach -= 1;
            return;
        }
        if self.cooldown > 0 {
            self.cooldown -= 1;
        } else if Self::jumpable(ctx, e.block_position()) {
            m.ai_mut().jump = true;
            self.jumps -= 1;
            self.cooldown = 5;
        }
    }
}
