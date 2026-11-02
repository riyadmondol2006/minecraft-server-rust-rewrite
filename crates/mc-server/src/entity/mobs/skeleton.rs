//! vanilla `AbstractSkeleton` and its subclasses `Skeleton`, `Stray`, `Bogged`,
//! `WitherSkeleton` (`net.minecraft.world.entity.monster.skeleton`), with `RangedBowAttackGoal`,
//! `RestrictSunGoal` and `FleeSunGoal`.
//!
//! Bows: drawing (`startUsingItem`, ≥ 20 ticks, `BowItem.getPowerForTime`), strafing, the
//! difficulty-dependent attack interval, `performRangedAttack` (arrow from the eyes, base damage
//! from the power and difficulty, the 1.6 speed / `14 − 4 × difficulty` spread shot). The weapon
//! goal is reassessed when the hand item changes between a bow and something else (vanilla
//! `onEquipItem`; mcrs checks at the start of each tick). Skeletons freeze into strays in powder
//! snow (140 + 300 ticks). Bogged can be sheared (`shearing/bogged`).
//!
//! Not simulated (explicit): the arrows' potion effects are applied on hit, but the tipped-arrow
//! color / pickup item are not (Arrow potion contents, logged in `arrow.rs`); step sounds;
//! skeleton horses / jockeys; loot pickup (logged by the Mob base). Wolf, piglin and turtle
//! goals are registered; those mobs are not simulated, so they never trigger.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::InteractionResult;
use crate::combat::items::Slot;
use crate::entity::ai::goal::{Goal, GoalSelector, flag};
use crate::entity::ai::goals::{
    AvoidEntityGoal, HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal, RandomLookAroundGoal,
    RandomStrollGoal, TargetKind, target_info,
};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::sensing::{self, TargetInfo};
use crate::entity::ai::{Mob, MobLike, random_pos};
use crate::entity::attributes::attr;
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::effects::{EffectInstance, id};
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::physics::floor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Skeleton,
    Stray,
    Bogged,
    Wither,
}

/// Skeleton (stray conversion) / Bogged (sheared) synched data after the Mob flags
pub mod data {
    pub const SLOT_16: u8 = 16;
}

pub struct Skeleton {
    pub mob: Mob,
    goals: GoalSelector<Skeleton>,
    targets: GoalSelector<Skeleton>,
    pub variant: Variant,
    /// Skeleton freezing ConversionTracker: affliction time ("FreezingTime") / conversion time
    pub freezing_time: i32,
    pub conversion_time: i32,
    /// the hand weapon the goal set was built for (vanilla reassessWeaponGoal)
    weapon_is_bow: Option<bool>,
}

const SKELETON_KEYS: &[&str] = &["FreezingTime", "StrayConversionTime"];
const BOGGED_KEYS: &[&str] = &["sheared"];

