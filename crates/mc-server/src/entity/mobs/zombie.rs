//! vanilla `Zombie` and `Husk` (`net.minecraft.world.entity.monster.zombie`).
//!
//! Zombie villagers are `Variant::ZombieVillager` (state and conversions:
//! `crate::entity::mobs::zombie_villager`, agent A2). Not simulated here (explicit): drowned
//! (amphibious navigation, tridents) — that type stays inert; the zombie → drowned conversion
//! therefore stops at "converting" (logged once). Chicken jockeys need riding (not simulated yet: the
//! 5 % rolls are drawn like vanilla, the jockey is skipped and logged).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::ai::goal::GoalSelector;
use crate::entity::ai::goals::{
    HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, MoveThroughVillageGoal, NearestAttackableTargetGoal, RandomLookAroundGoal,
    RandomStrollGoal, RemoveBlockGoal, SpearUseGoal, TargetKind,
};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::{Mob, MobLike, random_pos};
use crate::entity::attributes::{Modifier, Op, attr};
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// Zombie synched data (after Mob's flags at 15)
pub mod data {
    pub const BABY: u8 = 16;
    pub const SPECIAL_TYPE: u8 = 17;
    pub const DROWNED_CONVERSION: u8 = 18;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Zombie,
    Husk,
    ZombieVillager,
}

pub struct Zombie {
    pub mob: Mob,
    goals: GoalSelector<Zombie>,
    targets: GoalSelector<Zombie>,
    pub variant: Variant,
    pub can_break_doors: bool,
    /// vanilla ConversionTracker (drowning): affliction (InWaterTime) / conversion time
    pub in_water_time: i32,
    pub conversion_time: i32,
    /// ZombieVillager state (agent A2)
    pub zv: Option<Box<super::zombie_villager::ZvState>>,
}

pub const KEYS: &[&str] = &["IsBaby", "CanBreakDoors", "InWaterTime", "DrownedConversionTime"];
/// [`KEYS`] + the ZombieVillager keys
pub const ZV_KEYS: &[&str] = &[
    "IsBaby",
    "CanBreakDoors",
    "InWaterTime",
    "DrownedConversionTime",
    "VillagerData",
    "VillagerDataFinalized",
    "Offers",
    "Gossips",
    "ConversionTime",
    "ConversionPlayer",
    "Xp",
];

