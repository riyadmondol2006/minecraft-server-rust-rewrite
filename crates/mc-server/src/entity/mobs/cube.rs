//! vanilla 26.3 `AbstractCubeMob` with `Slime` and `MagmaCube`
//! (`net.minecraft.world.entity.monster.cubemob`): sizes, the cube move control (hops),
//! attack/random-direction/float/keep-jumping goals, contact damage (players, pushing iron
//! golems), splitting on death, spawn sizes.
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, Tag};
use mc_protocol::types::Vec3;

use crate::entity::ai::control::rotlerp;
use crate::entity::ai::goal::{Goal, GoalSelector, adjusted_tick_delay, flag, reduced_tick_delay};
use crate::entity::ai::goals::{NearestAttackableTargetGoal, TargetKind, within_melee_range};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::sensing::{self, TargetInfo};
use crate::entity::ai::{Mob, MobLike, get_target};
use crate::entity::attributes::attr;
use crate::entity::damage::DamageSource;
use crate::entity::difficulty::DifficultyInstance;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, EntityLogic, SynchedData};
use crate::game::ctx::Ctx;

/// AgeableMob + AbstractCubeMob synched data
pub mod data {
    pub const BABY: u8 = 16;
    pub const AGE_LOCKED: u8 = 17;
    pub const SIZE: u8 = 18;
}

pub const KEYS: &[&str] = &["Size", "wasOnGround"];

const FILTER_Y_WITHIN_4: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CubeKind {
    Slime,
    MagmaCube,
}

/// vanilla CubeMobMoveControl state
#[derive(Clone, Debug, Default)]
pub struct CubeMove {
    pub y_rot: f32,
    pub jump_delay: i32,
    pub aggressive: bool,
    pub speed_modifier: f64,
    pub move_to: bool,
    initialized: bool,
}

pub struct CubeMob {
    pub mob: Mob,
    goals: GoalSelector<CubeMob>,
    targets: GoalSelector<CubeMob>,
    pub kind: CubeKind,
    pub was_on_ground: bool,
    pub target_squish: f32,
    pub squish: f32,
    pub mv: CubeMove,
}

pub fn size(e: &EntityBase) -> i32 {
    e.data.int(data::SIZE)
}

