//! Common vanilla goals (`net.minecraft.world.entity.ai.goal.*`), generic over the mob type.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::EntityKind;
use mc_protocol::types::{BlockPos, Vec3};

use super::goal::{Goal, adjusted_tick_delay, flag, reduced_tick_delay};
use super::nav::Path;
use super::random_pos;
use super::sensing::{self, TargetInfo, TargetingConditions};
use super::{MobLike, get_target, set_aggressive, set_target};
use crate::entity::EntityBase;
use crate::entity::attributes::attr;
use crate::game::ctx::Ctx;
use crate::physics::{Aabb, floor};

fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

fn follow_range(e: &EntityBase) -> f64 {
    e.living.as_deref().map(|l| l.attributes.value(attr::FOLLOW_RANGE)).unwrap_or(16.0)
}

/// The mob's current target as a [`TargetInfo`] (vanilla getTarget, re-validated).
pub fn target_info<M: MobLike>(m: &M, ctx: &Ctx) -> Option<TargetInfo> {
    get_target(m.ai(), ctx).and_then(|id| sensing::info(ctx, id))
}

/// vanilla Entity.isOnFire (server: fire ticks and not fire immune)
pub fn is_on_fire(e: &EntityBase) -> bool {
    e.remaining_fire_ticks > 0 && !e.kind.properties().fire_immune
}

/// vanilla Mob.isWithinMeleeAttackRange (attack_range item components are not modelled: the
/// default reach `sqrt(2.04) - 0.6`).
pub fn within_melee_range(e: &EntityBase, t: &TargetInfo) -> bool {
    let reach = (2.0399999618530273f64).sqrt() - 0.6000000238418579;
    e.bb().inflate(reach, 0.0, reach).intersects(&t.bb)
}

// ---- FloatGoal --------------------------------------------------------------------------------

/// vanilla FloatGoal (water = `#minecraft:entity_floatable`; lava always)
pub struct FloatGoal;

impl FloatGoal {
    pub fn new<M: MobLike>(m: &mut M) -> Box<FloatGoal> {
        m.ai_mut().nav.can_float = true;
        Box::new(FloatGoal)
    }
}

impl<M: MobLike> Goal<M> for FloatGoal {
    fn flags(&self) -> u8 {
        flag::JUMP
    }
    fn can_use(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        let th = crate::entity::living::travel::fluid_jump_threshold(e);
        let st = e.liv();
        st.fluid.height(crate::entity::living::fluid::Fluid::Water) > th || st.in_lava_raw()
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) {
        if e.liv().random.next_float() < 0.8 {
            m.ai_mut().jump = true;
        }
    }
    fn name(&self) -> &'static str {
        "float"
    }
}

// ---- RandomStrollGoal / WaterAvoidingRandomStrollGoal -----------------------------------------

/// vanilla RandomStrollGoal; `water_avoiding = Some(probability)` = WaterAvoidingRandomStrollGoal.
pub struct RandomStrollGoal {
    pub speed: f64,
    pub interval: i32,
    pub check_no_action_time: bool,
    pub force_trigger: bool,
    pub water_avoiding: Option<f32>,
    wanted: Vec3,
}

impl RandomStrollGoal {
    pub fn new(speed: f64) -> Box<Self> {
        Box::new(RandomStrollGoal {
            speed,
            interval: 120,
            check_no_action_time: true,
            force_trigger: false,
            water_avoiding: None,
            wanted: Vec3::ZERO,
        })
    }
    pub fn with_interval(speed: f64, interval: i32) -> Box<Self> {
        let mut g = Self::new(speed);
        g.interval = interval;
        g
    }
    pub fn water_avoiding(speed: f64) -> Box<Self> {
        Self::water_avoiding_p(speed, 0.001)
    }
    pub fn water_avoiding_p(speed: f64, probability: f32) -> Box<Self> {
        let mut g = Self::new(speed);
        g.water_avoiding = Some(probability);
        g
    }
    fn position<M: MobLike>(&self, m: &M, e: &mut EntityBase, ctx: &Ctx) -> Option<Vec3> {
        let w = m.walk_weight();
        match self.water_avoiding {
            None => random_pos::default_pos(e, m.ai(), ctx, 10, 7, &w),
            Some(p) => {
                if e.in_water() {
                    return random_pos::land_pos(e, m.ai(), ctx, 15, 7, &w).or_else(|| random_pos::default_pos(e, m.ai(), ctx, 10, 7, &w));
                }
                if e.liv().random.next_float() >= p {
                    return random_pos::land_pos(e, m.ai(), ctx, 10, 7, &w);
                }
                random_pos::default_pos(e, m.ai(), ctx, 10, 7, &w)
            }
        }
    }
}

impl<M: MobLike> Goal<M> for RandomStrollGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !self.force_trigger {
            if self.check_no_action_time && e.liv().no_action_time >= 100 {
                return false;
            }
            let b = reduced_tick_delay(self.interval);
            if e.liv().random.next_int_bound(b) != 0 {
                return false;
            }
        }
        let Some(p) = self.position(m, e, ctx) else { return false };
        self.wanted = p;
        self.force_trigger = false;
        true
    }
    fn can_continue_to_use(&mut self, m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !m.ai().nav.is_done()
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let w = self.wanted;
        let mob = m.ai_mut();
        mob.nav.move_to_pos(e, ctx, &mob.malus, w.x, w.y, w.z, 1, self.speed);
    }
    fn stop(&mut self, m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.ai_mut().nav.stop();
    }
    fn name(&self) -> &'static str {
        if self.water_avoiding.is_some() { "water_avoiding_random_stroll" } else { "random_stroll" }
    }
}

// ---- LookAtPlayerGoal / RandomLookAroundGoal --------------------------------------------------

/// What a LookAtPlayerGoal looks at (vanilla `lookAtType`).
#[derive(Clone, Debug)]
pub enum LookTarget {
    Player,
    Kinds(Vec<EntityKind>),
}

