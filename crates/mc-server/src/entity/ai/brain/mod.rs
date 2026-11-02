//! vanilla `Brain`: memories with expiry ([`memory`]), sensors ([`sensors`]), activities with
//! requirements and memories erased on exit, behaviours by priority ([`behavior`]), schedules
//! (the `villager_schedule` timeline attributes).
//!
//! Split for Rust borrows: [`BrainState`] (memories + activity state) lives in the mob and is
//! always reachable from behaviours; [`Brain`] (sensors + behaviours) is taken out of the mob
//! during its tick like `GoalSelector`.
//!
//! Iteration order is vanilla's: `availableBehaviorsByPriority` is a `TreeMap<Integer,
//! HashMap<Activity, LinkedHashSet>>`; `Activity.hashCode()` is its name's `String.hashCode()`,
//! so the per-priority activity order is the Java `HashMap` bucket order (reproduced by
//! [`activity_bucket`]), behaviours in insertion order. Sensors tick in provider order.
//!
//! OWNERSHIP: agent A2 (brain AI).

pub mod behavior;
pub mod behaviors;
pub mod memory;
pub mod sensors;

use behavior::{Behavior, Status};
use memory::{Cond, Mem, MemVal, Memories};

use crate::entity::EntityBase;
use crate::entity::ai::MobLike;
use crate::game::ctx::Ctx;

/// vanilla `Activity` (registry order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Activity {
    Core,
    Idle,
    Work,
    Play,
    Rest,
    Meet,
    Panic,
    Raid,
    PreRaid,
    Hide,
    Fight,
    Celebrate,
    AdmireItem,
    Avoid,
    Ride,
    PlayDead,
    LongJump,
    Ram,
    Tongue,
    Swim,
    LaySpawn,
    Sniff,
    Investigate,
    Roar,
    Emerge,
    Dig,
}

impl Activity {
    pub fn name(self) -> &'static str {
        match self {
            Activity::Core => "core",
            Activity::Idle => "idle",
            Activity::Work => "work",
            Activity::Play => "play",
            Activity::Rest => "rest",
            Activity::Meet => "meet",
            Activity::Panic => "panic",
            Activity::Raid => "raid",
            Activity::PreRaid => "pre_raid",
            Activity::Hide => "hide",
            Activity::Fight => "fight",
            Activity::Celebrate => "celebrate",
            Activity::AdmireItem => "admire_item",
            Activity::Avoid => "avoid",
            Activity::Ride => "ride",
            Activity::PlayDead => "play_dead",
            Activity::LongJump => "long_jump",
            Activity::Ram => "ram",
            Activity::Tongue => "tongue",
            Activity::Swim => "swim",
            Activity::LaySpawn => "lay_spawn",
            Activity::Sniff => "sniff",
            Activity::Investigate => "investigate",
            Activity::Roar => "roar",
            Activity::Emerge => "emerge",
            Activity::Dig => "dig",
        }
    }
    fn bit(self) -> u32 {
        1 << (self as u32)
    }
    /// timeline values (`minecraft:idle`, …)
    pub fn from_name(s: &str) -> Option<Activity> {
        let s = s.strip_prefix("minecraft:").unwrap_or(s);
        [
            Activity::Core,
            Activity::Idle,
            Activity::Work,
            Activity::Play,
            Activity::Rest,
            Activity::Meet,
            Activity::Panic,
            Activity::Raid,
            Activity::PreRaid,
            Activity::Hide,
            Activity::Fight,
            Activity::Celebrate,
            Activity::AdmireItem,
            Activity::Avoid,
            Activity::Ride,
        ]
        .into_iter()
        .find(|a| a.name() == s)
    }
}

/// Java `String.hashCode`
pub fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for c in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(c as i32);
    }
    h
}

/// The bucket of an activity in a default-capacity (16) `java.util.HashMap`
/// (`(h ^ (h >>> 16)) & 15`).
pub fn activity_bucket(a: Activity) -> u32 {
    let h = java_string_hash(a.name()) as u32;
    (h ^ (h >> 16)) & 15
}

