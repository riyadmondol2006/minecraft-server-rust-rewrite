//! vanilla `Goal`, `WrappedGoal`, `GoalSelector` (priorities, control flags, locked flags,
//! the 2-tick re-evaluation with `requiresUpdateEveryTick`).
//!
//! Goals are generic over the concrete mob logic type `T` so they can reach type-specific state;
//! common goals implement `Goal<T>` for every `T: MobLike`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use crate::entity::EntityBase;
use crate::game::ctx::Ctx;

/// vanilla Goal.Flag (bitset)
pub mod flag {
    pub const MOVE: u8 = 1;
    pub const LOOK: u8 = 2;
    pub const JUMP: u8 = 4;
    pub const TARGET: u8 = 8;
    pub const ALL: [u8; 4] = [MOVE, LOOK, JUMP, TARGET];
}

/// vanilla Goal. `m` = the mob's logic, `e` = its base (both mutable), `ctx` = the world.
#[allow(unused_variables)]
pub trait Goal<T: ?Sized>: Send {
    fn flags(&self) -> u8 {
        0
    }
    fn can_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool;
    fn can_continue_to_use(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.can_use(m, e, ctx)
    }
    fn is_interruptable(&self) -> bool {
        true
    }
    fn start(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {}
    fn stop(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {}
    fn requires_update_every_tick(&self) -> bool {
        false
    }
    fn tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {}
    fn name(&self) -> &'static str;
}

/// vanilla Goal.adjustedTickDelay / reducedTickDelay
pub fn reduced_tick_delay(ticks: i32) -> i32 {
    // Mth.positiveCeilDiv(ticks, 2)
    -((-ticks).div_euclid(2))
}

pub fn adjusted_tick_delay(every_tick: bool, ticks: i32) -> i32 {
    if every_tick { ticks } else { reduced_tick_delay(ticks) }
}

struct Wrapped<T: ?Sized> {
    priority: i32,
    running: bool,
    goal: Box<dyn Goal<T>>,
}

/// vanilla GoalSelector.
pub struct GoalSelector<T: ?Sized> {
    goals: Vec<Wrapped<T>>,
    /// lockedFlags: flag bit → index of the goal holding it
    locked: [Option<usize>; 4],
    disabled: u8,
}

impl<T: ?Sized> Default for GoalSelector<T> {
    fn default() -> Self {
        GoalSelector { goals: Vec::new(), locked: [None; 4], disabled: 0 }
    }
}

fn flag_index(f: u8) -> usize {
    match f {
        flag::MOVE => 0,
        flag::LOOK => 1,
        flag::JUMP => 2,
        _ => 3,
    }
}

impl<T: ?Sized> GoalSelector<T> {
    pub fn add(&mut self, priority: i32, goal: Box<dyn Goal<T>>) {
        self.goals.push(Wrapped { priority, running: false, goal });
    }
    pub fn is_empty(&self) -> bool {
        self.goals.is_empty()
    }
    pub fn running_names(&self) -> Vec<&'static str> {
        self.goals.iter().filter(|g| g.running).map(|g| g.goal.name()).collect()
    }
    /// vanilla setControlFlag
    pub fn set_control_flag(&mut self, f: u8, enabled: bool) {
        if enabled {
            self.disabled &= !f;
        } else {
            self.disabled |= f;
        }
    }
    fn can_be_replaced_for_all_flags(&self, gi: usize) -> bool {
        let g = &self.goals[gi];
        for f in flag::ALL {
            if g.goal.flags() & f == 0 {
                continue;
            }
            if let Some(li) = self.locked[flag_index(f)] {
                let l = &self.goals[li];
                // vanilla canBeReplacedBy: interruptable && other priority < this priority
                if !(l.goal.is_interruptable() && g.priority < l.priority) {
                    return false;
                }
            }
        }
        true
    }
    fn stop_goal(&mut self, gi: usize, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.goals[gi].running {
            self.goals[gi].running = false;
            self.goals[gi].goal.stop(m, e, ctx);
        }
    }
    /// vanilla GoalSelector.tick
    pub fn tick(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        for gi in 0..self.goals.len() {
            if self.goals[gi].running {
                let disabled = self.goals[gi].goal.flags() & self.disabled != 0;
                let keep = !disabled && {
                    let g = &mut self.goals[gi];
                    g.goal.can_continue_to_use(m, e, ctx)
                };
                if !keep {
                    self.stop_goal(gi, m, e, ctx);
                }
            }
        }
        for l in self.locked.iter_mut() {
            if l.is_some_and(|i| !self.goals[i].running) {
                *l = None;
            }
        }
        for gi in 0..self.goals.len() {
            let g = &self.goals[gi];
            if g.running || g.goal.flags() & self.disabled != 0 || !self.can_be_replaced_for_all_flags(gi) {
                continue;
            }
            if !self.goals[gi].goal.can_use(m, e, ctx) {
                continue;
            }
            let flags = self.goals[gi].goal.flags();
            for f in flag::ALL {
                if flags & f == 0 {
                    continue;
                }
                if let Some(cur) = self.locked[flag_index(f)] {
                    self.stop_goal(cur, m, e, ctx);
                }
                self.locked[flag_index(f)] = Some(gi);
            }
            let g = &mut self.goals[gi];
            if !g.running {
                g.running = true;
                g.goal.start(m, e, ctx);
            }
        }
        self.tick_running(m, e, ctx, true);
    }
    /// vanilla tickRunningGoals
    pub fn tick_running(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx, force: bool) {
        for g in self.goals.iter_mut() {
            if g.running && (force || g.goal.requires_update_every_tick()) {
                g.goal.tick(m, e, ctx);
            }
        }
    }
    /// vanilla removeGoal: stop it if running and drop it (re-adding puts it last, like the
    /// linked set vanilla iterates).
    pub fn remove(&mut self, name: &str, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        while let Some(gi) = self.goals.iter().position(|g| g.goal.name() == name) {
            self.stop_goal(gi, m, e, ctx);
            self.goals.remove(gi);
            for l in self.locked.iter_mut() {
                match *l {
                    Some(li) if li == gi => *l = None,
                    Some(li) if li > gi => *l = Some(li - 1),
                    _ => {}
                }
            }
        }
    }
    pub fn contains(&self, name: &str) -> bool {
        self.goals.iter().any(|g| g.goal.name() == name)
    }
    /// Stop everything (vanilla removeAllGoals / mob removal).
    pub fn stop_all(&mut self, m: &mut T, e: &mut EntityBase, ctx: &mut Ctx) {
        for gi in 0..self.goals.len() {
            self.stop_goal(gi, m, e, ctx);
        }
        self.locked = [None; 4];
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tick_delays() {
        assert_eq!(super::reduced_tick_delay(5), 3);
        assert_eq!(super::reduced_tick_delay(4), 2);
        assert_eq!(super::reduced_tick_delay(1), 1);
        assert_eq!(super::adjusted_tick_delay(true, 7), 7);
    }
}