/// vanilla LookAtPlayerGoal
pub struct LookAtPlayerGoal {
    pub target: LookTarget,
    pub look_distance: f32,
    pub probability: f32,
    pub only_horizontal: bool,
    look_at: Option<i32>,
    look_time: i32,
}

impl LookAtPlayerGoal {
    pub fn new(target: LookTarget, look_distance: f32) -> Box<Self> {
        Self::with_probability(target, look_distance, 0.02)
    }
    pub fn with_probability(target: LookTarget, look_distance: f32, probability: f32) -> Box<Self> {
        Box::new(LookAtPlayerGoal { target, look_distance, probability, only_horizontal: false, look_at: None, look_time: 0 })
    }
    pub fn player(look_distance: f32) -> Box<Self> {
        Self::new(LookTarget::Player, look_distance)
    }
}

impl<M: MobLike> Goal<M> for LookAtPlayerGoal {
    fn flags(&self) -> u8 {
        flag::LOOK
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if e.liv().random.next_float() >= self.probability {
            return false;
        }
        let cond = TargetingConditions::for_non_combat().range(self.look_distance as f64);
        let pos = Vec3::new(e.pos.x, e.eye_y(), e.pos.z);
        let found = match &self.target {
            LookTarget::Player => {
                let mut s = std::mem::take(&mut m.ai_mut().sensing);
                let r = sensing::nearest_player_cond(ctx, e, &mut s, &cond, pos);
                m.ai_mut().sensing = s;
                r
            }
            LookTarget::Kinds(kinds) => {
                let ld = self.look_distance as f64;
                let area = e.bb().inflate(ld, 3.0, ld);
                let list: Vec<TargetInfo> = sensing::living_in(ctx, &area, e.id).into_iter().filter(|t| kinds.contains(&t.kind)).collect();
                let mut s = std::mem::take(&mut m.ai_mut().sensing);
                let r = sensing::nearest_of(ctx, e, &mut s, &list, &cond, pos, None);
                m.ai_mut().sensing = s;
                r
            }
        };
        self.look_at = found.map(|t| t.id);
        self.look_at.is_some()
    }
    fn can_continue_to_use(&mut self, _m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some(t) = self.look_at.and_then(|id| sensing::info(ctx, id)) else { return false };
        let ld = self.look_distance as f64;
        t.alive && dist_sqr(e.pos, t.pos) <= (self.look_distance * self.look_distance) as f64 && self.look_time > 0 && ld >= 0.0
    }
    fn start(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) {
        let r = e.liv().random.next_int_bound(40);
        self.look_time = adjusted_tick_delay(false, 40 + r);
    }
    fn stop(&mut self, _m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.look_at = None;
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = self.look_at.and_then(|id| sensing::info(ctx, id)) else { return };
        if !t.alive {
            return;
        }
        let y = if self.only_horizontal { e.eye_y() } else { t.eye_y };
        m.ai_mut().look_at(Vec3::new(t.pos.x, y, t.pos.z));
        self.look_time -= 1;
    }
    fn name(&self) -> &'static str {
        "look_at_player"
    }
}

/// vanilla RandomLookAroundGoal
#[derive(Default)]
pub struct RandomLookAroundGoal {
    rel_x: f64,
    rel_z: f64,
    look_time: i32,
}

impl RandomLookAroundGoal {
    pub fn new() -> Box<Self> {
        Box::default()
    }
}

impl<M: MobLike> Goal<M> for RandomLookAroundGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        e.liv().random.next_float() < 0.02
    }
    fn can_continue_to_use(&mut self, _m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        self.look_time >= 0
    }
    fn start(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) {
        let r = &mut e.liv().random;
        let rnd = std::f64::consts::TAU * r.next_double();
        self.rel_x = rnd.cos();
        self.rel_z = rnd.sin();
        self.look_time = 20 + r.next_int_bound(20);
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) {
        self.look_time -= 1;
        m.ai_mut().look_at(Vec3::new(e.pos.x + self.rel_x, e.eye_y(), e.pos.z + self.rel_z));
    }
    fn name(&self) -> &'static str {
        "random_look_around"
    }
}

// ---- MeleeAttackGoal (+ ZombieAttackGoal) -----------------------------------------------------

/// vanilla MeleeAttackGoal; `zombie = true` adds ZombieAttackGoal's arm raising.
pub struct MeleeAttackGoal {
    pub speed: f64,
    pub follow_even_if_not_seen: bool,
    pub zombie: bool,
    path: Option<Path>,
    pathed: Vec3,
    ticks_until_recalc: i32,
    ticks_until_attack: i32,
    last_can_use_check: i64,
    raise_arm_ticks: i32,
}

impl MeleeAttackGoal {
    pub fn new(speed: f64, follow_even_if_not_seen: bool) -> Box<Self> {
        Box::new(MeleeAttackGoal {
            speed,
            follow_even_if_not_seen,
            zombie: false,
            path: None,
            pathed: Vec3::ZERO,
            ticks_until_recalc: 0,
            ticks_until_attack: 0,
            last_can_use_check: 0,
            raise_arm_ticks: 0,
        })
    }
    pub fn zombie(speed: f64, follow_even_if_not_seen: bool) -> Box<Self> {
        let mut g = Self::new(speed, follow_even_if_not_seen);
        g.zombie = true;
        g
    }
}