impl Skeleton {
    pub fn new(variant: Variant) -> Skeleton {
        let k = kind(match variant {
            Variant::Skeleton => "minecraft:skeleton",
            Variant::Stray => "minecraft:stray",
            Variant::Bogged => "minecraft:bogged",
            Variant::Wither => "minecraft:wither_skeleton",
        });
        let mut mob = Mob::new(k, NavKind::Ground);
        mob.xp_reward = 5;
        if variant == Variant::Wither {
            // WitherSkeleton: setPathfindingMalus(LAVA, 8)
            mob.malus.set(crate::entity::ai::nav::PathType::Lava, 8.0);
        }
        Skeleton {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            variant,
            freezing_time: 0,
            conversion_time: 0,
            weapon_is_bow: None,
        }
    }
    fn name(&self) -> &'static str {
        match self.variant {
            Variant::Skeleton => "skeleton",
            Variant::Stray => "stray",
            Variant::Bogged => "bogged",
            Variant::Wither => "wither_skeleton",
        }
    }
    fn holding_bow(e: &EntityBase) -> bool {
        let st = e.living.as_deref();
        st.is_some_and(|l| {
            l.equipment[Slot::MainHand as usize].item_name() == "minecraft:bow"
                || l.equipment[Slot::OffHand as usize].item_name() == "minecraft:bow"
        })
    }
    /// vanilla getHardAttackInterval / getAttackInterval
    fn attack_interval(&self, hard: bool) -> i32 {
        match (self.variant, hard) {
            (Variant::Bogged, true) => 50,
            (Variant::Bogged, false) => 70,
            (_, true) => 20,
            (_, false) => 40,
        }
    }
    /// vanilla reassessWeaponGoal: the bow goal (priority 4) or the melee goal, re-added last
    fn reassess_weapon_goal(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let mut g = std::mem::take(&mut self.goals);
        g.remove("ranged_bow_attack", self, e, ctx);
        g.remove("melee_attack", self, e, ctx);
        let main_bow = e.liv().equipment[Slot::MainHand as usize].item_name() == "minecraft:bow";
        let used = if main_bow { Slot::MainHand } else { Slot::OffHand };
        let bow = e.liv().equipment[used as usize].item_name() == "minecraft:bow";
        if bow {
            let hard = ctx.world.difficulty as i32 == 3;
            let interval = self.attack_interval(hard);
            g.add(4, Box::new(RangedBowAttackGoal::new(1.0, interval, 15.0)));
        } else {
            g.add(4, MeleeAttackGoal::new(1.2, false));
        }
        self.goals = g;
        self.weapon_is_bow = Some(bow);
    }
    /// vanilla AbstractSkeleton.performRangedAttack (+ the subclass getArrow tweaks)
    fn perform_ranged_attack(&mut self, e: &mut EntityBase, ctx: &mut Ctx, t: &TargetInfo, power: f32) {
        let main_bow = e.liv().equipment[Slot::MainHand as usize].item_name() == "minecraft:bow";
        let hand = if main_bow { Slot::MainHand } else { Slot::OffHand };
        let bow = e.liv().equipment[hand as usize].clone();
        // Monster.getProjectile: arrows held in a hand (#arrows), else a plain arrow
        let other = if main_bow { Slot::OffHand } else { Slot::MainHand };
        let held = e.liv().equipment[other as usize].clone();
        let res = crate::item::resources::get();
        let projectile = if !held.is_empty() && res.item_in_tag("minecraft:arrows", held.item) {
            held
        } else {
            ItemStack::of("minecraft:arrow", 1).unwrap_or(ItemStack::EMPTY)
        };
        if projectile.item_name() != "minecraft:arrow" && projectile.item_name() != "minecraft:tipped_arrow" {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("unimplemented: spectral arrows (mobs shoot a plain arrow)"));
        }
        let difficulty = ctx.world.difficulty as i32;
        let mut arrow = crate::entity::types::arrow::new_from_shooter(ctx, e.pos, e.eye_y(), (e.uuid, e.id, false), projectile, Some(bow));
        let (ax, ay, az) = (arrow.base.pos.x, arrow.base.pos.y, arrow.base.pos.z);
        let _ = (ax, az);
        {
            let base = &mut arrow.base;
            let Some(a) = arrow.logic.as_any_mut().downcast_mut::<crate::entity::types::arrow::ArrowEntity>() else { return };
            a.set_base_damage_from_mob(power, difficulty);
            match self.variant {
                Variant::Stray => a.effects.push(EffectInstance::simple(id::SLOWNESS, 600, 0)),
                Variant::Bogged => a.effects.push(EffectInstance::simple(id::POISON, 100, 0)),
                Variant::Wither => {
                    // igniteForSeconds(100)
                    base.remaining_fire_ticks = base.remaining_fire_ticks.max(2000);
                }
                Variant::Skeleton => {}
            }
            let xd = t.pos.x - e.pos.x;
            let yd = t.pos.y + t.height as f64 * 0.3333333333333333 - ay;
            let zd = t.pos.z - e.pos.z;
            let dist = (xd * xd + zd * zd).sqrt();
            let uncertainty = (14 - difficulty * 4) as f32;
            a.shoot(base, xd, yd + dist * 0.20000000298023224, zd, 1.6, uncertainty);
        }
        ctx.add_fresh_entity(arrow);
        let pitch = 1.0 / (e.liv().random.next_float() * 0.4 + 0.8);
        crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.skeleton.shoot", 1.0, pitch);
    }
    /// vanilla Skeleton.freezingTracker.tick (powder snow → stray)
    fn tick_freezing(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.variant != Variant::Skeleton || !e.is_alive_living() || self.mob.no_ai {
            return;
        }
        if e.in_powder_snow {
            if e.data.bool(data::SLOT_16) {
                self.conversion_time -= 1;
                if self.conversion_time < 0
                    && let Some(h) = super::convert_to(ctx, e, &self.mob, kind("minecraft:stray"), true, true)
                    && let Some(t) = ctx.level.entities.get(h)
                    && !t.base.data.bool(crate::entity::data::base::SILENT)
                {
                    let bp = t.base.block_position();
                    // LevelEvent.SOUND_SKELETON_TO_STRAY
                    ctx.level_event(None, 1048, bp, 0);
                }
                return;
            }
            self.freezing_time += 1;
            if self.freezing_time >= 140 {
                self.conversion_time = 300;
                e.data.set(data::SLOT_16, DataValue::Bool(true));
            }
            return;
        }
        self.freezing_time = -1;
        e.data.set(data::SLOT_16, DataValue::Bool(false));
    }
}