impl Zombie {
    pub fn new(variant: Variant) -> Zombie {
        let k = match variant {
            Variant::Zombie => kind("minecraft:zombie"),
            Variant::Husk => kind("minecraft:husk"),
            Variant::ZombieVillager => kind("minecraft:zombie_villager"),
        };
        let mut mob = Mob::new(k, NavKind::Ground);
        mob.xp_reward = 5;
        let zv = (variant == Variant::ZombieVillager).then(Box::default);
        Zombie {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            variant,
            can_break_doors: false,
            in_water_time: 0,
            conversion_time: 0,
            zv,
        }
    }
    fn is_baby(e: &EntityBase) -> bool {
        e.data.bool(data::BABY)
    }
    /// vanilla Zombie.setBaby (speed modifier `minecraft:baby` +50 % base)
    pub fn set_baby(e: &mut EntityBase, baby: bool) {
        e.data.set(data::BABY, DataValue::Bool(baby));
        e.dims_override = if baby { Some(Self::baby_dims(e.kind)) } else { None };
        let st = e.liv();
        st.attributes.remove_modifier(attr::MOVEMENT_SPEED, "minecraft:baby");
        if baby {
            st.attributes.add_transient(attr::MOVEMENT_SPEED, Modifier::new("minecraft:baby", 0.5, Op::AddMultipliedBase));
        }
    }
    /// vanilla BABY_DIMENSIONS (0.49 × 0.98; eye 0.775 zombie, 0.825 husk, 0.67 zombie villager)
    fn baby_dims(k: mc_data::EntityKind) -> [f32; 3] {
        let eye = if k == kind("minecraft:husk") {
            0.825
        } else if k == kind("minecraft:zombie_villager") {
            0.67
        } else {
            0.775
        };
        [0.49, 0.98, eye]
    }
    /// vanilla setCanBreakDoors (ground navigation: door opening + the break-door goal)
    pub fn set_can_break_doors(&mut self, v: bool) {
        if self.can_break_doors != v {
            self.can_break_doors = v;
            self.mob.nav.can_open_doors = v;
            if v {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!("unimplemented: BreakDoorGoal (zombies that can break doors only path through them)"));
            }
        }
    }
    /// vanilla Zombie.handleAttributes(difficultyModifier, reason)
    fn handle_attributes(&mut self, e: &mut EntityBase, special: f32, reason: SpawnReason) {
        let st = e.liv();
        // randomizeReinforcementsChance
        let r = st.random.next_double() * 0.10000000149011612;
        st.attributes.set_base(attr::SPAWN_REINFORCEMENTS, r);
        let kb = st.random.next_double() * 0.05000000074505806;
        st.attributes.add_or_replace_permanent(attr::KNOCKBACK_RESISTANCE, Modifier::new("minecraft:random_spawn_bonus", kb, Op::AddValue));
        let fr = st.random.next_double() * 1.5 * special as f64;
        if fr > 1.0 {
            st.attributes.add_or_replace_permanent(
                attr::FOLLOW_RANGE,
                Modifier::new("minecraft:zombie_random_spawn_bonus", fr, Op::AddMultipliedTotal),
            );
        }
        if st.random.next_float() < special * 0.05 {
            let a = st.random.next_double() * 0.25 + 0.5;
            st.attributes
                .add_or_replace_permanent(attr::SPAWN_REINFORCEMENTS, Modifier::new("minecraft:leader_zombie_bonus", a, Op::AddValue));
            let h = st.random.next_double() * 3.0 + 1.0;
            st.attributes
                .add_or_replace_permanent(attr::MAX_HEALTH, Modifier::new("minecraft:leader_zombie_bonus", h, Op::AddMultipliedTotal));
            st.refresh_dirty_attributes();
            if !matches!(reason, SpawnReason::Conversion | SpawnReason::Load | SpawnReason::DimensionTravel) {
                let max = e.liv().max_health();
                e.set_health(max);
            }
            self.set_can_break_doors(true);
        }
    }
    /// vanilla ConversionTracker.tick for the drowning conversion
    fn tick_drowning(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if !e.is_alive_living() || self.mob.no_ai {
            return;
        }
        let afflicted = e.liv().is_eye_in_water();
        if afflicted {
            if e.data.bool(data::DROWNED_CONVERSION) {
                self.conversion_time -= 1;
                if self.conversion_time < 0 {
                    self.do_conversion(e, ctx);
                }
                return;
            }
            self.in_water_time += 1;
            if self.in_water_time >= 600 {
                self.conversion_time = 300;
                e.data.set(data::DROWNED_CONVERSION, DataValue::Bool(true));
            }
            return;
        }
        self.in_water_time = -1;
        e.data.set(data::DROWNED_CONVERSION, DataValue::Bool(false));
    }
    fn do_conversion(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        match self.variant {
            // vanilla Husk.convertsToWhenDrowning = ZOMBIE, sound HUSK_TO_ZOMBIE (1041)
            Variant::Husk => {
                if let Some(h) = super::convert_to(ctx, e, &self.mob, kind("minecraft:zombie"), true, true) {
                    if let Some(t) = ctx.level.entities.get_mut(h)
                        && let Some(z) = t.logic_as_mut::<Zombie>()
                    {
                        z.set_can_break_doors(self.can_break_doors);
                    }
                    // vanilla postConversionStep: handleAttributes(special, CONVERSION)
                    let special = crate::entity::difficulty::at(ctx, e.block_position()).special_multiplier();
                    if let Some(mut t) = ctx.level.entities.take(h) {
                        if let Some(z) = t.logic.as_any_mut().downcast_mut::<Zombie>() {
                            z.handle_attributes(&mut t.base, special, SpawnReason::Conversion);
                        }
                        let silent = t.base.data.bool(crate::entity::data::base::SILENT);
                        let bp = t.base.block_position();
                        ctx.level.entities.put_back(h, t);
                        if !silent {
                            ctx.level_event(None, 1041, bp, 0);
                        }
                    }
                }
            }
            Variant::Zombie => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| {
                    tracing::warn!("unimplemented: zombie → drowned conversion (drowned is not simulated); the zombie stays converting")
                });
                self.conversion_time = 0;
            }
            // vanilla ZombieVillager.convertsInWater = false (the tracker never runs)
            Variant::ZombieVillager => {}
        }
    }
    /// vanilla Zombie.hurtServer reinforcement part (hard difficulty)
    #[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN semantics of vanilla's `random < chance`
    fn try_reinforcements(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource) {
        let target = self.mob.target.or_else(|| src.causing.as_ref().filter(|a| a.is_living).map(|a| a.id));
        let Some(target) = target else { return };
        if ctx.world.difficulty as i32 != 3 {
            return;
        }
        let chance = e.liv().attributes.value(attr::SPAWN_REINFORCEMENTS);
        if !((e.liv().random.next_float() as f64) < chance) || !ctx.rule_bool("minecraft:spawn_monsters") {
            return;
        }
        let (x, y, z) = (crate::physics::floor(e.pos.x), crate::physics::floor(e.pos.y), crate::physics::floor(e.pos.z));
        let Some(mut r) = super::new_mob(ctx, e.kind, e.pos) else { return };
        for _ in 0..50 {
            let st = e.liv();
            let mut off = || super::next_int_between(&mut st.random, 7, 40) * super::next_int_between(&mut st.random, -1, 1);
            let (xt, yt, zt) = (x + off(), y + off(), z + off());
            let p = BlockPos::new(xt, yt, zt);
            if crate::entity::spawn::is_spawn_position_ok(ctx, e.kind, p)
                && crate::entity::spawn::check_spawn_rules(ctx, e.kind, SpawnReason::Reinforcement, p)
            {
                let pos = Vec3::new(xt as f64, yt as f64, zt as f64);
                r.base.pos = pos;
                r.base.old_pos = pos;
                let near_player = ctx.level_players().any(|i| {
                    let pp = ctx.players[i].pos;
                    let (dx, dy, dz) = (pp.x - pos.x, pp.y - pos.y, pp.z - pos.z);
                    ctx.players[i].health > 0.0 && !ctx.players[i].is_spectator() && dx * dx + dy * dy + dz * dz < 49.0
                });
                let bb = r.base.bb();
                if !near_player
                    && crate::entity::spawn::is_unobstructed(ctx, &bb, r.base.id)
                    && crate::entity::motion::no_collision(&r.base, ctx, &bb)
                    && !crate::entity::living::fluid::contains_any_liquid(&*ctx.level, &bb)
                {
                    if let Some(m) = r.logic.mob_mut() {
                        m.target = Some(target).filter(|id| crate::entity::ai::sensing::is_valid_target(ctx, *id));
                    }
                    r.logic.finalize_spawn(&mut r.base, ctx, SpawnReason::Reinforcement, &mut GroupData::default());
                    ctx.add_fresh_entity(r);
                    let st = e.liv();
                    let existing = st
                        .attributes
                        .get(attr::SPAWN_REINFORCEMENTS)
                        .and_then(|i| i.modifier("minecraft:reinforcement_caller_charge"))
                        .map(|m| m.amount)
                        .unwrap_or(0.0);
                    st.attributes.remove_modifier(attr::SPAWN_REINFORCEMENTS, "minecraft:reinforcement_caller_charge");
                    st.attributes.add_permanent(
                        attr::SPAWN_REINFORCEMENTS,
                        Modifier::new("minecraft:reinforcement_caller_charge", existing - 0.05, Op::AddValue),
                    );
                    return;
                }
            }
        }
    }
}