impl<M: MobLike> Goal<M> for MeleeAttackGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let time = ctx.game_time();
        if time - self.last_can_use_check < 20 {
            return false;
        }
        self.last_can_use_check = time;
        let Some(t) = target_info(m, ctx) else { return false };
        if !t.alive {
            return false;
        }
        let tp = BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z));
        let mob = m.ai_mut();
        self.path = mob.nav.create_path_to_entity(e, ctx, &mob.malus, tp, 0);
        self.path.is_some() || within_melee_range(e, &t)
    }
    fn can_continue_to_use(&mut self, m: &mut M, _e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some(t) = target_info(m, ctx) else { return false };
        if !t.alive {
            return false;
        }
        if !self.follow_even_if_not_seen {
            return !m.ai().nav.is_done();
        }
        if !m.ai().is_within_home(BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z))) {
            return false;
        }
        !(t.is_player() && (t.spectator || t.creative))
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let p = self.path.take();
        m.ai_mut().nav.move_to_path(e, ctx, p, self.speed);
        set_aggressive(m.ai_mut(), e, true);
        self.ticks_until_recalc = 0;
        self.ticks_until_attack = 0;
        self.raise_arm_ticks = 0;
    }
    fn stop(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let t = m.ai().target.and_then(|id| sensing::info(ctx, id));
        if t.is_none_or(|t| !sensing::no_creative_or_spectator(&t)) {
            set_target(m, e, ctx, None);
        }
        set_aggressive(m.ai_mut(), e, false);
        m.ai_mut().nav.stop();
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = target_info(m, ctx) else { return };
        m.ai_mut().look_at_with(Vec3::new(t.pos.x, t.eye_y, t.pos.z), 30.0, 30.0);
        self.ticks_until_recalc = (self.ticks_until_recalc - 1).max(0);
        let sees = self.follow_even_if_not_seen || {
            let mut s = std::mem::take(&mut m.ai_mut().sensing);
            let r = s.has_line_of_sight(e, ctx, &t);
            m.ai_mut().sensing = s;
            r
        };
        if sees && self.ticks_until_recalc <= 0 {
            let moved = (self.pathed.x == 0.0 && self.pathed.y == 0.0 && self.pathed.z == 0.0) || dist_sqr(t.pos, self.pathed) >= 1.0;
            let again = moved || e.liv().random.next_float() < 0.05;
            if again {
                self.pathed = t.pos;
                self.ticks_until_recalc = 4 + e.liv().random.next_int_bound(7);
                let d = dist_sqr(e.pos, t.pos);
                if d > 1024.0 {
                    self.ticks_until_recalc += 10;
                } else if d > 256.0 {
                    self.ticks_until_recalc += 5;
                }
                let tp = BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z));
                let mob = m.ai_mut();
                let path = mob.nav.create_path_to_entity(e, ctx, &mob.malus, tp, 0);
                let ok = path.is_some() && mob.nav.move_to_path(e, ctx, path, self.speed);
                if !ok {
                    self.ticks_until_recalc += 15;
                }
                self.ticks_until_recalc = adjusted_tick_delay(true, self.ticks_until_recalc);
            }
        }
        self.ticks_until_attack = (self.ticks_until_attack - 1).max(0);
        // checkAndPerformAttack
        if self.ticks_until_attack <= 0 && within_melee_range(e, &t) && {
            let mut s = std::mem::take(&mut m.ai_mut().sensing);
            let r = s.has_line_of_sight(e, ctx, &t);
            m.ai_mut().sensing = s;
            r
        } {
            self.ticks_until_attack = adjusted_tick_delay(true, 20);
            crate::entity::living::swing(e, true);
            if let Some(target) = crate::combat::target_of_id(ctx, t.id) {
                m.do_hurt_target(e, ctx, target);
            }
        }
        if self.zombie {
            // vanilla ZombieAttackGoal.tick
            self.raise_arm_ticks += 1;
            let aggressive = self.raise_arm_ticks >= 5 && self.ticks_until_attack < adjusted_tick_delay(true, 20) / 2;
            set_aggressive(m.ai_mut(), e, aggressive);
        }
    }
    fn name(&self) -> &'static str {
        if self.zombie { "zombie_attack" } else { "melee_attack" }
    }
}

// ---- TargetGoal / NearestAttackableTargetGoal / HurtByTargetGoal ------------------------------

/// vanilla TargetGoal common state.
#[derive(Clone, Debug)]
pub struct TargetState {
    pub must_see: bool,
    pub must_reach: bool,
    reach_cache: i32,
    reach_cache_time: i32,
    unseen_ticks: i32,
    pub target_mob: Option<i32>,
    pub unseen_memory_ticks: i32,
}

impl TargetState {
    pub fn new(must_see: bool, must_reach: bool) -> Self {
        TargetState {
            must_see,
            must_reach,
            reach_cache: 0,
            reach_cache_time: 0,
            unseen_ticks: 0,
            target_mob: None,
            unseen_memory_ticks: 60,
        }
    }
    /// vanilla TargetGoal.canContinueToUse
    pub fn can_continue<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let id = m.ai().target.or(self.target_mob);
        let Some(t) = id.and_then(|id| sensing::info(ctx, id)) else { return false };
        if !sensing::can_attack(ctx, e, &t) {
            return false;
        }
        let within = follow_range(e);
        if dist_sqr(e.pos, t.pos) > within * within {
            return false;
        }
        if self.must_see {
            let mut s = std::mem::take(&mut m.ai_mut().sensing);
            let sees = s.has_line_of_sight(e, ctx, &t);
            m.ai_mut().sensing = s;
            if sees {
                self.unseen_ticks = 0;
            } else {
                self.unseen_ticks += 1;
                if self.unseen_ticks > reduced_tick_delay(self.unseen_memory_ticks) {
                    return false;
                }
            }
        }
        set_target(m, e, ctx, Some(t.id));
        true
    }
    pub fn start(&mut self) {
        self.reach_cache = 0;
        self.reach_cache_time = 0;
        self.unseen_ticks = 0;
    }
    pub fn stop<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        set_target(m, e, ctx, None);
        self.target_mob = None;
    }
    /// vanilla TargetGoal.canAttack(target, conditions)
    pub fn can_attack<M: MobLike>(
        &mut self,
        m: &mut M,
        e: &mut EntityBase,
        ctx: &mut Ctx,
        t: &TargetInfo,
        cond: &TargetingConditions,
    ) -> bool {
        let ok = {
            let mut s = std::mem::take(&mut m.ai_mut().sensing);
            let r = cond.test(ctx, Some((e, Some(&mut s))), t, None);
            m.ai_mut().sensing = s;
            r
        };
        if !ok || !m.ai().is_within_home(BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z))) {
            return false;
        }
        if self.must_reach {
            self.reach_cache_time -= 1;
            if self.reach_cache_time <= 0 {
                self.reach_cache = 0;
            }
            if self.reach_cache == 0 {
                self.reach_cache = if self.can_reach(m, e, ctx, t) { 1 } else { 2 };
            }
            if self.reach_cache == 2 {
                return false;
            }
        }
        true
    }
    fn can_reach<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, t: &TargetInfo) -> bool {
        let r = e.liv().random.next_int_bound(5);
        self.reach_cache_time = reduced_tick_delay(10 + r);
        let tp = BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z));
        let mob = m.ai_mut();
        let Some(path) = mob.nav.create_path_to_entity(e, ctx, &mob.malus, tp, 0) else { return false };
        let Some(last) = path.end_node() else { return false };
        let xx = last.x.wrapping_sub(tp.x);
        let zz = last.z.wrapping_sub(tp.z);
        (xx.wrapping_mul(xx).wrapping_add(zz.wrapping_mul(zz))) as f64 <= 2.25
    }
}