impl CubeMob {
    pub fn new(k: CubeKind) -> CubeMob {
        let ek = match k {
            CubeKind::Slime => kind("minecraft:slime"),
            CubeKind::MagmaCube => kind("minecraft:magma_cube"),
        };
        let mut mob = Mob::new(ek, NavKind::Ground);
        // vanilla AbstractCubeMob.getMaxHeadXRot
        mob.max_head_x_rot = 0;
        CubeMob {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            kind: k,
            was_on_ground: false,
            target_squish: 0.0,
            squish: 0.0,
            mv: CubeMove::default(),
        }
    }
    fn is_tiny(e: &EntityBase) -> bool {
        size(e) <= 1
    }
    /// vanilla setSize(size, updateHealth) (+ the Slime / MagmaCube overrides)
    pub fn set_size(&mut self, e: &mut EntityBase, s: i32, update_health: bool) {
        let actual = s.clamp(1, 127);
        e.data.set(data::SIZE, DataValue::Int(actual));
        // refreshDimensions keeps the position: EntityType dimensions scaled by the size
        let [w, h, eye] = e.kind.dimensions();
        let f = actual as f32;
        e.dims_override = Some([w * f, h * f, eye * f]);
        let magma = self.kind == CubeKind::MagmaCube;
        let st = e.liv();
        st.attributes.set_base(attr::MAX_HEALTH, actual.wrapping_mul(actual) as f64);
        st.attributes.set_base(attr::MOVEMENT_SPEED, (0.2f32 + 0.1f32 * actual as f32) as f64);
        st.attributes.set_base(attr::ATTACK_DAMAGE, actual as f64);
        if magma {
            // vanilla uses the unclamped argument here
            st.attributes.set_base(attr::ARMOR, s.wrapping_mul(3) as f64);
        }
        st.refresh_dirty_attributes();
        self.mob.xp_reward = actual;
        if update_health {
            let max = e.liv().max_health();
            e.set_health(max);
        }
    }
    /// vanilla getSoundVolume
    fn volume(e: &EntityBase) -> f32 {
        0.4 * size(e) as f32
    }
    /// vanilla getSoundPitch
    fn sound_pitch(e: &mut EntityBase) -> f32 {
        let adj = if Self::is_tiny(e) { 1.4 } else { 0.8 };
        let r = &mut e.liv().random;
        ((r.next_float() - r.next_float()) * 0.2 + 1.0) * adj
    }
    fn sound(&self, e: &EntityBase, what: &str) -> String {
        let tiny = Self::is_tiny(e);
        let name = match (self.kind, what) {
            (CubeKind::Slime, "jump") if tiny => "minecraft:entity.slime.jump_small",
            (CubeKind::Slime, "jump") => "minecraft:entity.slime.jump",
            (CubeKind::Slime, "squish") if tiny => "minecraft:entity.slime.squish_small",
            (CubeKind::Slime, "squish") => "minecraft:entity.slime.squish",
            (CubeKind::Slime, "hurt") if tiny => "minecraft:entity.slime.hurt_small",
            (CubeKind::Slime, "hurt") => "minecraft:entity.slime.hurt",
            (CubeKind::Slime, _) if tiny => "minecraft:entity.slime.death_small",
            (CubeKind::Slime, _) => "minecraft:entity.slime.death",
            (CubeKind::MagmaCube, "jump") => "minecraft:entity.magma_cube.jump",
            (CubeKind::MagmaCube, "squish") if tiny => "minecraft:entity.magma_cube.squish_small",
            (CubeKind::MagmaCube, "squish") => "minecraft:entity.magma_cube.squish",
            (CubeKind::MagmaCube, "hurt") if tiny => "minecraft:entity.magma_cube.hurt_small",
            (CubeKind::MagmaCube, "hurt") => "minecraft:entity.magma_cube.hurt",
            (CubeKind::MagmaCube, _) if tiny => "minecraft:entity.magma_cube.death_small",
            (CubeKind::MagmaCube, _) => "minecraft:entity.magma_cube.death",
        };
        name.into()
    }
    /// vanilla getJumpDelay (MagmaCube ×4)
    fn jump_delay(&self, e: &mut EntityBase) -> i32 {
        let d = e.liv().random.next_int_bound(20) + 10;
        if self.kind == CubeKind::MagmaCube { d * 4 } else { d }
    }
    /// vanilla canDealDamage (Slime: not tiny; MagmaCube: always) && isEffectiveAi
    fn can_deal_damage(&self, e: &EntityBase) -> bool {
        (self.kind == CubeKind::MagmaCube || !Self::is_tiny(e)) && !self.mob.no_ai
    }
    /// vanilla getAttackDamage (MagmaCube +2)
    fn attack_damage(&self, e: &EntityBase) -> f32 {
        let d = crate::entity::living::hurt::attribute(e, attr::ATTACK_DAMAGE) as f32;
        if self.kind == CubeKind::MagmaCube { d + 2.0 } else { d }
    }
    /// vanilla dealDamage(target): alive, in melee range, in sight → mob attack damage
    fn deal_damage(&self, e: &mut EntityBase, ctx: &mut Ctx, target: DamageTarget<'_>) {
        if !e.is_alive_living() {
            return;
        }
        let info = match &target {
            DamageTarget::Player(i) => sensing::info_player(ctx, *i),
            DamageTarget::Direct(b, _) => sensing::info_entity(b),
        };
        if !within_melee_range(e, &info) || !sensing::has_line_of_sight(e, ctx, &info) {
            return;
        }
        let src = DamageSource::by("minecraft:mob_attack", crate::combat::actor_of_entity(e));
        let dmg = self.attack_damage(e);
        let hurt = match target {
            DamageTarget::Player(i) => crate::combat::hurt(ctx, crate::combat::Target::Player(i), &src, dmg),
            DamageTarget::Direct(b, l) => l.hurt(b, ctx, &src, dmg),
        };
        if hurt {
            let r = &mut e.liv().random;
            let pitch = (r.next_float() - r.next_float()) * 0.2 + 1.0;
            crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.slime.attack", 1.0, pitch);
            let weapon = e.liv().main_hand().clone();
            crate::combat::enchant::post_attack_effects(&weapon);
        }
    }
    /// vanilla AbstractCubeMob.remove(KILLED) for a dead cube: 2–4 half-size cubes
    fn split(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let s = size(e);
        if s <= 1 {
            return;
        }
        let width = e.dims()[0];
        let off = width / 2.0;
        let half = s / 2;
        let count = 2 + e.liv().random.next_int_bound(3);
        for i in 0..count {
            let xd = ((i % 2) as f32 - 0.5) * off;
            let zd = ((i / 2) as f32 - 0.5) * off;
            // vanilla convertTo(type, SPLIT_ON_DEATH, TRIGGERED): no finalizeSpawn
            let Some(mut child) = crate::entity::mobs::new_mob(ctx, e.kind, e.pos) else { return };
            split_common(e, &self.mob, &mut child);
            let yaw = e.liv().random.next_float() * 360.0;
            {
                let crate::entity::Entity { base, logic } = &mut child;
                if let Some(c) = logic.as_any_mut().downcast_mut::<CubeMob>() {
                    c.set_size(base, half, true);
                }
                let pos = Vec3::new(e.pos.x + xd as f64, e.pos.y + 0.5, e.pos.z + zd as f64);
                crate::entity::mobs::snap_to(base, pos, yaw, 0.0);
            }
            ctx.add_fresh_entity(child);
        }
    }
}