impl HurtHooks for Zombie {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some(
            match self.variant {
                Variant::Zombie => "minecraft:entity.zombie.hurt",
                Variant::Husk => "minecraft:entity.husk.hurt",
                Variant::ZombieVillager => "minecraft:entity.zombie_villager.hurt",
            }
            .into(),
        )
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some(
            match self.variant {
                Variant::Zombie => "minecraft:entity.zombie.death",
                Variant::Husk => "minecraft:entity.husk.death",
                Variant::ZombieVillager => "minecraft:entity.zombie_villager.death",
            }
            .into(),
        )
    }
    fn is_baby(&self, e: &EntityBase) -> bool {
        Self::is_baby(e)
    }
    fn baby_voice_base(&self) -> f32 {
        // vanilla ZombieVillager.getVoicePitch: babies 2.0
        if self.variant == Variant::ZombieVillager { 2.0 } else { 1.5 }
    }
    fn experience_reward(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) -> i32 {
        // vanilla Zombie.getBaseExperienceReward: babies ×2.5 (xpReward field mutated)
        if Self::is_baby(e) {
            self.mob.xp_reward = (self.mob.xp_reward as f64 * 2.5) as i32;
        }
        crate::entity::ai::base_experience_reward(&self.mob, e)
    }
    fn after_hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, _amount: f32) {
        self.try_reinforcements(e, ctx, src);
    }
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, killed_by_player: bool) {
        crate::entity::ai::drop_mob_equipment(&self.mob, e, ctx, killed_by_player);
    }
    fn should_drop_loot(&self, _e: &EntityBase, ctx: &Ctx) -> bool {
        // vanilla Monster.shouldDropLoot: the mob_drops game rule
        ctx.rule_bool("minecraft:mob_drops")
    }
}