/// What a NearestAttackableTargetGoal targets.
#[derive(Clone, Debug)]
pub enum TargetKind {
    Player,
    Kinds(Vec<EntityKind>),
    /// vanilla `Mob.class` (every mob; players and armor stands excluded)
    Mobs,
}

/// Extra target filter (vanilla TargetingConditions.Selector).
pub type Selector = fn(&TargetInfo, &Ctx) -> bool;

/// vanilla NearestAttackableTargetGoal
pub struct NearestAttackableTargetGoal {
    pub kind: TargetKind,
    pub random_interval: i32,
    pub selector: Option<Selector>,
    /// a selector that needs the mob (`MobLike::target_filter(.., id, ..)`, e.g. `isAngryAt`)
    pub mob_filter: Option<u8>,
    pub base: TargetState,
    target: Option<i32>,
}

impl NearestAttackableTargetGoal {
    pub fn new(kind: TargetKind, must_see: bool) -> Box<Self> {
        Self::full(kind, 10, must_see, false, None)
    }
    pub fn full(kind: TargetKind, random_interval: i32, must_see: bool, must_reach: bool, selector: Option<Selector>) -> Box<Self> {
        Box::new(NearestAttackableTargetGoal {
            kind,
            random_interval: reduced_tick_delay(random_interval),
            selector,
            mob_filter: None,
            base: TargetState::new(must_see, must_reach),
            target: None,
        })
    }
    /// A selector answered by [`MobLike::target_filter`] with `id`.
    pub fn with_mob_filter(mut self: Box<Self>, id: u8) -> Box<Self> {
        self.mob_filter = Some(id);
        self
    }
    pub fn players(must_see: bool) -> Box<Self> {
        Self::new(TargetKind::Player, must_see)
    }
}

impl<M: MobLike> Goal<M> for NearestAttackableTargetGoal {
    fn flags(&self) -> u8 {
        flag::TARGET
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if self.random_interval > 0 && e.liv().random.next_int_bound(self.random_interval) != 0 {
            return false;
        }
        let fr = follow_range(e);
        let cond = TargetingConditions::for_combat().range(fr);
        let pos = Vec3::new(e.pos.x, e.eye_y(), e.pos.z);
        let sel = self.selector;
        let mob_filter = self.mob_filter;
        let mut s = std::mem::take(&mut m.ai_mut().sensing);
        let ctx_ref: &Ctx = ctx;
        let m_ref: &M = m;
        let e_ref: &EntityBase = e;
        let selector_fn = move |t: &TargetInfo| {
            sel.is_none_or(|f| f(t, ctx_ref)) && mob_filter.is_none_or(|id| m_ref.target_filter(e_ref, ctx_ref, id, t))
        };
        let selector: Option<&dyn Fn(&TargetInfo) -> bool> = if sel.is_some() || mob_filter.is_some() { Some(&selector_fn) } else { None };
        let found = match &self.kind {
            TargetKind::Player => {
                let list: Vec<TargetInfo> = ctx_ref.level_players().map(|i| sensing::info_player(ctx_ref, i)).collect();
                sensing::nearest_of(ctx_ref, e, &mut s, &list, &cond, pos, selector)
            }
            TargetKind::Kinds(kinds) => {
                let area = e.bb().inflate(fr, fr, fr);
                let list: Vec<TargetInfo> =
                    sensing::living_in(ctx_ref, &area, e.id).into_iter().filter(|t| kinds.contains(&t.kind)).collect();
                sensing::nearest_of(ctx_ref, e, &mut s, &list, &cond, pos, selector)
            }
            TargetKind::Mobs => {
                let area = e.bb().inflate(fr, fr, fr);
                let stand = crate::entity::types::kind("minecraft:armor_stand");
                let list: Vec<TargetInfo> =
                    sensing::living_in(ctx_ref, &area, e.id).into_iter().filter(|t| !t.is_player() && t.kind != stand).collect();
                sensing::nearest_of(ctx_ref, e, &mut s, &list, &cond, pos, selector)
            }
        };
        m.ai_mut().sensing = s;
        self.target = found.map(|t| t.id);
        self.target.is_some()
    }
    fn can_continue_to_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.base.can_continue(m, e, ctx)
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        set_target(m, e, ctx, self.target);
        self.base.start();
    }
    fn stop(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        self.base.stop(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "nearest_attackable_target"
    }
}

/// vanilla HurtByTargetGoal
pub struct HurtByTargetGoal {
    pub ignore_damage_from: Vec<EntityKind>,
    pub alert_same_type: bool,
    /// vanilla getEntitiesOfClass(mob.getClass()): the kinds that count as the same class
    pub alert_kinds: Vec<EntityKind>,
    pub ignore_alert: Vec<EntityKind>,
    pub base: TargetState,
    timestamp: i32,
}