/// A brain schedule (vanilla `EnvironmentAttribute<Activity>` set by `setSchedule`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// `minecraft:gameplay/villager_activity` (villager_schedule timeline, overworld clock)
    Villager,
    /// `minecraft:gameplay/baby_villager_activity`
    BabyVillager,
}

impl Schedule {
    /// vanilla KeyframeTrackSampler over the step track of `timeline/villager_schedule.json`
    /// (the timeline is in `#universal`: every dimension, overworld clock).
    pub fn activity_at(self, clock: i64) -> Activity {
        let t = clock.rem_euclid(24000);
        let keys: &[(i64, Activity)] = match self {
            Schedule::Villager => {
                &[(10, Activity::Idle), (2000, Activity::Work), (9000, Activity::Meet), (11000, Activity::Idle), (12000, Activity::Rest)]
            }
            Schedule::BabyVillager => {
                &[(10, Activity::Idle), (3000, Activity::Play), (6000, Activity::Idle), (10000, Activity::Play), (12000, Activity::Rest)]
            }
        };
        // segments (last-24000 → first), (k_i → k_i+1)…, (last → first+24000); the value is the
        // segment's start value for from <= t < to (constant lerp)
        let mut v = keys[keys.len() - 1].1;
        for (k, a) in keys {
            if t >= *k {
                v = *a;
            }
        }
        v
    }
}

/// One activity's registration (vanilla `ActivityData` as kept by the brain).
#[derive(Clone, Debug)]
pub struct ActivityReg {
    pub activity: Activity,
    pub requirements: Vec<(Mem, Cond)>,
    pub erase_on_exit: Vec<Mem>,
}

/// The always-reachable part of a brain: memories and the activity state.
#[derive(Clone, Debug, Default)]
pub struct BrainState {
    pub mem: Memories,
    pub activities: Vec<ActivityReg>,
    /// bitset of `Activity` (vanilla coreActivities / activeActivities)
    core: u32,
    active: u32,
    pub default_activity: Option<Activity>,
    pub schedule: Option<Schedule>,
    last_schedule_update: i64,
    /// set by `refresh` requests made from inside the brain tick (see [`Brain::tick`])
    pub refresh_requested: bool,
}

impl BrainState {
    /// vanilla Brain constructor tail: core = {CORE}, useDefaultActivity (IDLE)
    pub fn new() -> BrainState {
        let mut s = BrainState { last_schedule_update: -9999, ..Default::default() };
        s.core = Activity::Core.bit();
        s.default_activity = Some(Activity::Idle);
        s.use_default_activity();
        s
    }
    pub fn is_active(&self, a: Activity) -> bool {
        self.active & a.bit() != 0
    }
    pub fn active_bits(&self) -> u32 {
        self.active
    }
    pub fn set_core_activities(&mut self, acts: &[Activity]) {
        self.core = acts.iter().fold(0, |b, a| b | a.bit());
    }
    pub fn use_default_activity(&mut self) {
        let d = self.default_activity.unwrap_or(Activity::Idle);
        self.set_active_activity(d);
    }
    pub fn set_default_activity(&mut self, a: Activity) {
        self.default_activity = Some(a);
    }
    /// vanilla getActiveNonCoreActivity (HashSet order is irrelevant: one non-core at a time)
    pub fn active_non_core_activity(&self) -> Option<Activity> {
        let non_core = self.active & !self.core;
        (0..32u8).find(|i| non_core & (1 << i) != 0).and_then(|i| ACTIVITIES.get(i as usize).copied())
    }
    fn requirements_met(&self, a: Activity) -> bool {
        match self.activities.iter().find(|r| r.activity == a) {
            None => false,
            Some(r) => self.mem.check_all(&r.requirements),
        }
    }
    /// vanilla setActiveActivityIfPossible
    pub fn set_active_activity_if_possible(&mut self, a: Activity) {
        if self.requirements_met(a) {
            self.set_active_activity(a);
        } else {
            self.use_default_activity();
        }
    }
    fn set_active_activity(&mut self, a: Activity) {
        if self.is_active(a) {
            return;
        }
        // vanilla eraseMemoriesForOtherActivitesThan(activity)
        for r in self.activities.clone() {
            if r.activity != a && self.is_active(r.activity) {
                for m in &r.erase_on_exit {
                    self.mem.erase(*m);
                }
            }
        }
        self.active = self.core | a.bit();
    }
    /// vanilla setActiveActivityToFirstValid
    pub fn set_active_activity_to_first_valid(&mut self, acts: &[Activity]) {
        for a in acts {
            if self.requirements_met(*a) {
                self.set_active_activity(*a);
                return;
            }
        }
    }
    /// vanilla updateActivityFromSchedule(environmentAttributes, gameTime, pos)
    pub fn update_activity_from_schedule(&mut self, ctx: &Ctx) {
        let gt = ctx.game_time();
        if gt - self.last_schedule_update > 20 {
            self.last_schedule_update = gt;
            let a = match self.schedule {
                Some(s) => s.activity_at(ctx.world.clock_ticks("minecraft:overworld")),
                None => Activity::Idle,
            };
            if !self.is_active(a) {
                self.set_active_activity_if_possible(a);
            }
        }
    }
    /// vanilla registerMemory for an activity registration
    pub fn add_activity(&mut self, reg: ActivityReg) {
        self.activities.retain(|r| r.activity != reg.activity);
        self.activities.push(reg);
    }
}