/// A damage target with its state at hand (players by index, or a mid-tick entity).
enum DamageTarget<'a> {
    Player(usize),
    Direct(&'a mut EntityBase, &'a mut dyn EntityLogic),
}

/// vanilla ConversionType.SPLIT_ON_DEATH + convertCommon (no equipment, no loot flag)
fn split_common(from: &mut EntityBase, from_mob: &Mob, to: &mut crate::entity::Entity) {
    let b = &mut to.base;
    b.permanently_invulnerable = from.permanently_invulnerable;
    b.invulnerable_time = from.invulnerable_time;
    b.portal_cooldown = from.portal_cooldown;
    b.tags = from.tags.clone();
    b.set_no_gravity(from.is_no_gravity());
    for k in [crate::entity::data::base::CUSTOM_NAME, crate::entity::data::base::CUSTOM_NAME_VISIBLE, crate::entity::data::base::SILENT] {
        if let Some(v) = from.data.get(k).cloned() {
            b.data.set(k, v);
        }
    }
    crate::entity::set_shared_flag(b, 0, from.remaining_fire_ticks > 0);
    if let Some(fs) = from.living.as_deref() {
        let kind = b.kind;
        let ts = b.liv();
        ts.absorption = fs.absorption;
        for eff in fs.effects.list.clone() {
            ts.add_effect(kind, eff);
        }
    }
    if let Some(m) = to.logic.mob_mut() {
        m.left_handed = from_mob.left_handed;
        m.no_ai = from_mob.no_ai;
        if from_mob.persistence_required {
            m.persistence_required = true;
        }
    }
    let flags = from.data.byte(crate::entity::living::data::MOB_FLAGS);
    to.base.data.set(crate::entity::living::data::MOB_FLAGS, DataValue::Byte(flags & 3));
}

impl HurtHooks for CubeMob {
    fn hurt_sound(&self, e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some(self.sound(e, "hurt"))
    }
    fn death_sound(&self, e: &EntityBase) -> Option<String> {
        Some(self.sound(e, "death"))
    }
    fn sound_volume(&self, e: &EntityBase) -> f32 {
        Self::volume(e)
    }
    fn experience_reward(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) -> i32 {
        crate::entity::ai::base_experience_reward(&self.mob, e)
    }
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, killed_by_player: bool) {
        crate::entity::ai::drop_mob_equipment(&self.mob, e, ctx, killed_by_player);
    }
    fn should_drop_loot(&self, _e: &EntityBase, ctx: &Ctx) -> bool {
        // vanilla AgeableMob/Mob: not a baby (cube mobs never are) and mob_drops
        ctx.rule_bool("minecraft:mob_drops")
    }
}