impl HurtByTargetGoal {
    pub fn new(ignore_damage_from: Vec<EntityKind>) -> Box<Self> {
        Box::new(HurtByTargetGoal {
            ignore_damage_from,
            alert_same_type: false,
            alert_kinds: Vec::new(),
            ignore_alert: Vec::new(),
            base: TargetState::new(true, false),
            timestamp: 0,
        })
    }
    /// vanilla setAlertOthers(exceptTheseTypes): `same_class` = kinds that are instances of the
    /// mob's class.
    pub fn alert_others(mut self: Box<Self>, same_class: Vec<EntityKind>, except: Vec<EntityKind>) -> Box<Self> {
        self.alert_same_type = true;
        self.alert_kinds = same_class;
        self.ignore_alert = except;
        self
    }
}

impl<M: MobLike> Goal<M> for HurtByTargetGoal {
    fn flags(&self) -> u8 {
        flag::TARGET
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let st = e.liv();
        let ts = st.last_hurt_by_mob_timestamp;
        let Some((id, _)) = st.last_hurt_by_mob else { return false };
        if ts == self.timestamp {
            return false;
        }
        let Some(t) = sensing::info(ctx, id) else { return false };
        if t.is_player() && ctx.rule_bool("universal_anger") {
            return false;
        }
        if self.ignore_damage_from.contains(&t.kind) {
            return false;
        }
        let cond = TargetingConditions::for_combat().ignore_line_of_sight().ignore_invisibility_testing();
        self.base.can_attack(m, e, ctx, &t, &cond)
    }
    fn can_continue_to_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.base.can_continue(m, e, ctx)
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let by = e.liv().last_hurt_by_mob.map(|(id, _)| id);
        set_target(m, e, ctx, by);
        self.base.target_mob = m.ai().target;
        self.timestamp = e.liv().last_hurt_by_mob_timestamp;
        self.base.unseen_memory_ticks = 300;
        if self.alert_same_type
            && let Some(by) = by
        {
            alert_others(e, ctx, by, &self.alert_kinds, &self.ignore_alert);
        }
        self.base.start();
    }
    fn stop(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        self.base.stop(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "hurt_by_target"
    }
}

/// vanilla HurtByTargetGoal.alertOthers: same-class mobs within follow range (±10 y) without a
/// target get the attacker as target.
fn alert_others(e: &EntityBase, ctx: &mut Ctx, attacker: i32, same_class: &[EntityKind], except: &[EntityKind]) {
    let within = follow_range(e);
    let base = Aabb::new(e.pos.x, e.pos.y, e.pos.z, e.pos.x + 1.0, e.pos.y + 1.0, e.pos.z + 1.0);
    let area = base.inflate(within, 10.0, within);
    let mut hs = Vec::new();
    ctx.level.entities.query(&area, |h, o| {
        if o.base.id != e.id && same_class.contains(&o.base.kind) && o.base.bb().intersects(&area) {
            hs.push(h);
        }
        hs.len() < 1024
    });
    let valid = sensing::is_valid_target(ctx, attacker);
    for h in hs {
        let Some(o) = ctx.level.entities.get_mut(h) else { continue };
        if except.contains(&o.base.kind) {
            continue;
        }
        if let Some(mob) = o.logic.mob_mut()
            && mob.target.is_none()
            && valid
        {
            mob.target = Some(attacker);
        }
    }
}

// ---- PanicGoal --------------------------------------------------------------------------------

/// vanilla PanicGoal (default trigger: `#minecraft:panic_causes` damage)
pub struct PanicGoal {
    pub speed: f64,
    pub tag: u32,
    pos: Vec3,
    pub running: bool,
}

impl PanicGoal {
    pub fn new(speed: f64) -> Box<Self> {
        Box::new(PanicGoal { speed, tag: crate::entity::damage::tag::PANIC_CAUSES, pos: Vec3::ZERO, running: false })
    }
}

/// vanilla BlockPos.withinBoxByManhattanDistance / manhattanOrdered iteration order.
pub fn manhattan_ordered(origin: BlockPos, rx: i32, ry: i32, rz: i32, max_depth: i32) -> Vec<BlockPos> {
    let mut out = Vec::new();
    for depth in 0..=max_depth {
        let max_x = rx.min(depth);
        for x in -max_x..=max_x {
            let max_y = ry.min(depth - x.abs());
            let mut y = -max_y;
            while y <= max_y {
                let z = depth - x.abs() - y.abs();
                if z <= rz {
                    out.push(BlockPos::new(origin.x + x, origin.y + y, origin.z + z));
                    if z != 0 {
                        out.push(BlockPos::new(origin.x + x, origin.y + y, origin.z - z));
                    }
                }
                y += 1;
            }
        }
    }
    out
}

/// vanilla PanicGoal.lookForWater
pub fn look_for_water(ctx: &Ctx, e: &EntityBase, xz: i32) -> Option<BlockPos> {
    let p = e.block_position();
    let s = ctx.block_state(p);
    if !crate::block::collision_shape(s, p, &Default::default()).is_empty() {
        return None;
    }
    manhattan_ordered(p, xz, 1, xz, xz + 1 + xz).into_iter().find(|b| crate::fluid::fluid_state(ctx.block_state(*b)).is_water())
}