const ACTIVITIES: [Activity; 26] = [
    Activity::Core,
    Activity::Idle,
    Activity::Work,
    Activity::Play,
    Activity::Rest,
    Activity::Meet,
    Activity::Panic,
    Activity::Raid,
    Activity::PreRaid,
    Activity::Hide,
    Activity::Fight,
    Activity::Celebrate,
    Activity::AdmireItem,
    Activity::Avoid,
    Activity::Ride,
    Activity::PlayDead,
    Activity::LongJump,
    Activity::Ram,
    Activity::Tongue,
    Activity::Swim,
    Activity::LaySpawn,
    Activity::Sniff,
    Activity::Investigate,
    Activity::Roar,
    Activity::Emerge,
    Activity::Dig,
];

/// (priority, Java bucket, activity insertion index, behaviour insertion index)
type SlotKey = (i32, u32, usize, usize);

/// A mob with a brain.
pub trait BrainMob: MobLike {
    fn brain(&mut self) -> &mut BrainState;
    fn brain_ref(&self) -> &BrainState;
    fn brain_logic(&mut self) -> &mut Brain<Self>;
    /// vanilla `Provider.makeBrain` for the mob's current state (sensors, activities); called
    /// on creation and on `refreshBrain`.
    fn make_brain(&mut self, e: &mut EntityBase) -> (Brain<Self>, Vec<ActivityReg>);
    /// vanilla `registerBrainGoals` after a refresh (schedule + activity update)
    fn after_brain_made(&mut self, _e: &mut EntityBase, _ctx: Option<&Ctx>) {}
    /// vanilla LivingEntity.stopSleeping (Villager adds LAST_WOKEN)
    fn stop_sleeping(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        crate::entity::living::sleep::stop_sleeping(e, ctx);
    }
}

/// One behaviour slot in vanilla iteration order.
struct Slot<T> {
    priority: i32,
    activity: Activity,
    b: Box<dyn Behavior<T>>,
}

/// One sensor with its countdown (vanilla `Sensor.timeToTick`).
struct SensorSlot<T> {
    s: Box<dyn sensors::Sensor<T>>,
    time_to_tick: i64,
}

/// The behaviour/sensor half of a brain (taken out during the tick).
pub struct Brain<T> {
    sensors: Vec<SensorSlot<T>>,
    slots: Vec<Slot<T>>,
    /// groups of `slots` sharing (priority, activity): vanilla checks the activity once per group
    groups: Vec<(usize, usize)>,
}