impl MobLike for CubeMob {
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
        // vanilla CubeMobFloatGoal constructor: navigation.setCanFloat(true)
        self.mob.nav.can_float = true;
        self.goals.add(1, Box::new(CubeFloatGoal));
        self.goals.add(4, Box::new(CubeRandomDirectionGoal { chosen_degrees: 0.0, next_randomize_time: 0 }));
        self.goals.add(5, Box::new(CubeKeepOnJumpingGoal));
        self.goals.add(2, Box::new(CubeAttackGoal { grow_tired_timer: 0 }));
        self.targets
            .add(1, NearestAttackableTargetGoal::full(TargetKind::Player, 10, true, false, None).with_mob_filter(FILTER_Y_WITHIN_4));
        self.targets.add(3, NearestAttackableTargetGoal::new(TargetKind::Kinds(vec![kind("minecraft:iron_golem")]), true));
    }
    fn target_filter(&self, e: &EntityBase, _ctx: &Ctx, filter: u8, t: &TargetInfo) -> bool {
        match filter {
            FILTER_Y_WITHIN_4 => (t.pos.y - e.pos.y).abs() <= 4.0,
            _ => true,
        }
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        None
    }
    fn is_monster(&self) -> bool {
        false
    }
    fn before_tick(&mut self, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.squish += (self.target_squish - self.squish) * 0.5;
    }
    /// vanilla AbstractCubeMob.tick after super.tick: landing squish (particles are client-side;
    /// their random draws happen on the server too)
    fn after_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if e.on_ground && !self.was_on_ground {
            let sz = e.dims()[0] * 2.0;
            let mut i = 0;
            while (i as f32) < sz * 16.0 {
                let r = &mut e.liv().random;
                let _dir = r.next_float();
                let _d = r.next_float();
                i += 1;
            }
            let vol = Self::volume(e);
            let r = &mut e.liv().random;
            let pitch = ((r.next_float() - r.next_float()) * 0.2 + 1.0) / 0.8;
            let s = self.sound(e, "squish");
            crate::entity::living::tick::play_entity_sound(e, ctx, &s, vol, pitch);
            self.target_squish = -0.5;
        } else if !e.on_ground && self.was_on_ground {
            self.target_squish = 1.0;
        }
        self.was_on_ground = e.on_ground;
        self.target_squish *= if self.kind == CubeKind::MagmaCube { 0.9 } else { 0.6 };
    }
    /// vanilla CubeMobMoveControl.tick
    fn tick_move_control(&mut self, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !self.mv.initialized {
            self.mv.initialized = true;
            self.mv.y_rot = 180.0 * e.y_rot / std::f32::consts::PI;
        }
        e.y_rot = rotlerp(e.y_rot, self.mv.y_rot, 90.0);
        e.y_head_rot = e.y_rot;
        let yr = e.y_rot;
        e.liv().y_body_rot = yr;
        if !self.mv.move_to {
            e.liv().zza = 0.0;
            return false;
        }
        self.mv.move_to = false;
        let speed = (self.mv.speed_modifier * crate::entity::living::hurt::attribute(e, attr::MOVEMENT_SPEED)) as f32;
        if e.on_ground {
            let st = e.liv();
            st.speed = speed;
            st.zza = speed;
            let d = self.mv.jump_delay;
            self.mv.jump_delay -= 1;
            if d <= 0 {
                self.mv.jump_delay = self.jump_delay(e);
                if self.mv.aggressive {
                    self.mv.jump_delay /= 3;
                }
                self.mob.jump = true;
                // vanilla doPlayJumpSound: size > 0
                if size(e) > 0 {
                    let vol = Self::volume(e);
                    let pitch = Self::sound_pitch(e);
                    let s = self.sound(e, "jump");
                    crate::entity::living::tick::play_entity_sound(e, ctx, &s, vol, pitch);
                }
                return false;
            }
            let st = e.liv();
            st.xxa = 0.0;
            st.zza = 0.0;
            st.speed = 0.0;
            return false;
        }
        let st = e.liv();
        st.speed = speed;
        st.zza = speed;
        false
    }
    /// vanilla AbstractCubeMob.jumpFromGround / MagmaCube.jumpFromGround
    fn custom_jump_from_ground(&self, e: &mut EntityBase, ctx: &Ctx) -> bool {
        let mut p = crate::entity::living::travel::jump_power(e, ctx);
        if self.kind == CubeKind::MagmaCube {
            p += size(e) as f32 * 0.1;
        }
        e.delta = Vec3::new(e.delta.x, p as f64, e.delta.z);
        e.needs_sync = true;
        true
    }
    /// vanilla MagmaCube.jumpInLiquid(LAVA)
    fn custom_jump_in_lava(&self, e: &mut EntityBase) -> bool {
        if self.kind != CubeKind::MagmaCube {
            return false;
        }
        e.delta = Vec3::new(e.delta.x, (0.22f32 + size(e) as f32 * 0.05) as f64, e.delta.z);
        e.needs_sync = true;
        true
    }
    /// vanilla AbstractCubeMob.playerTouch
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {
        if self.can_deal_damage(e) {
            self.deal_damage(e, ctx, DamageTarget::Player(player));
        }
    }
    /// vanilla AbstractCubeMob.push(entity): pushing iron golems get hurt
    fn pushed_by(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pusher: &mut EntityBase, pusher_logic: &mut dyn EntityLogic) {
        if pusher.kind == kind("minecraft:iron_golem") && self.can_deal_damage(e) {
            self.deal_damage(e, ctx, DamageTarget::Direct(pusher, pusher_logic));
        }
    }
    fn on_death_removal(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        self.split(e, ctx);
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::BABY, DataValue::Bool(false));
        d.define(data::AGE_LOCKED, DataValue::Bool(false));
        d.define(data::SIZE, DataValue::Int(1));
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("Size".into(), Tag::Int(size(e) - 1));
        out.insert("wasOnGround".into(), Tag::Byte(self.was_on_ground as i8));
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        let s = c.get("Size").and_then(|v| v.as_i32()).unwrap_or(0).wrapping_add(1);
        self.set_size(e, s, false);
        // vanilla reads Health and attribute bases after setSize
        if let Some(Tag::List(list)) = c.get("attributes") {
            for a in list.iter() {
                let Some(ac) = a.as_compound() else { continue };
                let (Some(id), Some(base)) = (ac.get("id").and_then(|v| v.as_str()), ac.get("base").and_then(|v| v.as_f64())) else {
                    continue;
                };
                if let Some(ai) = crate::entity::attributes::id_of(id)
                    && [attr::MAX_HEALTH, attr::MOVEMENT_SPEED, attr::ATTACK_DAMAGE, attr::ARMOR].contains(&ai)
                {
                    e.liv().attributes.set_base(ai, base);
                }
            }
            e.liv().refresh_dirty_attributes();
        }
        let max = e.liv().max_health();
        let h = c.get("Health").and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(max);
        e.set_health(h.clamp(0.0, max));
        self.was_on_ground = c.get("wasOnGround").and_then(|v| v.as_bool()).unwrap_or(false);
    }
    fn finalize(&mut self, e: &mut EntityBase, ctx: &mut Ctx, d: &DifficultyInstance, _reason: SpawnReason, group: &mut GroupData) {
        // Slime/MagmaCube: AgeableMobGroupData(false) when absent (no baby roll)
        let g = group.ageable.get_or_insert((0, false, 0.05));
        if g.1 && g.0 > 0 {
            // never reached with the cube mobs' own group data (shouldSpawnBaby = false)
            let _ = ctx.level.random.next_float();
        }
        g.0 += 1;
        crate::entity::mobs::base_finalize(self, e, ctx);
        // vanilla setSpawnSize (level random)
        let r = &mut ctx.level.random;
        let mut scale = r.next_int_bound(3);
        if scale < 2 && r.next_float() < 0.5 * d.special_multiplier() {
            scale += 1;
        }
        self.set_size(e, 1 << scale, true);
    }
    fn walk_weight(&self) -> fn(&Ctx, mc_protocol::types::BlockPos) -> f64 {
        crate::entity::ai::random_pos::zero_weight
    }
}