impl<M: MobLike> Goal<M> for PanicGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let gt = ctx.game_time();
        let panic = e.liv().last_damage_source(gt).is_some_and(|s| s.is(self.tag));
        if !panic {
            return false;
        }
        if is_on_fire(e)
            && let Some(w) = look_for_water(ctx, e, 5)
        {
            self.pos = Vec3::new(w.x as f64, w.y as f64, w.z as f64);
            return true;
        }
        let w = m.walk_weight();
        match random_pos::default_pos(e, m.ai(), ctx, 5, 4, &w) {
            Some(p) => {
                self.pos = p;
                true
            }
            None => false,
        }
    }
    fn can_continue_to_use(&mut self, m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !m.ai().nav.is_done()
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let p = self.pos;
        let mob = m.ai_mut();
        mob.nav.move_to_pos(e, ctx, &mob.malus, p.x, p.y, p.z, 1, self.speed);
        mob.panicking = true;
        self.running = true;
    }
    fn stop(&mut self, m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.ai_mut().panicking = false;
        self.running = false;
    }
    fn name(&self) -> &'static str {
        "panic"
    }
}

// ---- MoveToBlockGoal / RemoveBlockGoal ---------------------------------------------------------

/// vanilla MoveToBlockGoal state (search range, stay/try ticks).
#[derive(Clone, Debug)]
pub struct MoveToBlock {
    pub speed: f64,
    pub next_start_tick: i32,
    pub try_ticks: i32,
    max_stay_ticks: i32,
    pub block_pos: BlockPos,
    reached: bool,
    search_range: i32,
    vertical_search_range: i32,
    pub vertical_search_start: i32,
    pub accepted_distance: f64,
}

impl MoveToBlock {
    pub fn new(speed: f64, search_range: i32, vertical: i32) -> Self {
        MoveToBlock {
            speed,
            next_start_tick: 0,
            try_ticks: 0,
            max_stay_ticks: 0,
            block_pos: BlockPos::new(0, 0, 0),
            reached: false,
            search_range,
            vertical_search_range: vertical,
            vertical_search_start: 0,
            accepted_distance: 1.0,
        }
    }
    /// vanilla nextStartTick(mob)
    pub fn next_start(e: &mut EntityBase) -> i32 {
        let r = e.liv().random.next_int_bound(200);
        reduced_tick_delay(200 + r)
    }
    /// vanilla findNearestBlock (ring search, y order 0, 1, -1, 2, -2, …)
    pub fn find_nearest(&mut self, e: &EntityBase, m: &super::Mob, valid: impl Fn(BlockPos) -> bool) -> bool {
        let base = e.block_position();
        let mut y = self.vertical_search_start;
        while y <= self.vertical_search_range {
            for r in 0..self.search_range {
                let mut x = 0;
                while x <= r {
                    let mut z = if x < r && x > -r { r } else { 0 };
                    while z <= r {
                        let p = BlockPos::new(base.x + x, base.y + y - 1, base.z + z);
                        if m.is_within_home(p) && valid(p) {
                            self.block_pos = p;
                            return true;
                        }
                        z = if z > 0 { -z } else { 1 - z };
                    }
                    x = if x > 0 { -x } else { 1 - x };
                }
            }
            y = if y > 0 { -y } else { 1 - y };
        }
        false
    }
    /// vanilla start(): moveMobToBlock + stay ticks
    pub fn start<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let b = self.block_pos;
        let mob = m.ai_mut();
        mob.nav.move_to_pos(e, ctx, &mob.malus, b.x as f64 + 0.5, (b.y + 1) as f64, b.z as f64 + 0.5, 1, self.speed);
        self.try_ticks = 0;
        let r = &mut e.liv().random;
        let inner = r.next_int_bound(1200) + 1200;
        self.max_stay_ticks = r.next_int_bound(inner) + 1200;
    }
    pub fn can_continue(&self, valid: bool) -> bool {
        self.try_ticks >= -self.max_stay_ticks && self.try_ticks <= 1200 && valid
    }
    /// vanilla tick() (move target = block above)
    pub fn tick<M: MobLike>(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let t = BlockPos::new(self.block_pos.x, self.block_pos.y + 1, self.block_pos.z);
        // vanilla closerToCenterThan(position, acceptedDistance)
        let (dx, dy, dz) = (t.x as f64 + 0.5 - e.pos.x, t.y as f64 + 0.5 - e.pos.y, t.z as f64 + 0.5 - e.pos.z);
        if dx * dx + dy * dy + dz * dz >= self.accepted_distance * self.accepted_distance {
            self.reached = false;
            self.try_ticks += 1;
            if self.try_ticks % 40 == 0 {
                let mob = m.ai_mut();
                mob.nav.move_to_pos(e, ctx, &mob.malus, t.x as f64 + 0.5, t.y as f64, t.z as f64 + 0.5, 1, self.speed);
            }
            return;
        }
        self.reached = true;
        self.try_ticks -= 1;
    }
    pub fn reached(&self) -> bool {
        self.reached
    }
}

/// vanilla RemoveBlockGoal (zombies: ZombieAttackTurtleEggGoal with the zombie egg sounds)
pub struct RemoveBlockGoal {
    pub block: mc_data::Block,
    base: MoveToBlock,
    ticks_since_reached: i32,
    zombie_sounds: bool,
}

impl RemoveBlockGoal {
    pub fn new(block: mc_data::Block, speed: f64, vertical: i32, accepted_distance: f64, zombie_sounds: bool) -> Box<Self> {
        let mut base = MoveToBlock::new(speed, 24, vertical);
        base.accepted_distance = accepted_distance;
        Box::new(RemoveBlockGoal { block, base, ticks_since_reached: 0, zombie_sounds })
    }
    fn valid(ctx: &Ctx, block: mc_data::Block, p: BlockPos) -> bool {
        ctx.is_loaded(p)
            && ctx.block_state(p).block() == block
            && ctx.block_state(BlockPos::new(p.x, p.y + 1, p.z)).is_air()
            && ctx.block_state(BlockPos::new(p.x, p.y + 2, p.z)).is_air()
    }
    fn pos_with_block(ctx: &Ctx, block: mc_data::Block, p: BlockPos) -> Option<BlockPos> {
        if ctx.block_state(p).block() == block {
            return Some(p);
        }
        let n = [
            BlockPos::new(p.x, p.y - 1, p.z),
            BlockPos::new(p.x - 1, p.y, p.z),
            BlockPos::new(p.x + 1, p.y, p.z),
            BlockPos::new(p.x, p.y, p.z - 1),
            BlockPos::new(p.x, p.y, p.z + 1),
            BlockPos::new(p.x, p.y - 2, p.z),
        ];
        n.into_iter().find(|q| ctx.block_state(*q).block() == block)
    }
}