impl MobLike for Zombie {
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
        // vanilla Zombie.registerGoals + addBehaviourGoals (insertion order matters)
        self.goals.add(4, RemoveBlockGoal::new(crate::block::ids::TURTLE_EGG, 1.0, 3, 1.14, true));
        self.goals.add(8, LookAtPlayerGoal::player(8.0));
        self.goals.add(8, RandomLookAroundGoal::new());
        self.goals.add(2, SpearUseGoal::new());
        self.goals.add(3, MeleeAttackGoal::zombie(1.0, false));
        self.goals.add(6, MoveThroughVillageGoal::new(1.0, true, 4));
        self.goals.add(7, RandomStrollGoal::water_avoiding(1.0));
        let same_class = super::ZOMBIES.iter().map(|n| kind(n)).collect();
        self.targets.add(1, HurtByTargetGoal::new(Vec::new()).alert_others(same_class, vec![kind("minecraft:zombified_piglin")]));
        self.targets.add(2, NearestAttackableTargetGoal::players(true));
        self.targets.add(
            3,
            NearestAttackableTargetGoal::new(
                TargetKind::Kinds(vec![kind("minecraft:villager"), kind("minecraft:wandering_trader")]),
                false,
            ),
        );
        self.targets.add(3, NearestAttackableTargetGoal::new(TargetKind::Kinds(vec![kind("minecraft:iron_golem")]), true));
        self.targets.add(
            5,
            NearestAttackableTargetGoal::full(
                TargetKind::Kinds(vec![kind("minecraft:turtle")]),
                10,
                true,
                false,
                Some(turtle_baby_on_land),
            ),
        );
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        Some(
            match self.variant {
                Variant::Zombie => "minecraft:entity.zombie.ambient",
                Variant::Husk => "minecraft:entity.husk.ambient",
                Variant::ZombieVillager => "minecraft:entity.zombie_villager.ambient",
            }
            .into(),
        )
    }
    /// vanilla ZombieVillager.tick before super.tick(): the cure countdown
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.zv.is_some() && e.is_alive_living() && super::zombie_villager::ZvState::is_converting(e) {
            let amount = super::zombie_villager::conversion_progress(e, ctx);
            let zv = self.zv.as_deref_mut().expect("zv");
            zv.conversion_time -= amount;
            if zv.conversion_time <= 0 {
                let mut zv = self.zv.take().expect("zv");
                super::zombie_villager::finish_conversion(&mut zv, &self.mob, e, ctx);
                self.zv = Some(zv);
            }
        }
    }
    fn after_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        // vanilla Zombie.tick: super.tick(), then the drowning tracker (convertsInWater: not
        // zombie villagers)
        if e.removed.is_none() && self.variant != Variant::ZombieVillager {
            self.tick_drowning(e, ctx);
        }
    }
    fn construct_random(&mut self, e: &mut EntityBase, r: &mut mc_worldgen::random::LegacyRandom) {
        if let Some(zv) = self.zv.as_deref_mut() {
            zv.construct_random(e, r);
        }
    }
    /// vanilla Zombie.wantsToPickUp: never glow ink sacs
    fn wants_to_pick_up(&self, e: &EntityBase, _ctx: &Ctx, stack: &ItemStack) -> bool {
        !stack.is("minecraft:glow_ink_sac") && self.can_hold_item(e, stack)
    }
    /// vanilla Zombie.canHoldItem: baby passengers do not hold eggs
    fn can_hold_item(&self, e: &EntityBase, stack: &ItemStack) -> bool {
        !(crate::combat::items::has_tag(stack, "minecraft:eggs") && Self::is_baby(e) && e.vehicle.is_some())
    }
    fn remove_when_far_away(&self, e: &EntityBase, _dist_sqr: f64) -> bool {
        // vanilla ZombieVillager: not while converting or after trading
        match self.zv.as_deref() {
            Some(zv) => !super::zombie_villager::ZvState::is_converting(e) && zv.xp == 0,
            None => true,
        }
    }
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> crate::block::InteractionResult {
        match self.zv.as_deref_mut() {
            Some(zv) => super::zombie_villager::mob_interact(zv, e, ctx, player, main_hand),
            None => crate::block::InteractionResult::Pass,
        }
    }
    fn walk_weight(&self) -> fn(&Ctx, BlockPos) -> f64 {
        random_pos::monster_weight
    }
    fn is_monster(&self) -> bool {
        true
    }
    fn set_baby_flag(&mut self, e: &mut EntityBase, baby: bool) {
        Self::set_baby(e, baby);
    }
    fn do_hurt_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: crate::combat::Target) -> bool {
        // the victim's death runs our killedEntity (villager conversion) with our random
        super::killed::begin(e);
        let hurt = crate::combat::attack::mob_do_hurt_target(ctx, e, target);
        super::killed::end(e);
        if !hurt {
            return false;
        }
        let diff = crate::entity::difficulty::at(ctx, e.block_position()).effective;
        let empty_hand = e.liv().equipment[crate::combat::items::Slot::MainHand as usize].is_empty();
        // vanilla Zombie.doHurtTarget: burning zombies ignite the target
        if empty_hand && crate::entity::ai::goals::is_on_fire(e) && e.liv().random.next_float() < diff * 0.3 {
            crate::combat::ignite_for_seconds(ctx, target, (2 * diff as i32) as f32);
        }
        // vanilla Husk.doHurtTarget: hunger for 140 × (int) difficulty ticks
        if self.variant == Variant::Husk && empty_hand {
            let ticks = 140 * diff as i32;
            crate::combat::add_effect_to(
                ctx,
                target,
                crate::entity::effects::EffectInstance::simple(crate::entity::effects::id::HUNGER, ticks, 0),
                Some(e.id),
            );
        }
        true
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::BABY, DataValue::Bool(false));
        d.define(data::SPECIAL_TYPE, DataValue::Int(0));
        d.define(data::DROWNED_CONVERSION, DataValue::Bool(false));
        if let Some(zv) = self.zv.as_deref() {
            zv.define(d);
        }
    }
    fn type_keys(&self) -> &'static [&'static str] {
        if self.zv.is_some() { ZV_KEYS } else { KEYS }
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("IsBaby".into(), Tag::Byte(Self::is_baby(e) as i8));
        out.insert("CanBreakDoors".into(), Tag::Byte(self.can_break_doors as i8));
        // vanilla ConversionTracker.addAdditionalSaveData
        let converting = e.data.bool(data::DROWNED_CONVERSION);
        out.insert("DrownedConversionTime".into(), Tag::Int(if converting { self.conversion_time } else { -1 }));
        let afflicted = e.living.as_deref().is_some_and(|l| l.is_eye_in_water());
        out.insert("InWaterTime".into(), Tag::Int(if afflicted { self.in_water_time } else { -1 }));
        if let Some(zv) = self.zv.as_deref() {
            zv.save(e, out);
        }
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        Self::set_baby(e, c.get("IsBaby").and_then(|v| v.as_bool()).unwrap_or(false));
        self.set_can_break_doors(c.get("CanBreakDoors").and_then(|v| v.as_bool()).unwrap_or(false));
        self.in_water_time = c.get("InWaterTime").and_then(|v| v.as_i32()).unwrap_or(0);
        let ct = c.get("DrownedConversionTime").and_then(|v| v.as_i32()).unwrap_or(-1);
        if ct != -1 {
            self.conversion_time = ct;
            e.data.set(data::DROWNED_CONVERSION, DataValue::Bool(true));
        } else {
            e.data.set(data::DROWNED_CONVERSION, DataValue::Bool(false));
        }
        if let Some(zv) = self.zv.as_deref_mut() {
            zv.load(e, None, c);
        }
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance, reason: SpawnReason, group: &mut GroupData) {
        // vanilla ZombieVillager.finalizeSpawn: finalizeVillagerType, then Zombie's
        if let Some(zv) = self.zv.as_deref_mut() {
            zv.finalize_villager_type(e, ctx);
        }
        super::base_finalize(self, e, ctx);
        let special = d.special_multiplier();
        if reason != SpawnReason::Conversion {
            let r = ctx.level.random.next_float();
            self.mob.can_pick_up_loot = r < 0.55 * special;
        }
        // vanilla: groupData == null → ZombieGroupData(getSpawnAsBabyOdds(random), true); the
        // rest of the spawn group reuses it
        if group.zombie.is_none() {
            let b = ctx.level.random.next_float() < 0.05;
            group.zombie = Some((b, true));
        }
        let (baby, jockey) = group.zombie.unwrap_or((false, false));
        if baby {
            Self::set_baby(e, true);
            // existing chicken (5 %) or a new one (5 % of the rest): rolls drawn like vanilla
            if jockey && (ctx.level.random.next_float() < 0.05 || ctx.level.random.next_float() < 0.05) {
                log_jockey();
            }
        }
        let r = ctx.level.random.next_float();
        self.set_can_break_doors(r < special * 0.1);
        if reason != SpawnReason::Conversion {
            self.populate_equipment(e, ctx, d);
            super::populate_default_enchantments(e, ctx, d);
        }
        // (Halloween pumpkins: SpecialDates.isHalloween is date-based; mcrs follows the clock)
        if e.liv().equipment[crate::combat::items::Slot::Head as usize].is_empty() && is_halloween() && ctx.level.random.next_float() < 0.25
        {
            let block = if ctx.level.random.next_float() < 0.1 { "minecraft:jack_o_lantern" } else { "minecraft:carved_pumpkin" };
            if let Some(s) = ItemStack::of(block, 1) {
                e.liv().equipment[crate::combat::items::Slot::Head as usize] = s;
            }
            self.mob.drop_chances[crate::combat::items::Slot::Head as usize] = 0.0;
        }
        self.handle_attributes(e, special, reason);
        if self.variant == Variant::Husk {
            self.husk_finalize(e, ctx, d, reason);
        }
    }
}