impl<T> Default for Brain<T> {
    fn default() -> Self {
        Brain { sensors: Vec::new(), slots: Vec::new(), groups: Vec::new() }
    }
}

/// An activity's behaviours as given to the builder (vanilla `ActivityData`).
pub struct ActivitySpec<T> {
    pub activity: Activity,
    pub behaviors: Vec<(i32, Box<dyn Behavior<T>>)>,
    pub requirements: Vec<(Mem, Cond)>,
    pub erase_on_exit: Vec<Mem>,
}

impl<T> ActivitySpec<T> {
    /// vanilla `ActivityData.create(activity, priorityOfFirst, list)` (consecutive priorities)
    pub fn ordered(activity: Activity, first: i32, list: Vec<Box<dyn Behavior<T>>>) -> ActivitySpec<T> {
        let behaviors = list.into_iter().enumerate().map(|(i, b)| (first + i as i32, b)).collect();
        ActivitySpec { activity, behaviors, requirements: Vec::new(), erase_on_exit: Vec::new() }
    }
    pub fn pairs(activity: Activity, behaviors: Vec<(i32, Box<dyn Behavior<T>>)>) -> ActivitySpec<T> {
        ActivitySpec { activity, behaviors, requirements: Vec::new(), erase_on_exit: Vec::new() }
    }
    pub fn requires(mut self, conds: &[(Mem, Cond)]) -> Self {
        self.requirements = conds.to_vec();
        self
    }
    pub fn erasing(mut self, mems: &[Mem]) -> Self {
        self.erase_on_exit = mems.to_vec();
        self
    }
}

impl<T: BrainMob> Brain<T> {
    /// vanilla `Brain(memoryTypes, sensorTypes, activities, memories, random)`: registers the
    /// sensors' and behaviours' memories in `state`, draws the sensor start delays from the
    /// entity random, orders behaviours like vanilla. Returns the brain and the activity
    /// registrations (requirements / erase-on-exit) for the state.
    pub fn build(
        state: &mut Memories,
        random: &mut mc_worldgen::random::LegacyRandom,
        sensor_list: Vec<Box<dyn sensors::Sensor<T>>>,
        extra_memories: &[Mem],
        activities: Vec<ActivitySpec<T>>,
    ) -> (Brain<T>, Vec<ActivityReg>) {
        for m in extra_memories {
            state.register(*m);
        }
        let mut sensors = Vec::new();
        for s in sensor_list {
            // vanilla randomlyDelayStart: timeToTick = random.nextInt(scanRate)
            let t = random.next_int_bound(s.scan_rate()) as i64;
            for m in s.requires() {
                state.register(*m);
            }
            sensors.push(SensorSlot { s, time_to_tick: t });
        }
        let mut regs = Vec::new();
        // (priority, bucket, activity insertion index, behaviour insertion index)
        let mut keyed: Vec<(SlotKey, Slot<T>)> = Vec::new();
        let mut n = 0usize;
        for (ai, spec) in activities.into_iter().enumerate() {
            regs.push(ActivityReg {
                activity: spec.activity,
                requirements: spec.requirements.clone(),
                erase_on_exit: spec.erase_on_exit.clone(),
            });
            for (p, b) in spec.behaviors {
                let mut req = Vec::new();
                b.required(&mut req);
                for m in req {
                    state.register(m);
                }
                keyed.push(((p, activity_bucket(spec.activity), ai, n), Slot { priority: p, activity: spec.activity, b }));
                n += 1;
            }
        }
        keyed.sort_by_key(|(k, _)| *k);
        let slots: Vec<Slot<T>> = keyed.into_iter().map(|(_, s)| s).collect();
        let mut groups = Vec::new();
        let mut i = 0;
        while i < slots.len() {
            let mut j = i + 1;
            while j < slots.len() && slots[j].priority == slots[i].priority && slots[j].activity == slots[i].activity {
                j += 1;
            }
            groups.push((i, j));
            i = j;
        }
        (Brain { sensors, slots, groups }, regs)
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.sensors.is_empty()
    }