impl<M: MobLike> Goal<M> for RemoveBlockGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::JUMP
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !ctx.rule_bool("minecraft:mob_griefing") {
            return false;
        }
        if self.base.next_start_tick > 0 {
            self.base.next_start_tick -= 1;
            return false;
        }
        let block = self.block;
        let found = {
            let c: &Ctx = ctx;
            self.base.find_nearest(e, m.ai(), |p| Self::valid(c, block, p))
        };
        if found {
            self.base.next_start_tick = reduced_tick_delay(20);
            return true;
        }
        self.base.next_start_tick = MoveToBlock::next_start(e);
        false
    }
    fn can_continue_to_use(&mut self, _m: &mut M, _e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let v = Self::valid(ctx, self.block, self.base.block_pos);
        self.base.can_continue(v)
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        self.base.start(m, e, ctx);
        self.ticks_since_reached = 0;
    }
    fn stop(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) {
        e.fall_distance = 1.0;
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        self.base.tick(m, e, ctx);
        let eat = Self::pos_with_block(ctx, self.block, e.block_position());
        let (Some(eat), true) = (eat, self.base.reached()) else { return };
        if self.ticks_since_reached > 0 {
            e.delta = Vec3::new(e.delta.x, 0.3, e.delta.z);
            let r = &mut e.liv().random;
            let (a, b, c) =
                ((r.next_float() as f64 - 0.5) * 0.08, (r.next_float() as f64 - 0.5) * 0.08, (r.next_float() as f64 - 0.5) * 0.08);
            let particle = crate::combat::packets::item_particle("minecraft:egg");
            crate::combat::packets::send_particles(
                ctx,
                particle,
                Vec3::new(eat.x as f64 + 0.5, eat.y as f64 + 0.7, eat.z as f64 + 0.5),
                3,
                [a, b, c],
                0.15000000596046448,
            );
        }
        if self.ticks_since_reached % 2 == 0 {
            e.delta = Vec3::new(e.delta.x, -0.3, e.delta.z);
            if self.ticks_since_reached % 6 == 0 && self.zombie_sounds {
                let pitch = 0.9 + e.liv().random.next_float() * 0.2;
                ctx.play_block_sound(
                    None,
                    self.base.block_pos,
                    "minecraft:entity.zombie.destroy_egg",
                    crate::game::ctx::sound_source::HOSTILE,
                    0.5,
                    pitch,
                );
            }
        }
        if self.ticks_since_reached > 60 {
            ctx.remove_block(eat, false);
            for _ in 0..20 {
                let r = &mut e.liv().random;
                let (xa, ya, za) = (r.next_gaussian() * 0.02, r.next_gaussian() * 0.02, r.next_gaussian() * 0.02);
                crate::combat::packets::send_particles(
                    ctx,
                    crate::combat::packets::simple_particle("minecraft:poof"),
                    Vec3::new(eat.x as f64 + 0.5, eat.y as f64, eat.z as f64 + 0.5),
                    1,
                    [xa, ya, za],
                    0.15000000596046448,
                );
            }
            if self.zombie_sounds {
                let pitch = 0.9 + ctx.level.random.next_float() * 0.2;
                ctx.play_block_sound(None, eat, "minecraft:entity.turtle.egg_break", crate::game::ctx::sound_source::BLOCKS, 0.7, pitch);
            }
        }
        self.ticks_since_reached += 1;
    }
    fn name(&self) -> &'static str {
        "remove_block"
    }
}

// ---- SpearUseGoal / MoveThroughVillageGoal (gates) ---------------------------------------------

/// vanilla SpearUseGoal: usable with a target and a `kinetic_weapon` main hand. The kinetic
/// spear state machine is not implemented: the goal never starts (logged once) and the mob
/// falls back to its melee goal.
pub struct SpearUseGoal;

impl SpearUseGoal {
    pub fn new() -> Box<Self> {
        Box::new(SpearUseGoal)
    }
}

impl<M: MobLike> Goal<M> for SpearUseGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        let spear =
            e.living.as_deref().is_some_and(|l| crate::combat::items::component(l.main_hand(), "minecraft:kinetic_weapon").is_some());
        if m.ai().target.is_some() && spear {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: SpearUseGoal (kinetic spear attacks by mobs); using melee"));
        }
        false
    }
    fn name(&self) -> &'static str {
        "spear_use"
    }
}

/// vanilla MoveThroughVillageGoal: only at night, only close to a village. Villages come from
/// POI sections (mc-anvil POI storage is not wired into the level): `isCloseToVillage` is false,
/// so the goal never starts (logged once when it would have needed the POI data).
pub struct MoveThroughVillageGoal {
    pub speed: f64,
    pub only_at_night: bool,
    pub distance_to_poi: i32,
}

impl MoveThroughVillageGoal {
    pub fn new(speed: f64, only_at_night: bool, distance_to_poi: i32) -> Box<Self> {
        Box::new(MoveThroughVillageGoal { speed, only_at_night, distance_to_poi })
    }
}

impl<M: MobLike> Goal<M> for MoveThroughVillageGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, _m: &mut M, _e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if self.only_at_night && sensing::is_bright_outside(ctx) {
            return false;
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!("unimplemented: ServerLevel.isCloseToVillage (POI sections); MoveThroughVillageGoal never starts")
        });
        false
    }
    fn name(&self) -> &'static str {
        "move_through_village"
    }
}

// ---- AvoidEntityGoal --------------------------------------------------------------------------