impl HurtHooks for Skeleton {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some(format!("minecraft:entity.{}.hurt", self.name()))
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some(format!("minecraft:entity.{}.death", self.name()))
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

impl MobLike for Skeleton {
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
    fn register_goals(&mut self, _e: &mut EntityBase) {
        if self.variant == Variant::Wither {
            let piglins = ["minecraft:piglin", "minecraft:piglin_brute"].iter().map(|n| kind(n)).collect();
            self.targets.add(3, NearestAttackableTargetGoal::new(TargetKind::Kinds(piglins), true));
        }
        self.goals.add(2, Box::new(RestrictSunGoal));
        self.goals.add(3, Box::new(FleeSunGoal { speed: 1.0, wanted: Vec3::ZERO }));
        self.goals.add(3, AvoidEntityGoal::new(TargetKind::Kinds(vec![kind("minecraft:wolf")]), 6.0, 1.0, 1.2));
        self.goals.add(5, RandomStrollGoal::water_avoiding(1.0));
        self.goals.add(6, LookAtPlayerGoal::player(8.0));
        self.goals.add(6, RandomLookAroundGoal::new());
        self.targets.add(1, HurtByTargetGoal::new(Vec::new()));
        self.targets.add(2, NearestAttackableTargetGoal::players(true));
        self.targets.add(3, NearestAttackableTargetGoal::new(TargetKind::Kinds(vec![kind("minecraft:iron_golem")]), true));
        self.targets.add(
            3,
            NearestAttackableTargetGoal::full(
                TargetKind::Kinds(vec![kind("minecraft:turtle")]),
                10,
                true,
                false,
                Some(|t, _| t.baby && !t.in_water),
            ),
        );
        // the weapon goal follows (vanilla: the constructor's reassessWeaponGoal)
        self.weapon_is_bow = None;
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        Some(format!("minecraft:entity.{}.ambient", self.name()))
    }
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // vanilla onEquipItem → reassessWeaponGoal (mcrs: when the hand weapon kind changed)
        let bow = {
            let st = e.liv();
            let main_bow = st.equipment[Slot::MainHand as usize].item_name() == "minecraft:bow";
            let used = if main_bow { Slot::MainHand } else { Slot::OffHand };
            st.equipment[used as usize].item_name() == "minecraft:bow"
        };
        if self.weapon_is_bow != Some(bow) {
            self.reassess_weapon_goal(e, ctx);
        }
        // vanilla Skeleton.tick: freezingTracker.tick() before super.tick()
        self.tick_freezing(e, ctx);
    }
    fn walk_weight(&self) -> fn(&Ctx, BlockPos) -> f64 {
        random_pos::monster_weight
    }
    fn is_monster(&self) -> bool {
        true
    }
    fn do_hurt_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: crate::combat::Target) -> bool {
        if !crate::combat::attack::mob_do_hurt_target(ctx, e, target) {
            return false;
        }
        if self.variant == Variant::Wither {
            // WitherSkeleton.doHurtTarget: wither for 10 s
            crate::combat::add_effect_to(ctx, target, EffectInstance::simple(id::WITHER, 200, 0), Some(e.id));
        }
        true
    }
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
        if self.variant != Variant::Bogged {
            return InteractionResult::Pass;
        }
        let stack = ctx.players[player].item_in_hand(main_hand).clone();
        if stack.item_name() == "minecraft:shears" && !e.data.bool(data::SLOT_16) {
            // Bogged.shear: sound, shearing/bogged loot at the bounding-box height, sheared
            crate::combat::packets::sound_entity(
                ctx,
                None,
                e,
                "minecraft:entity.bogged.shear",
                crate::game::ctx::sound_source::PLAYERS,
                1.0,
                1.0,
            );
            let height = e.dims()[1];
            for d in super::run_entity_table(ctx, e, self, "minecraft:shearing/bogged", Some(stack.clone())) {
                crate::entity::living::hurt::spawn_at_location(ctx, e, d, height);
            }
            e.data.set(data::SLOT_16, DataValue::Bool(true));
            crate::combat::items::hurt_held_item(ctx, player, main_hand, 1);
            return InteractionResult::Success;
        }
        InteractionResult::Pass
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        if matches!(self.variant, Variant::Skeleton | Variant::Bogged) {
            d.define(data::SLOT_16, DataValue::Bool(false));
        }
    }
    fn type_keys(&self) -> &'static [&'static str] {
        match self.variant {
            Variant::Skeleton => SKELETON_KEYS,
            Variant::Bogged => BOGGED_KEYS,
            _ => &[],
        }
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        match self.variant {
            Variant::Skeleton => {
                let converting = e.data.bool(data::SLOT_16);
                out.insert("StrayConversionTime".into(), Tag::Int(if converting { self.conversion_time } else { -1 }));
                out.insert("FreezingTime".into(), Tag::Int(if e.in_powder_snow { self.freezing_time } else { -1 }));
            }
            Variant::Bogged => {
                out.insert("sheared".into(), Tag::Byte(e.data.bool(data::SLOT_16) as i8));
            }
            _ => {}
        }
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        match self.variant {
            Variant::Skeleton => {
                self.freezing_time = c.get("FreezingTime").and_then(|v| v.as_i32()).unwrap_or(0);
                let t = c.get("StrayConversionTime").and_then(|v| v.as_i32()).unwrap_or(-1);
                if t != -1 {
                    self.conversion_time = t;
                    e.data.set(data::SLOT_16, DataValue::Bool(true));
                } else {
                    e.data.set(data::SLOT_16, DataValue::Bool(false));
                }
            }
            Variant::Bogged => {
                e.data.set(data::SLOT_16, DataValue::Bool(c.get("sheared").and_then(|v| v.as_bool()).unwrap_or(false)));
            }
            _ => {}
        }
        // readAdditionalSaveData → reassessWeaponGoal (on the next tick in mcrs)
        self.weapon_is_bow = None;
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance, _reason: SpawnReason, _group: &mut GroupData) {
        super::base_finalize(self, e, ctx);
        // populateDefaultEquipmentSlots (WitherSkeleton: a stone sword only, no armor roll)
        if self.variant == Variant::Wither {
            if let Some(s) = ItemStack::of("minecraft:stone_sword", 1) {
                e.liv().equipment[Slot::MainHand as usize] = s;
            }
        } else {
            super::populate_default_equipment(e, ctx, d);
            if let Some(s) = ItemStack::of("minecraft:bow", 1) {
                e.liv().equipment[Slot::MainHand as usize] = s;
            }
            super::populate_default_enchantments(e, ctx, d);
        }
        let special = d.special_multiplier();
        self.mob.can_pick_up_loot = ctx.level.random.next_float() < 0.55 * special;
        if e.liv().equipment[Slot::Head as usize].is_empty() && super::zombie::is_halloween() && ctx.level.random.next_float() < 0.25 {
            let block = if ctx.level.random.next_float() < 0.1 { "minecraft:jack_o_lantern" } else { "minecraft:carved_pumpkin" };
            if let Some(s) = ItemStack::of(block, 1) {
                e.liv().equipment[Slot::Head as usize] = s;
            }
            self.mob.drop_chances[Slot::Head as usize] = 0.0;
        }
        if self.variant == Variant::Wither {
            e.liv().attributes.set_base(attr::ATTACK_DAMAGE, 4.0);
        }
        self.weapon_is_bow = None;
    }
}