    /// Names of the running behaviours (debug, tests).
    pub fn running(&self) -> Vec<&'static str> {
        self.slots.iter().filter(|s| s.b.status() == Status::Running).map(|s| s.b.name()).collect()
    }

    /// vanilla Brain.stopAll
    pub fn stop_all(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        let t = ctx.game_time();
        for s in self.slots.iter_mut() {
            if s.b.status() == Status::Running {
                s.b.do_stop(m, e, ctx, t);
            }
        }
    }
}

/// vanilla `Brain.tick(level, body)`: forget outdated memories → sensors → start every
/// stopped behaviour of an active activity → tick every running behaviour.
///
/// A `refreshBrain` requested by a behaviour (`BrainState::refresh_requested`) is performed
/// right after that behaviour returns: the running behaviours of the old brain are stopped,
/// the new brain is built (non-serializable memories dropped), and the rest of this tick keeps
/// iterating the old brain with its old activity set, like vanilla's loop over the replaced
/// `Brain` object; the new one is installed at the end.
pub fn tick<T: BrainMob>(m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
    m.brain().mem.tick();
    let mut brain = std::mem::take(m.brain_logic());
    let mut replacement: Option<Brain<T>> = None;
    let mut old_active: Option<u32> = None;
    for s in brain.sensors.iter_mut() {
        s.time_to_tick -= 1;
        if s.time_to_tick <= 0 {
            s.time_to_tick = s.s.scan_rate() as i64;
            // vanilla updateTargetingConditionRanges: static ranges = this mob's FOLLOW_RANGE
            let fr = e.living.as_deref().map(|l| l.attributes.value(crate::entity::attributes::attr::FOLLOW_RANGE)).unwrap_or(16.0);
            memory::SENSOR_RANGE.with(|r| r.set(fr));
            s.s.do_tick(m, e, ctx);
        }
    }
    let time = ctx.game_time();
    for gi in 0..brain.groups.len() {
        let (a, b) = brain.groups[gi];
        let act = brain.slots[a].activity;
        let active = match old_active {
            Some(bits) => bits & act.bit() != 0,
            None => m.brain_ref().is_active(act),
        };
        if !active {
            continue;
        }
        for i in a..b {
            if brain.slots[i].b.status() == Status::Stopped {
                brain.slots[i].b.try_start(m, e, ctx, time);
                if m.brain_ref().refresh_requested {
                    if old_active.is_none() {
                        old_active = Some(m.brain_ref().active_bits());
                    }
                    replacement = Some(do_refresh(m, e, ctx, &mut brain));
                }
            }
        }
    }
    let running: Vec<usize> = (0..brain.slots.len()).filter(|i| brain.slots[*i].b.status() == Status::Running).collect();
    for i in running {
        brain.slots[i].b.tick_or_stop(m, e, ctx, time);
        if m.brain_ref().refresh_requested {
            replacement = Some(do_refresh(m, e, ctx, &mut brain));
        }
    }
    *m.brain_logic() = replacement.unwrap_or(brain);
}

/// vanilla `refreshBrain(level)` from inside the tick (the old brain is the one being iterated).
fn do_refresh<T: BrainMob>(m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, old: &mut Brain<T>) -> Brain<T> {
    m.brain().refresh_requested = false;
    old.stop_all(m, e, ctx);
    rebuild(m, e, Some(ctx))
}

/// vanilla `refreshBrain` outside the brain tick (age boundary, load): stop, rebuild, install.
pub fn refresh<T: BrainMob>(m: &mut T, e: &mut EntityBase, ctx: Option<&mut Ctx>) {
    let mut old = std::mem::take(m.brain_logic());
    match ctx {
        Some(ctx) => {
            old.stop_all(m, e, ctx);
            let b = rebuild(m, e, Some(ctx));
            *m.brain_logic() = b;
        }
        None => {
            let b = rebuild(m, e, None);
            *m.brain_logic() = b;
        }
    }
}