impl Zombie {
    /// vanilla Zombie.populateDefaultEquipmentSlots
    fn populate_equipment(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance) {
        super::populate_default_equipment(e, ctx, d);
        let hard = ctx.world.difficulty as i32 == 3;
        let r = &mut ctx.level.random;
        if r.next_float() < if hard { 0.05 } else { 0.01 } {
            let n = r.next_int_bound(6);
            let item = match n {
                0 => "minecraft:iron_sword",
                1 => "minecraft:iron_spear",
                _ => "minecraft:iron_shovel",
            };
            if let Some(s) = ItemStack::of(item, 1) {
                e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = s;
            }
        }
    }
}

impl Zombie {
    /// vanilla Husk.finalizeSpawn after Zombie.finalizeSpawn (camel husk jockeys: the camel husk /
    /// parched are not simulated — the roll and the spear happen like vanilla, the mounts are
    /// skipped and logged)
    fn husk_finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance, reason: SpawnReason) {
        let special = d.special_multiplier();
        if reason != SpawnReason::Conversion {
            // vanilla Husk.finalizeSpawn rolls canPickUpLoot again
            self.mob.can_pick_up_loot = ctx.level.random.next_float() < 0.55 * special;
        }
        if reason == SpawnReason::Natural {
            let p = e.block_position();
            // vanilla CAMEL_HUSK.getSpawnAABB(x + 0.5, y, z + 0.5): 1.7 × 2.375
            let bb = crate::physics::Aabb::for_entity(Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5), 1.7, 2.375);
            if crate::entity::motion::no_collision(e, ctx, &bb) && ctx.level.random.next_float() < 0.1 {
                if let Some(s) = ItemStack::of("minecraft:iron_spear", 1) {
                    e.liv().equipment[crate::combat::items::Slot::MainHand as usize] = s;
                }
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!("unimplemented: camel husk + parched jockey for husks (types not simulated)"));
            }
        }
    }
}