/// vanilla RangedBowAttackGoal for skeletons
struct RangedBowAttackGoal {
    speed: f64,
    attack_interval_min: i32,
    attack_radius_sqr: f32,
    see_time: i32,
    strafing_clockwise: bool,
    strafing_backwards: bool,
    attack_time: i32,
    strafing_time: i32,
}

impl RangedBowAttackGoal {
    fn new(speed: f64, interval: i32, radius: f32) -> Self {
        RangedBowAttackGoal {
            speed,
            attack_interval_min: interval,
            attack_radius_sqr: radius * radius,
            see_time: 0,
            strafing_clockwise: false,
            strafing_backwards: false,
            attack_time: -1,
            strafing_time: -1,
        }
    }
}

/// vanilla BowItem.getPowerForTime
pub fn bow_power_for_time(ticks: i32) -> f32 {
    let mut pow = ticks as f32 / 20.0;
    pow = (pow * pow + pow * 2.0) / 3.0;
    if pow > 1.0 { 1.0 } else { pow }
}

impl Goal<Skeleton> for RangedBowAttackGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        crate::entity::ai::get_target(&m.mob, ctx).is_some() && Skeleton::holding_bow(e)
    }
    fn can_continue_to_use(&mut self, m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        (self.can_use(m, e, ctx) || !m.mob.nav.is_done()) && Skeleton::holding_bow(e)
    }
    fn start(&mut self, m: &mut Skeleton, e: &mut EntityBase, _ctx: &mut Ctx) {
        crate::entity::ai::set_aggressive(&mut m.mob, e, true);
    }
    fn stop(&mut self, m: &mut Skeleton, e: &mut EntityBase, _ctx: &mut Ctx) {
        crate::entity::ai::set_aggressive(&mut m.mob, e, false);
        self.see_time = 0;
        self.attack_time = -1;
        crate::entity::living::stop_using_item(e);
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) {
        let Some(t) = target_info(m, ctx) else { return };
        let (dx, dy, dz) = (e.pos.x - t.pos.x, e.pos.y - t.pos.y, e.pos.z - t.pos.z);
        let dist = dx * dx + dy * dy + dz * dz;
        let sees = {
            let mut s = std::mem::take(&mut m.mob.sensing);
            let r = s.has_line_of_sight(e, ctx, &t);
            m.mob.sensing = s;
            r
        };
        if sees != (self.see_time > 0) {
            self.see_time = 0;
        }
        if sees {
            self.see_time += 1;
        } else {
            self.see_time -= 1;
        }
        let radius = self.attack_radius_sqr as f64;
        if dist > radius || self.see_time < 20 {
            // navigation.moveTo(target, speed): createPath(target, 1)
            let tp = BlockPos::new(floor(t.pos.x), floor(t.pos.y), floor(t.pos.z));
            let mob = &mut m.mob;
            let path = mob.nav.create_path_to_entity(e, ctx, &mob.malus, tp, 1);
            mob.nav.move_to_path(e, ctx, path, self.speed);
            self.strafing_time = -1;
        } else {
            m.mob.nav.stop();
            self.strafing_time += 1;
        }
        if self.strafing_time >= 20 {
            if (e.liv().random.next_float() as f64) < 0.3 {
                self.strafing_clockwise = !self.strafing_clockwise;
            }
            if (e.liv().random.next_float() as f64) < 0.3 {
                self.strafing_backwards = !self.strafing_backwards;
            }
            self.strafing_time = 0;
        }
        if self.strafing_time > -1 {
            if dist > (self.attack_radius_sqr * 0.75) as f64 {
                self.strafing_backwards = false;
            } else if dist < (self.attack_radius_sqr * 0.25) as f64 {
                self.strafing_backwards = true;
            }
            let fwd = if self.strafing_backwards { -0.5 } else { 0.5 };
            let right = if self.strafing_clockwise { 0.5 } else { -0.5 };
            m.mob.move_control.strafe(fwd, right);
            crate::entity::ai::control::mob_look_at(e, t.pos, t.eye_y, 30.0, 30.0);
        } else {
            m.mob.look_at_with(Vec3::new(t.pos.x, t.eye_y, t.pos.z), 30.0, 30.0);
        }
        if crate::entity::living::is_using_item(e) {
            if !sees && self.see_time < -60 {
                crate::entity::living::stop_using_item(e);
            } else if sees {
                let ticks = crate::entity::living::ticks_using_item(e);
                if ticks >= 20 {
                    crate::entity::living::stop_using_item(e);
                    m.perform_ranged_attack(e, ctx, &t, bow_power_for_time(ticks));
                    self.attack_time = self.attack_interval_min;
                }
            }
            return;
        }
        self.attack_time -= 1;
        if self.attack_time <= 0 && self.see_time >= -60 {
            let main = e.liv().equipment[Slot::MainHand as usize].item_name() == "minecraft:bow";
            crate::entity::living::start_using_item(e, ctx, main);
        }
    }
    fn name(&self) -> &'static str {
        "ranged_bow_attack"
    }
}

