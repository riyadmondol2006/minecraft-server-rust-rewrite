//! vanilla `Spider` and `CaveSpider` (`net.minecraft.world.entity.monster.spider`).
//!
//! Wall climbing (`setClimbing(horizontalCollision)` → `onClimbable`), `WallClimberNavigation`,
//! leaping, the light-dependent target / attack goals, poison immunity, the hard-difficulty spawn
//! effect shared by a spawn group, cave spider poison.
//!
//! Not simulated (explicit): spider jockeys (skeletons are not simulated: the 1 % roll is drawn,
//! the rider is skipped and logged), the cobweb exemption of `makeStuckInBlock` (cobwebs do not
//! slow anything in mcrs yet), step sounds (no mob plays step sounds yet). The armadillo
//! avoidance goal is registered; armadillos are not simulated, so it never triggers.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use crate::entity::ai::goal::{Goal, GoalSelector};
use crate::entity::ai::goals::{
    AvoidEntityGoal, FloatGoal, HurtByTargetGoal, LeapAtTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal,
    RandomLookAroundGoal, RandomStrollGoal, TargetKind,
};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::{Mob, MobLike, random_pos, sensing};
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::effects::{EffectInstance, id};
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;

/// Spider synched data (after Mob's flags at 15): bit 0 = climbing
pub mod data {
    pub const FLAGS: u8 = 16;
}

pub struct Spider {
    pub mob: Mob,
    goals: GoalSelector<Spider>,
    targets: GoalSelector<Spider>,
    pub cave: bool,
}

impl Spider {
    pub fn new(cave: bool) -> Spider {
        let k = if cave { kind("minecraft:cave_spider") } else { kind("minecraft:spider") };
        let mut mob = Mob::new(k, NavKind::WallClimber);
        mob.xp_reward = 5;
        Spider { mob, goals: GoalSelector::default(), targets: GoalSelector::default(), cave }
    }
    pub fn is_climbing(e: &EntityBase) -> bool {
        e.data.byte(data::FLAGS) & 1 != 0
    }
    /// vanilla setClimbing
    pub fn set_climbing(e: &mut EntityBase, v: bool) {
        let f = e.data.byte(data::FLAGS);
        e.data.set(data::FLAGS, DataValue::Byte(if v { f | 1 } else { f & !1 }));
        e.climbing_override = Some(v);
    }
}

impl HurtHooks for Spider {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some("minecraft:entity.spider.hurt".into())
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.spider.death".into())
    }
    fn experience_reward(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) -> i32 {
        crate::entity::ai::base_experience_reward(&self.mob, e)
    }
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, killed_by_player: bool) {
        crate::entity::ai::drop_mob_equipment(&self.mob, e, ctx, killed_by_player);
    }
    fn should_drop_loot(&self, _e: &EntityBase, ctx: &Ctx) -> bool {
        ctx.rule_bool("minecraft:mob_drops")
    }
}

