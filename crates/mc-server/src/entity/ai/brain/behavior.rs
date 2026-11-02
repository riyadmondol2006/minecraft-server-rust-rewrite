//! vanilla `BehaviorControl`, `Behavior` (timed, with entry conditions), `OneShot` +
//! `BehaviorBuilder` memory conditions, `GateBehavior` / `RunOne`, `TriggerGate`, `DoNothing`,
//! `ShufflingList`.
//!
//! OWNERSHIP: agent A2 (brain AI).

use super::BrainMob;
use super::memory::{Cond, Mem};
use crate::entity::EntityBase;
use crate::game::ctx::Ctx;

/// vanilla `Behavior.Status`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Running,
}

/// vanilla `BehaviorControl`
pub trait Behavior<T>: Send {
    fn status(&self) -> Status;
    /// vanilla getRequiredMemories (registered by `Brain.addActivity`)
    fn required(&self, out: &mut Vec<Mem>);
    fn try_start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool;
    fn tick_or_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64);
    fn do_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64);
    fn name(&self) -> &'static str;
}

/// vanilla `Trigger` (a OneShot's body incl. its memory checks).
pub trait Trigger<T>: Send {
    fn trigger(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool;
    fn trigger_required(&self, out: &mut Vec<Mem>);
}

pub type TriggerFn<T> = Box<dyn FnMut(&mut T, &mut EntityBase, &mut Ctx, i64) -> bool + Send>;

/// vanilla `OneShot` built by `BehaviorBuilder.create(i -> i.group(present/absent/registered…))`:
/// the memory conditions are checked, then the trigger runs; `true` = RUNNING until the brain's
/// tick phase stops it.
pub struct OneShot<T> {
    pub name: &'static str,
    pub conds: Vec<(Mem, Cond)>,
    pub f: TriggerFn<T>,
    status: Status,
}

impl<T: BrainMob> OneShot<T> {
    pub fn new(
        name: &'static str,
        conds: &[(Mem, Cond)],
        f: impl FnMut(&mut T, &mut EntityBase, &mut Ctx, i64) -> bool + Send + 'static,
    ) -> Box<OneShot<T>> {
        Box::new(OneShot { name, conds: conds.to_vec(), f: Box::new(f), status: Status::Stopped })
    }
}

impl<T: BrainMob> Trigger<T> for OneShot<T> {
    fn trigger(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        if !m.brain().mem.check_all(&self.conds) {
            return false;
        }
        (self.f)(m, e, ctx, time)
    }
    fn trigger_required(&self, out: &mut Vec<Mem>) {
        out.extend(self.conds.iter().map(|(m, _)| *m));
    }
}

impl<T: BrainMob> Behavior<T> for OneShot<T> {
    fn status(&self) -> Status {
        self.status
    }
    fn required(&self, out: &mut Vec<Mem>) {
        self.trigger_required(out);
    }
    fn try_start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        if self.trigger(m, e, ctx, time) {
            self.status = Status::Running;
            return true;
        }
        false
    }
    fn tick_or_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        self.do_stop(m, e, ctx, time);
    }
    fn do_stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        self.status = Status::Stopped;
    }
    fn name(&self) -> &'static str {
        self.name
    }
}

/// The overridable part of vanilla `Behavior` (a timed behaviour with entry conditions).
#[allow(unused_variables)]
pub trait Task<T>: Send {
    fn name(&self) -> &'static str;
    /// vanilla entryCondition
    fn entry(&self) -> Vec<(Mem, Cond)>;
    /// (minDuration, maxDuration) — vanilla default 60
    fn duration(&self) -> (i32, i32) {
        (60, 60)
    }
    fn check_extra(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        true
    }
    fn start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {}
    fn tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {}
    fn stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {}
    fn can_still_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        false
    }
    /// vanilla timedOut(timestamp) — `None` = the default `timestamp > endTimestamp`
    fn never_times_out(&self) -> bool {
        false
    }
}

/// vanilla `Behavior` wrapper (status, end timestamp drawn from the level random on start).
pub struct Timed<B> {
    pub b: B,
    status: Status,
    end: i64,
    entry: Vec<(Mem, Cond)>,
}

impl<B> Timed<B> {
    pub fn new<T>(b: B) -> Box<Timed<B>>
    where
        B: Task<T>,
    {
        let entry = b.entry();
        Box::new(Timed { b, status: Status::Stopped, end: 0, entry })
    }
}