fn log_jockey() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::warn!("unimplemented: chicken jockeys (riding / passengers are not simulated yet)"));
}

/// vanilla SpecialDates.isHalloween: Oct 20 – Nov 3 (system clock)
pub fn is_halloween() -> bool {
    use chrono::Datelike;
    let now = chrono::Local::now();
    (now.month() == 10 && now.day() >= 20) || (now.month() == 11 && now.day() <= 3)
}

/// vanilla Turtle.BABY_ON_LAND_SELECTOR: baby turtles not in water
fn turtle_baby_on_land(t: &crate::entity::ai::sensing::TargetInfo, ctx: &Ctx) -> bool {
    let _ = ctx;
    t.baby && !t.in_water
}

crate::impl_mob_logic!(Zombie);

/// vanilla Zombie.killedEntity (every Zombie subclass): on normal (50 %) / hard difficulty a
/// killed villager becomes a zombie villager and drops nothing.
pub fn zombie_killed_entity(
    ctx: &mut Ctx,
    killer: i32,
    killer_silent: bool,
    killer_pos: BlockPos,
    victim: &mut EntityBase,
    victim_logic: &mut dyn std::any::Any,
) -> bool {
    let diff = ctx.world.difficulty as i32;
    if diff != 2 && diff != 3 {
        return true;
    }
    let Some(v) = victim_logic.downcast_mut::<super::villager::Villager>() else { return true };
    if diff != 3 && super::killed::with_killer_random(ctx, killer, |r| r.next_bool()).unwrap_or(false) {
        return true;
    }
    !super::zombie_villager::convert_villager(ctx, v, victim, killer_silent, killer_pos)
}