crate::impl_mob_logic!(CubeMob);

// ---- goals ------------------------------------------------------------------------------------

/// vanilla CubeMobFloatGoal
struct CubeFloatGoal;

impl Goal<CubeMob> for CubeFloatGoal {
    fn flags(&self) -> u8 {
        flag::JUMP | flag::MOVE
    }
    fn can_use(&mut self, _m: &mut CubeMob, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        crate::entity::living::travel::in_liquid(e)
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut CubeMob, e: &mut EntityBase, _ctx: &mut Ctx) {
        if e.liv().random.next_float() < 0.8 {
            m.mob.jump = true;
        }
        m.mv.speed_modifier = 1.2;
        m.mv.move_to = true;
    }
    fn name(&self) -> &'static str {
        "cube_float"
    }
}

/// vanilla CubeMobAttackGoal
struct CubeAttackGoal {
    grow_tired_timer: i32,
}

impl Goal<CubeMob> for CubeAttackGoal {
    fn flags(&self) -> u8 {
        flag::LOOK
    }
    fn can_use(&mut self, m: &mut CubeMob, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        get_target(&m.mob, ctx).and_then(|id| sensing::info(ctx, id)).is_some_and(|t| sensing::can_attack(ctx, e, &t))
    }
    fn start(&mut self, _m: &mut CubeMob, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.grow_tired_timer = reduced_tick_delay(300);
    }
    fn can_continue_to_use(&mut self, m: &mut CubeMob, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !get_target(&m.mob, ctx).and_then(|id| sensing::info(ctx, id)).is_some_and(|t| sensing::can_attack(ctx, e, &t)) {
            return false;
        }
        self.grow_tired_timer -= 1;
        self.grow_tired_timer > 0
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut CubeMob, e: &mut EntityBase, ctx: &mut Ctx) {
        if let Some(t) = get_target(&m.mob, ctx).and_then(|id| sensing::info(ctx, id)) {
            // vanilla Mob.lookAt(target, 10, 10)
            crate::entity::ai::control::mob_look_at(e, t.pos, t.eye_y, 10.0, 10.0);
        }
        let deal = m.can_deal_damage(e);
        m.mv.y_rot = e.y_rot;
        m.mv.aggressive = deal;
    }
    fn name(&self) -> &'static str {
        "cube_attack"
    }
}