/// `BRAIN_PROVIDER.makeBrain(this, oldBrain.pack())` + `registerBrainGoals`: a fresh state with
/// the serializable memories carried over.
fn rebuild<T: BrainMob>(m: &mut T, e: &mut EntityBase, ctx: Option<&Ctx>) -> Brain<T> {
    let packed = m.brain_ref().mem.packed();
    let mut st = BrainState::new();
    std::mem::swap(m.brain(), &mut st);
    let (b, regs) = m.make_brain(e);
    for r in regs {
        m.brain().add_activity(r);
    }
    for (mem, v, ttl) in packed {
        if ttl == i64::MAX { m.brain().mem.set(mem, v) } else { m.brain().mem.set_with_expiry(mem, v, ttl) }
    }
    m.after_brain_made(e, ctx);
    b
}

/// Shorthand for conditions.
pub const fn present(m: Mem) -> (Mem, Cond) {
    (m, Cond::Present)
}
pub const fn absent(m: Mem) -> (Mem, Cond) {
    (m, Cond::Absent)
}
pub const fn registered(m: Mem) -> (Mem, Cond) {
    (m, Cond::Registered)
}

/// Set a memory on another brain mob in the level (vanilla reaching into another entity's
/// brain, e.g. `nearbyVillager.getBrain().setMemory`). Returns `false` if it is not loaded.
pub fn with_other<T: BrainMob, R>(ctx: &mut Ctx, id: i32, f: impl FnOnce(&mut T, &mut EntityBase) -> R) -> Option<R> {
    let h = ctx.level.entities.handle_of_id(id)?;
    let ent = ctx.level.entities.get_mut(h)?;
    let crate::entity::Entity { base, logic } = ent;
    let t = logic.as_any_mut().downcast_mut::<T>()?;
    Some(f(t, base))
}

/// Read-only view of another brain mob.
pub fn read_other<T: BrainMob, R>(ctx: &Ctx, id: i32, f: impl FnOnce(&T, &EntityBase) -> R) -> Option<R> {
    let h = ctx.level.entities.handle_of_id(id)?;
    let ent = ctx.level.entities.get(h)?;
    let t = ent.logic.as_any().downcast_ref::<T>()?;
    Some(f(t, &ent.base))
}

/// Erase helper usable with `MemVal` constructors.
pub fn set_entity(st: &mut BrainState, m: Mem, id: i32) {
    st.mem.set(m, MemVal::Entity(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_hash_order_matches_java() {
        // String.hashCode values (Java): "core" = 3059615, "idle" = 3227604
        assert_eq!(java_string_hash("core"), 3059615);
        assert_eq!(java_string_hash("idle"), 3227604);
        // (h ^ h >>> 16) & 15 for "core": 3059615 ^ 46 = 3059633 → & 15 = 1
        assert_eq!(activity_bucket(Activity::Core), ((3059615u32 ^ (3059615u32 >> 16)) & 15));
        for a in ACTIVITIES {
            assert!(activity_bucket(a) < 16);
        }
    }

    #[test]
    fn villager_schedule_steps() {
        let s = Schedule::Villager;
        assert_eq!(s.activity_at(0), Activity::Rest);
        assert_eq!(s.activity_at(9), Activity::Rest);
        assert_eq!(s.activity_at(10), Activity::Idle);
        assert_eq!(s.activity_at(1999), Activity::Idle);
        assert_eq!(s.activity_at(2000), Activity::Work);
        assert_eq!(s.activity_at(9000), Activity::Meet);
        assert_eq!(s.activity_at(11000), Activity::Idle);
        assert_eq!(s.activity_at(12000), Activity::Rest);
        assert_eq!(s.activity_at(24000 + 5000), Activity::Work);
        assert_eq!(Schedule::BabyVillager.activity_at(4000), Activity::Play);
    }
}