impl<T: BrainMob, B: Task<T>> Behavior<T> for Timed<B> {
    fn status(&self) -> Status {
        self.status
    }
    fn required(&self, out: &mut Vec<Mem>) {
        out.extend(self.entry.iter().map(|(m, _)| *m));
    }
    fn try_start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        if m.brain().mem.check_all(&self.entry) && self.b.check_extra(m, e, ctx) {
            self.status = Status::Running;
            let (min, max) = self.b.duration();
            // vanilla: minDuration + level.getRandom().nextInt(maxDuration + 1 - minDuration)
            let d = min.wrapping_add(ctx.level.random.next_int_bound(max.wrapping_add(1).wrapping_sub(min)));
            self.end = time.wrapping_add(d as i64);
            self.b.start(m, e, ctx, time);
            return true;
        }
        false
    }
    fn tick_or_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        let timed_out = !self.b.never_times_out() && time > self.end;
        if !timed_out && self.b.can_still_use(m, e, ctx, time) {
            self.b.tick(m, e, ctx, time);
        } else {
            self.do_stop(m, e, ctx, time);
        }
    }
    fn do_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        self.status = Status::Stopped;
        self.b.stop(m, e, ctx, time);
    }
    fn name(&self) -> &'static str {
        self.b.name()
    }
}

/// vanilla `ShufflingList` (its own `RandomSource.create()`).
pub struct ShufflingList<U> {
    pub entries: Vec<(U, i32, f64)>,
    random: mc_worldgen::random::LegacyRandom,
}

impl<U> ShufflingList<U> {
    pub fn new() -> Self {
        ShufflingList { entries: Vec::new(), random: mc_worldgen::random::LegacyRandom::new(rand::random()) }
    }
    pub fn add(&mut self, u: U, weight: i32) {
        self.entries.push((u, weight, 0.0));
    }
    /// vanilla shuffle: randWeight = -pow(nextFloat, 1/weight), stable sort ascending
    pub fn shuffle(&mut self) {
        for e in self.entries.iter_mut() {
            let r = self.random.next_float();
            // vanilla: -Math.pow(random, 1.0f / this.weight) (float exponent widened to double)
            e.2 = -(r as f64).powf((1.0f32 / e.1 as f32) as f64);
        }
        self.entries.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
    }
}

impl<U> Default for ShufflingList<U> {
    fn default() -> Self {
        Self::new()
    }
}

/// vanilla `GateBehavior.OrderPolicy` / `RunningPolicy`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Ordered,
    Shuffled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Running {
    RunOne,
    TryAll,
}

/// vanilla `GateBehavior` (and `RunOne` = shuffled, run one, no erased memories).
pub struct Gate<T> {
    name: &'static str,
    entry: Vec<(Mem, Cond)>,
    exit_erased: Vec<Mem>,
    order: Order,
    running: Running,
    list: ShufflingList<Box<dyn Behavior<T>>>,
    status: Status,
}

impl<T: BrainMob> Gate<T> {
    pub fn new(
        name: &'static str,
        entry: &[(Mem, Cond)],
        exit_erased: &[Mem],
        order: Order,
        running: Running,
        behaviors: Vec<(Box<dyn Behavior<T>>, i32)>,
    ) -> Box<Gate<T>> {
        let mut list = ShufflingList::new();
        for (b, w) in behaviors {
            list.add(b, w);
        }
        Box::new(Gate { name, entry: entry.to_vec(), exit_erased: exit_erased.to_vec(), order, running, list, status: Status::Stopped })
    }
    /// vanilla `new RunOne(weightedBehaviors)` / `new RunOne(entryCondition, …)`
    pub fn run_one(entry: &[(Mem, Cond)], behaviors: Vec<(Box<dyn Behavior<T>>, i32)>) -> Box<Gate<T>> {
        Gate::new("RunOne", entry, &[], Order::Shuffled, Running::RunOne, behaviors)
    }
}