/// vanilla AvoidEntityGoal (default `predicateOnAvoidEntity` = NO_CREATIVE_OR_SPECTATOR): flee
/// from the nearest entity of `kind` within `max_dist` to a `DefaultRandomPos.getPosAway(16, 7)`
/// position, sprinting while it is closer than 7 blocks.
pub struct AvoidEntityGoal {
    pub kind: TargetKind,
    pub max_dist: f32,
    pub walk_speed: f64,
    pub sprint_speed: f64,
    pub selector: Option<Selector>,
    to_avoid: Option<i32>,
    path: Option<Path>,
}

impl AvoidEntityGoal {
    pub fn new(kind: TargetKind, max_dist: f32, walk_speed: f64, sprint_speed: f64) -> Box<Self> {
        Box::new(AvoidEntityGoal { kind, max_dist, walk_speed, sprint_speed, selector: None, to_avoid: None, path: None })
    }
}

impl<M: MobLike> Goal<M> for AvoidEntityGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let md = self.max_dist as f64;
        let area = e.bb().inflate(md, 3.0, md);
        let list: Vec<TargetInfo> = match &self.kind {
            TargetKind::Player => ctx.level_players().map(|i| sensing::info_player(ctx, i)).filter(|t| t.bb.intersects(&area)).collect(),
            TargetKind::Kinds(kinds) => sensing::living_in(ctx, &area, e.id).into_iter().filter(|t| kinds.contains(&t.kind)).collect(),
            TargetKind::Mobs => {
                let stand = crate::entity::types::kind("minecraft:armor_stand");
                sensing::living_in(ctx, &area, e.id).into_iter().filter(|t| !t.is_player() && t.kind != stand).collect()
            }
        };
        let cond = TargetingConditions::for_combat().range(md);
        let sel = self.selector;
        let ctx_ref: &Ctx = ctx;
        let filter = move |t: &TargetInfo| sensing::no_creative_or_spectator(t) && sel.is_none_or(|f| f(t, ctx_ref));
        let mut s = std::mem::take(&mut m.ai_mut().sensing);
        let found = sensing::nearest_of(ctx_ref, e, &mut s, &list, &cond, e.pos, Some(&filter));
        m.ai_mut().sensing = s;
        let Some(t) = found else {
            self.to_avoid = None;
            return false;
        };
        self.to_avoid = Some(t.id);
        let w = m.walk_weight();
        let Some(away) = random_pos::default_pos_away(e, m.ai(), ctx, 16, 7, t.pos, &w) else { return false };
        if dist_sqr(t.pos, away) < dist_sqr(t.pos, e.pos) {
            return false;
        }
        let mob = m.ai_mut();
        let bp = BlockPos::new(floor(away.x), floor(away.y), floor(away.z));
        self.path = mob.nav.create_path_to(e, ctx, &mob.malus, bp, 0);
        self.path.is_some()
    }
    fn can_continue_to_use(&mut self, m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !m.ai().nav.is_done()
    }
    fn start(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let p = self.path.take();
        m.ai_mut().nav.move_to_path(e, ctx, p, self.walk_speed);
    }
    fn stop(&mut self, _m: &mut M, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.to_avoid = None;
    }
    fn tick(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = self.to_avoid.and_then(|id| sensing::info(ctx, id)) else { return };
        let speed = if dist_sqr(e.pos, t.pos) < 49.0 { self.sprint_speed } else { self.walk_speed };
        m.ai_mut().nav.speed_modifier = speed;
    }
    fn name(&self) -> &'static str {
        "avoid_entity"
    }
}

// ---- LeapAtTargetGoal -------------------------------------------------------------------------

/// vanilla LeapAtTargetGoal (spiders, ocelots, wolves)
pub struct LeapAtTargetGoal {
    pub yd: f32,
    target: Option<i32>,
}

impl LeapAtTargetGoal {
    pub fn new(yd: f32) -> Box<Self> {
        Box::new(LeapAtTargetGoal { yd, target: None })
    }
}

impl<M: MobLike> Goal<M> for LeapAtTargetGoal {
    fn flags(&self) -> u8 {
        flag::JUMP | flag::MOVE
    }
    fn can_use(&mut self, m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some(t) = target_info(m, ctx) else {
            self.target = None;
            return false;
        };
        self.target = Some(t.id);
        let d = dist_sqr(e.pos, t.pos);
        // short-circuit order: the random is only drawn in range and on the ground
        !(d < 4.0 || d > 16.0 || !e.on_ground || e.liv().random.next_int_bound(reduced_tick_delay(5)) != 0)
    }
    fn can_continue_to_use(&mut self, _m: &mut M, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !e.on_ground
    }
    fn start(&mut self, _m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) else { return };
        let movement = e.delta;
        let mut d = Vec3::new(t.pos.x - e.pos.x, 0.0, t.pos.z - e.pos.z);
        if d.x * d.x + d.y * d.y + d.z * d.z > 1.0E-7 {
            d = crate::physics::vec::add(
                crate::physics::vec::scale(crate::physics::vec::normalize(d), 0.4),
                crate::physics::vec::scale(movement, 0.2),
            );
        }
        e.delta = Vec3::new(d.x, self.yd as f64, d.z);
    }
    fn name(&self) -> &'static str {
        "leap_at_target"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manhattan_order_matches_vanilla_prefix() {
        // vanilla BlockPos.withinBoxByManhattanDistance(origin, 1, 1, 1): depth 0, then depth 1 in
        // x-major, y-minor order with z mirrored right after a positive z.
        let v = manhattan_ordered(BlockPos::new(0, 0, 0), 1, 1, 1, 3);
        let first: Vec<(i32, i32, i32)> = v.iter().take(7).map(|p| (p.x, p.y, p.z)).collect();
        assert_eq!(first, vec![(0, 0, 0), (-1, 0, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1), (0, 1, 0), (1, 0, 0)]);
        assert_eq!(v.len(), 27);
    }
}