/// vanilla RestrictSunGoal (ground navigation avoids the sky while it is bright)
struct RestrictSunGoal;

impl Goal<Skeleton> for RestrictSunGoal {
    fn can_use(&mut self, _m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        sensing::is_bright_outside(ctx) && e.liv().equipment[Slot::Head as usize].is_empty()
    }
    fn start(&mut self, m: &mut Skeleton, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.mob.nav.avoid_sun = true;
    }
    fn stop(&mut self, m: &mut Skeleton, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.mob.nav.avoid_sun = false;
    }
    fn name(&self) -> &'static str {
        "restrict_sun"
    }
}

/// vanilla FleeSunGoal
struct FleeSunGoal {
    speed: f64,
    wanted: Vec3,
}

impl Goal<Skeleton> for FleeSunGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if crate::entity::ai::get_target(&m.mob, ctx).is_some()
            || !sensing::is_bright_outside(ctx)
            || !crate::entity::ai::goals::is_on_fire(e)
            || !sensing::can_see_sky(ctx, e.block_position())
            || !e.liv().equipment[Slot::Head as usize].is_empty()
        {
            return false;
        }
        // getHidePos: 10 tries with the mob's random
        let p = e.block_position();
        let w = m.walk_weight();
        for _ in 0..10 {
            let r = &mut e.liv().random;
            let (ox, oy, oz) = (r.next_int_bound(20) - 10, r.next_int_bound(6) - 3, r.next_int_bound(20) - 10);
            let rp = BlockPos::new(p.x + ox, p.y + oy, p.z + oz);
            if !sensing::can_see_sky(ctx, rp) && (w(ctx, rp) as f32) < 0.0 {
                self.wanted = Vec3::new(rp.x as f64 + 0.5, rp.y as f64, rp.z as f64 + 0.5);
                return true;
            }
        }
        false
    }
    fn can_continue_to_use(&mut self, m: &mut Skeleton, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !m.mob.nav.is_done()
    }
    fn start(&mut self, m: &mut Skeleton, e: &mut EntityBase, ctx: &mut Ctx) {
        let p = self.wanted;
        let mob = &mut m.mob;
        mob.nav.move_to_pos(e, ctx, &mob.malus, p.x, p.y, p.z, 1, self.speed);
    }
    fn name(&self) -> &'static str {
        "flee_sun"
    }
}

crate::impl_mob_logic!(Skeleton);

#[cfg(test)]
mod tests {
    #[test]
    fn bow_power() {
        assert_eq!(super::bow_power_for_time(20), 1.0);
        assert_eq!(super::bow_power_for_time(0), 0.0);
        assert!((super::bow_power_for_time(10) - (0.25 + 1.0) / 3.0).abs() < 1e-7);
    }
}