impl<T: BrainMob> Behavior<T> for Gate<T> {
    fn status(&self) -> Status {
        self.status
    }
    fn required(&self, out: &mut Vec<Mem>) {
        out.extend(self.entry.iter().map(|(m, _)| *m));
        for (b, _, _) in &self.list.entries {
            b.required(out);
        }
    }
    fn try_start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        if !m.brain().mem.check_all(&self.entry) {
            return false;
        }
        self.status = Status::Running;
        if self.order == Order::Shuffled {
            self.list.shuffle();
        }
        for (b, _, _) in self.list.entries.iter_mut() {
            if b.status() == Status::Stopped && b.try_start(m, e, ctx, time) && self.running == Running::RunOne {
                break;
            }
        }
        true
    }
    fn tick_or_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        for (b, _, _) in self.list.entries.iter_mut() {
            if b.status() == Status::Running {
                b.tick_or_stop(m, e, ctx, time);
            }
        }
        if self.list.entries.iter().all(|(b, _, _)| b.status() != Status::Running) {
            self.do_stop(m, e, ctx, time);
        }
    }
    fn do_stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) {
        self.status = Status::Stopped;
        for (b, _, _) in self.list.entries.iter_mut() {
            if b.status() == Status::Running {
                b.do_stop(m, e, ctx, time);
            }
        }
        for mem in &self.exit_erased {
            m.brain().mem.erase(*mem);
        }
    }
    fn name(&self) -> &'static str {
        self.name
    }
}

/// vanilla `TriggerGate.triggerOneShuffled` / `triggerGate`: a OneShot running its triggers in
/// (shuffled) order; always reports success.
pub fn trigger_gate<T: BrainMob>(order: Order, running: Running, triggers: Vec<(Box<dyn Trigger<T>>, i32)>) -> Box<dyn Behavior<T>> {
    let mut list: ShufflingList<Box<dyn Trigger<T>>> = ShufflingList::new();
    let mut req = Vec::new();
    for (t, w) in triggers {
        t.trigger_required(&mut req);
        list.add(t, w);
    }
    Box::new(TriggerGate { list, order, running, req, status: Status::Stopped })
}

struct TriggerGate<T> {
    list: ShufflingList<Box<dyn Trigger<T>>>,
    order: Order,
    running: Running,
    req: Vec<Mem>,
    status: Status,
}

impl<T: BrainMob> Behavior<T> for TriggerGate<T> {
    fn status(&self) -> Status {
        self.status
    }
    fn required(&self, _out: &mut Vec<Mem>) {
        // vanilla: the gate is built with `i.point(...)`: it registers no memories; the inner
        // triggers only see memories other behaviours / sensors registered
        let _ = &self.req;
    }
    fn try_start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        if self.order == Order::Shuffled {
            self.list.shuffle();
        }
        for (t, _, _) in self.list.entries.iter_mut() {
            if t.trigger(m, e, ctx, time) && self.running == Running::RunOne {
                break;
            }
        }
        self.status = Status::Running;
        true
    }
    fn tick_or_stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        self.status = Status::Stopped;
    }
    fn do_stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        self.status = Status::Stopped;
    }
    fn name(&self) -> &'static str {
        "TriggerGate"
    }
}

/// vanilla `DoNothing(min, max)`
pub struct DoNothing {
    min: i32,
    max: i32,
    status: Status,
    end: i64,
}

impl DoNothing {
    pub fn new(min: i32, max: i32) -> Box<DoNothing> {
        Box::new(DoNothing { min, max, status: Status::Stopped, end: 0 })
    }
}

impl<T: BrainMob> Behavior<T> for DoNothing {
    fn status(&self) -> Status {
        self.status
    }
    fn required(&self, _out: &mut Vec<Mem>) {}
    fn try_start(&mut self, _m: &mut T, _e: &mut EntityBase, ctx: &mut Ctx, time: i64) -> bool {
        self.status = Status::Running;
        let d = self.min + ctx.level.random.next_int_bound(self.max + 1 - self.min);
        self.end = time + d as i64;
        true
    }
    fn tick_or_stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, time: i64) {
        if time > self.end {
            self.status = Status::Stopped;
        }
    }
    fn do_stop(&mut self, _m: &mut T, _e: &mut EntityBase, _ctx: &mut Ctx, _time: i64) {
        self.status = Status::Stopped;
    }
    fn name(&self) -> &'static str {
        "DoNothing"
    }
}

/// vanilla `BehaviorBuilder.sequence(triggerIf(predicate), next)`: the second runs when the
/// predicate holds; success = both.
pub fn sequence_if<T: BrainMob>(
    name: &'static str,
    pred: impl FnMut(&mut T, &mut EntityBase, &mut Ctx) -> bool + Send + 'static,
    mut next: Box<dyn Trigger<T>>,
) -> Box<OneShot<T>> {
    let mut pred = pred;
    // vanilla `create(i -> i.group(i.ifTriggered(first)).apply(..))` registers no memories
    OneShot::new(name, &[], move |m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, t: i64| pred(m, e, ctx) && next.trigger(m, e, ctx, t))
}