/// vanilla CubeMobRandomDirectionGoal
struct CubeRandomDirectionGoal {
    chosen_degrees: f32,
    next_randomize_time: i32,
}

impl Goal<CubeMob> for CubeRandomDirectionGoal {
    fn flags(&self) -> u8 {
        flag::LOOK
    }
    fn can_use(&mut self, m: &mut CubeMob, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        get_target(&m.mob, ctx).is_none()
            && (e.on_ground || crate::entity::living::travel::in_liquid(e) || e.liv().effects.has(crate::entity::effects::id::LEVITATION))
    }
    fn tick(&mut self, m: &mut CubeMob, e: &mut EntityBase, _ctx: &mut Ctx) {
        self.next_randomize_time -= 1;
        if self.next_randomize_time <= 0 {
            let r = e.liv().random.next_int_bound(60);
            self.next_randomize_time = adjusted_tick_delay(false, 40 + r);
            self.chosen_degrees = e.liv().random.next_int_bound(360) as f32;
        }
        m.mv.y_rot = self.chosen_degrees;
        m.mv.aggressive = false;
    }
    fn name(&self) -> &'static str {
        "cube_random_direction"
    }
}

/// vanilla CubeMobKeepOnJumpingGoal
struct CubeKeepOnJumpingGoal;

impl Goal<CubeMob> for CubeKeepOnJumpingGoal {
    fn flags(&self) -> u8 {
        flag::JUMP | flag::MOVE
    }
    fn can_use(&mut self, _m: &mut CubeMob, e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        e.vehicle.is_none()
    }
    fn tick(&mut self, m: &mut CubeMob, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.mv.speed_modifier = 1.0;
        m.mv.move_to = true;
    }
    fn name(&self) -> &'static str {
        "cube_keep_on_jumping"
    }
}