impl MobLike for Spider {
    fn ai(&self) -> &Mob {
        &self.mob
    }
    fn ai_mut(&mut self) -> &mut Mob {
        &mut self.mob
    }
    fn goals(&mut self) -> &mut GoalSelector<Self> {
        &mut self.goals
    }
    fn target_goals(&mut self) -> &mut GoalSelector<Self> {
        &mut self.targets
    }
    fn register_goals(&mut self, e: &mut EntityBase) {
        // the climbing flag is the onClimbable source from the first tick on
        e.climbing_override = Some(Self::is_climbing(e));
        let float = FloatGoal::new(self);
        self.goals.add(1, float);
        let mut avoid = AvoidEntityGoal::new(TargetKind::Kinds(vec![kind("minecraft:armadillo")]), 6.0, 1.0, 1.2);
        avoid.selector = Some(|_, _| {
            // vanilla: !armadillo.isScared() (armadillos are not simulated)
            true
        });
        self.goals.add(2, avoid);
        self.goals.add(3, LeapAtTargetGoal::new(0.4));
        self.goals.add(4, Box::new(SpiderAttackGoal { inner: MeleeAttackGoal::new(1.0, true) }));
        self.goals.add(5, RandomStrollGoal::water_avoiding(0.8));
        self.goals.add(6, LookAtPlayerGoal::player(8.0));
        self.goals.add(6, RandomLookAroundGoal::new());
        self.targets.add(1, HurtByTargetGoal::new(Vec::new()));
        self.targets.add(2, Box::new(SpiderTargetGoal { inner: NearestAttackableTargetGoal::players(true) }));
        self.targets.add(
            3,
            Box::new(SpiderTargetGoal {
                inner: NearestAttackableTargetGoal::new(TargetKind::Kinds(vec![kind("minecraft:iron_golem")]), true),
            }),
        );
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.spider.ambient".into())
    }
    /// vanilla Spider.tick: after super.tick(), climbing = horizontalCollision
    fn after_tick(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) {
        let hc = e.horizontal_collision;
        Self::set_climbing(e, hc);
    }
    fn walk_weight(&self) -> fn(&Ctx, mc_protocol::types::BlockPos) -> f64 {
        random_pos::monster_weight
    }
    fn is_monster(&self) -> bool {
        true
    }
    fn do_hurt_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: crate::combat::Target) -> bool {
        if !crate::combat::attack::mob_do_hurt_target(ctx, e, target) {
            return false;
        }
        if self.cave {
            // vanilla CaveSpider.doHurtTarget: poison 7 s (normal) / 15 s (hard)
            let secs = match ctx.world.difficulty as i32 {
                2 => 7,
                3 => 15,
                _ => 0,
            };
            if secs > 0 {
                crate::combat::add_effect_to(ctx, target, EffectInstance::simple(id::POISON, secs * 20, 0), Some(e.id));
            }
        }
        true
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::FLAGS, DataValue::Byte(0));
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance, _reason: SpawnReason, group: &mut GroupData) {
        // vanilla CaveSpider.finalizeSpawn returns the group data untouched (no super call)
        if self.cave {
            return;
        }
        super::base_finalize(self, e, ctx);
        if ctx.level.random.next_int_bound(100) == 0 {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: spider jockeys (skeletons are not simulated)"));
        }
        if group.spider.is_none() {
            let mut effect = None;
            if ctx.world.difficulty as i32 == 3 && ctx.level.random.next_float() < 0.1 * d.special_multiplier() {
                // SpiderEffectsGroupData.setRandomEffect
                let sel = ctx.level.random.next_int_bound(5);
                effect = Some(match sel {
                    0 | 1 => id::SPEED,
                    2 => id::STRENGTH,
                    3 => id::REGENERATION,
                    _ => id::INVISIBILITY,
                });
            }
            group.spider = Some(effect);
        }
        if let Some(Some(effect)) = group.spider {
            let k = e.kind;
            let st = e.liv();
            st.add_effect(k, EffectInstance::simple(effect, -1, 0));
        }
    }
}

/// vanilla Spider.SpiderAttackGoal: MeleeAttackGoal(1.0, true); in light ≥ 0.5 a 1 % chance per
/// check to give up the target.
struct SpiderAttackGoal {
    inner: Box<MeleeAttackGoal>,
}

impl Goal<Spider> for SpiderAttackGoal {
    fn flags(&self) -> u8 {
        <MeleeAttackGoal as Goal<Spider>>::flags(&self.inner)
    }
    fn can_use(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        // && !isVehicle (no passengers in mcrs)
        self.inner.can_use(m, e, ctx)
    }
    fn can_continue_to_use(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let br = sensing::light_level_dependent_magic_value(ctx, e);
        if br >= 0.5 && e.liv().random.next_int_bound(100) == 0 {
            crate::entity::ai::set_target(m, e, ctx, None);
            return false;
        }
        self.inner.can_continue_to_use(m, e, ctx)
    }
    fn start(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) {
        self.inner.start(m, e, ctx);
    }
    fn stop(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) {
        self.inner.stop(m, e, ctx);
    }
    fn requires_update_every_tick(&self) -> bool {
        <MeleeAttackGoal as Goal<Spider>>::requires_update_every_tick(&self.inner)
    }
    fn tick(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) {
        self.inner.tick(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "spider_attack"
    }
}

/// vanilla Spider.SpiderTargetGoal: NearestAttackableTargetGoal(type, true) only in darkness
struct SpiderTargetGoal {
    inner: Box<NearestAttackableTargetGoal>,
}

impl Goal<Spider> for SpiderTargetGoal {
    fn flags(&self) -> u8 {
        <NearestAttackableTargetGoal as Goal<Spider>>::flags(&self.inner)
    }
    fn can_use(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if sensing::light_level_dependent_magic_value(ctx, e) >= 0.5 {
            return false;
        }
        self.inner.can_use(m, e, ctx)
    }
    fn can_continue_to_use(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.inner.can_continue_to_use(m, e, ctx)
    }
    fn start(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) {
        self.inner.start(m, e, ctx);
    }
    fn stop(&mut self, m: &mut Spider, e: &mut EntityBase, ctx: &mut Ctx) {
        self.inner.stop(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "spider_target"
    }
}

crate::impl_mob_logic!(Spider);
