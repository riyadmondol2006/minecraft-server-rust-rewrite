//! Mob AI: vanilla `Mob` state and tick (`Mob.tick` → `LivingEntity.tick/aiStep` →
//! `Mob.serverAiStep`), goal selectors ([`goal`]), controls ([`control`]), pathfinding
//! ([`nav`]), common goals ([`goals`]), sensing/targeting ([`sensing`]), random positions
//! ([`random_pos`]), a minimal `Brain` for brain-driven mobs ([`brain`]).
//!
//! A mob type is a struct holding a [`Mob`] plus its own fields and two
//! `goal::GoalSelector<Self>`s; it implements [`MobLike`] (+ `EntityLogic` + `HurtHooks`) and
//! calls [`mob_tick`] from `EntityLogic::tick`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod brain;
pub mod control;
pub mod goal;
pub mod goals;
pub mod nav;
pub mod random_pos;
pub mod sensing;

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::attributes::{Modifier, Op, attr};
use crate::entity::living::hurt::HurtHooks;
use crate::entity::living::{self, LivingState};
use crate::entity::{EntityBase, EntityLogic, data::base};
use crate::game::ctx::Ctx;
use control::{BodyRotationControl, LookControl, MoveControl};
use goal::{GoalSelector, flag};
use nav::Malus;
use nav::navigation::{NavKind, Navigation};

/// vanilla Mob fields (+ the controls and navigation it owns).
pub struct Mob {
    pub move_control: MoveControl,
    pub look: LookControl,
    pub body: BodyRotationControl,
    /// vanilla JumpControl.jump
    pub jump: bool,
    pub nav: Navigation,
    pub malus: Malus,
    pub sensing: sensing::Sensing,
    /// vanilla target (network id)
    pub target: Option<i32>,
    pub persistence_required: bool,
    pub can_pick_up_loot: bool,
    pub ambient_sound_time: i32,
    pub xp_reward: i32,
    /// vanilla DropChances (EquipmentSlot order; default 0.085)
    pub drop_chances: [f32; 8],
    pub home: Option<(BlockPos, i32)>,
    pub max_head_x_rot: i32,
    pub max_head_y_rot: i32,
    pub head_rot_speed: i32,
    pub ambient_sound_interval: i32,
    /// vanilla aggressive mob flag mirror
    pub aggressive: bool,
    /// vanilla isPanicking (a running PanicGoal)
    pub panicking: bool,
    pub left_handed: bool,
    pub no_ai: bool,
    pub registered: bool,
}

pub const DEFAULT_DROP_CHANCE: f32 = 0.085;

impl Mob {
    /// vanilla Mob constructor state for an entity of `entity` type (PathNavigation sizes its
    /// node budget from the type's FOLLOW_RANGE base value).
    pub fn new(entity: mc_data::EntityKind, kind: NavKind) -> Mob {
        let fr = crate::entity::attributes::AttributeMap::type_base(entity, attr::FOLLOW_RANGE);
        Mob {
            move_control: MoveControl::default(),
            look: LookControl::default(),
            body: BodyRotationControl::default(),
            jump: false,
            nav: Navigation::new(kind, fr),
            malus: Malus::default(),
            sensing: sensing::Sensing::default(),
            target: None,
            persistence_required: false,
            can_pick_up_loot: false,
            ambient_sound_time: 0,
            xp_reward: 0,
            drop_chances: [DEFAULT_DROP_CHANCE; 8],
            home: None,
            max_head_x_rot: 40,
            max_head_y_rot: 75,
            head_rot_speed: 10,
            ambient_sound_interval: 80,
            aggressive: false,
            panicking: false,
            left_handed: false,
            no_ai: false,
            registered: false,
        }
    }
    /// vanilla LookControl.setLookAt(x, y, z) with the mob's default speeds
    pub fn look_at(&mut self, at: Vec3) {
        let (y, x) = (self.head_rot_speed as f32, self.max_head_x_rot as f32);
        self.look.set_look_at(at, y, x);
    }
    pub fn look_at_with(&mut self, at: Vec3, y_max: f32, x_max: f32) {
        self.look.set_look_at(at, y_max, x_max);
    }
    /// vanilla Mob.isWithinHome / hasHome
    pub fn is_within_home(&self, p: BlockPos) -> bool {
        match self.home {
            None => true,
            Some((h, r)) => {
                let (dx, dy, dz) = (h.x as f64 - p.x as f64, h.y as f64 - p.y as f64, h.z as f64 - p.z as f64);
                dx * dx + dy * dy + dz * dz < r.wrapping_mul(r) as f64
            }
        }
    }
}

/// A mob logic type (vanilla `Mob` subclass hooks).
#[allow(unused_variables)]
pub trait MobLike: EntityLogic + HurtHooks + Sized + 'static {
    fn ai(&self) -> &Mob;
    fn ai_mut(&mut self) -> &mut Mob;
    fn goals(&mut self) -> &mut GoalSelector<Self>;
    fn target_goals(&mut self) -> &mut GoalSelector<Self>;
    /// vanilla registerGoals (called once, on the first tick)
    fn register_goals(&mut self, e: &mut EntityBase) {}
    /// vanilla customServerAiStep
    fn custom_server_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla getAmbientSound (`None` = silent)
    fn ambient_sound(&self, e: &EntityBase) -> Option<String> {
        crate::entity::living::hurt::type_sound(e.kind, "ambient", None)
    }
    /// vanilla aiStep additions after LivingEntity.aiStep (sun burning, loot pickup, …)
    fn after_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla is(EntityTypeTags.BURN_IN_DAYLIGHT) handling is generic; types add extras here
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    fn after_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla removeWhenFarAway
    fn remove_when_far_away(&self, e: &EntityBase, dist_sqr: f64) -> bool {
        true
    }
    /// vanilla isSunBurnTick-burning types: the helmet slot protects
    fn sun_protection_slot(&self) -> crate::combat::items::Slot {
        crate::combat::items::Slot::Head
    }
    /// vanilla getMaxFallDistance contributions for pathing etc.
    fn is_sprinting(&self) -> bool {
        false
    }
    /// vanilla setBaby for types with a baby flag
    fn set_baby_flag(&mut self, e: &mut EntityBase, baby: bool) {}
    /// vanilla `instanceof Monster` (Monster.aiStep: updateNoActionTime)
    fn is_monster(&self) -> bool {
        false
    }
    /// vanilla PathfinderMob.getWalkTargetValue (random position weighting)
    fn walk_weight(&self) -> fn(&Ctx, BlockPos) -> f64 {
        random_pos::zero_weight
    }
    /// vanilla Mob.doHurtTarget
    fn do_hurt_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: crate::combat::Target) -> bool {
        crate::combat::attack::mob_do_hurt_target(ctx, e, target)
    }
    /// vanilla Mob.save keys + type keys
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {}
    fn load_mob(&mut self, e: &mut EntityBase, nbt: &Compound) {}
    /// vanilla defineSynchedData of the type (slots after the Mob flags)
    fn define_type_data(&self, d: &mut crate::entity::SynchedData) {}
    /// NBT keys the type's save_mob writes (removed from the preserved raw compound)
    fn type_keys(&self) -> &'static [&'static str] {
        &[]
    }
    /// vanilla isPushedByFluid
    fn pushed_by_fluid(&self, e: &EntityBase) -> bool {
        true
    }
    /// vanilla Mob.interact / mobInteract
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> crate::block::InteractionResult {
        crate::block::InteractionResult::Pass
    }
    /// vanilla finalizeSpawn of the type (call [`crate::entity::mobs::base_finalize`] where
    /// vanilla calls super.finalizeSpawn)
    fn finalize(
        &mut self,
        e: &mut EntityBase,
        ctx: &mut Ctx,
        d: &crate::entity::difficulty::DifficultyInstance,
        reason: crate::entity::mobs::SpawnReason,
        group: &mut crate::entity::mobs::GroupData,
    ) {
        crate::entity::mobs::base_finalize(self, e, ctx);
    }
    /// vanilla isAggressive-dependent visuals / sounds on target change
    fn on_target_changed(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: Option<i32>) {}
    /// vanilla setTarget overrides that refuse some targets (Creeper: goats)
    fn accepts_target(&self, ctx: &Ctx, target: i32) -> bool {
        true
    }
    /// subclass part of causeFallDamage after `super.causeFallDamage` (Creeper swell)
    fn after_fall_damage(&mut self, e: &mut EntityBase, fall_distance: f64) {}
    /// vanilla Mob.wantsToPickUp(level, stack) (default: equipment rules; see
    /// `crate::entity::mobs::pickup`)
    fn wants_to_pick_up(&self, e: &EntityBase, ctx: &Ctx, stack: &crate::item::ItemStack) -> bool {
        let _ = ctx;
        crate::entity::mobs::pickup::wants_to_pick_up_default(self, e, stack)
    }
    /// vanilla Mob.pickUpItem(level, itemEntity) (default: equip the item)
    fn pick_up_item(&mut self, e: &mut EntityBase, ctx: &mut Ctx, item: crate::entity::Handle) {
        crate::entity::mobs::pickup::pick_up_item_default(self, e, ctx, item);
    }
    /// vanilla Mob.canHoldItem
    fn can_hold_item(&self, e: &EntityBase, stack: &crate::item::ItemStack) -> bool {
        true
    }
    /// vanilla Mob.getPreferredWeaponType (an item tag)
    fn preferred_weapon_tag(&self) -> Option<&'static str> {
        None
    }
    /// vanilla LivingEntity.canUseSlot
    fn can_use_slot(&self, slot: crate::combat::items::Slot) -> bool {
        true
    }
    /// vanilla Mob.canReplaceCurrentItem
    fn can_replace_current_item(
        &self,
        e: &EntityBase,
        new: &crate::item::ItemStack,
        current: &crate::item::ItemStack,
        slot: crate::combat::items::Slot,
    ) -> bool {
        crate::entity::mobs::pickup::can_replace_current_item_default(self, e, new, current, slot)
    }
    /// vanilla Mob.getPickupReach()
    fn pickup_reach(&self) -> (f64, f64, f64) {
        (1.0, 0.0, 1.0)
    }
    /// The serial in the brain's PATH memory (brain mobs)
    fn path_memory_serial(&self) -> Option<u32> {
        None
    }
    /// Entity-random draws of the vanilla constructor that happen before LivingEntity's yaw
    /// draw (`defineSynchedData` defaults such as ZombieVillager's random profession)
    fn construct_random(&mut self, e: &mut EntityBase, r: &mut mc_worldgen::random::LegacyRandom) {}
    /// Entity-random draws of the vanilla constructor after LivingEntity's yaw draw (the
    /// chicken's `eggTime`)
    fn after_construct(&mut self, e: &mut EntityBase) {}
    /// Selectors of `NearestAttackableTargetGoal`s that need the mob (`with_mob_filter(id)`)
    fn target_filter(&self, e: &EntityBase, ctx: &Ctx, filter: u8, t: &sensing::TargetInfo) -> bool {
        true
    }
    /// vanilla MoveControl.tick (types with their own control override this). Returns whether
    /// the jump control should jump.
    fn tick_move_control(&mut self, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let mut mc = std::mem::take(&mut self.ai_mut().move_control);
        let jump = mc.tick(e, ctx, |e, dx, dz| control::is_walkable(e, ctx, dx, dz));
        self.ai_mut().move_control = mc;
        jump
    }
    /// vanilla jumpFromGround overrides (cube mobs); `true` = handled
    fn custom_jump_from_ground(&self, e: &mut EntityBase, ctx: &Ctx) -> bool {
        false
    }
    /// vanilla jumpInLiquid(LAVA) overrides (magma cubes); `true` = handled
    fn custom_jump_in_lava(&self, e: &mut EntityBase) -> bool {
        false
    }
    /// vanilla Entity.playerTouch
    fn player_touch(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize) {}
    /// vanilla Entity.push(pusher) subclass part: `pusher` pushed this mob (cube mobs hurt
    /// iron golems)
    fn pushed_by(&mut self, e: &mut EntityBase, ctx: &mut Ctx, pusher: &mut EntityBase, pusher_logic: &mut dyn crate::entity::EntityLogic) {
    }
    /// vanilla isSensitiveToWater (endermen: drowning damage in water or rain)
    fn is_sensitive_to_water(&self) -> bool {
        false
    }
    /// vanilla setTarget overrides run on every call (Enderman: speed modifier, creepy flag,
    /// targetChangeTime)
    fn after_set_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: Option<i32>) {}
    /// the type's aiStep part before `super.aiStep()` (Enderman: persistent anger)
    fn before_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla hurtServer overrides; `Some(result)` replaces the default flow (call
    /// `living::hurt::hurt_server` for `super.hurtServer`)
    fn hurt_override(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &crate::entity::damage::DamageSource, amount: f32) -> Option<bool> {
        None
    }
    /// vanilla remove(KILLED) subclass part after the death animation (cube mobs split)
    fn on_death_removal(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {}
    /// vanilla Mob.checkSpawnObstruction
    fn spawn_obstruction(&self, e: &EntityBase, ctx: &Ctx, bb: &crate::physics::Aabb) -> bool {
        !crate::entity::living::fluid::contains_any_liquid(&*ctx.level, bb) && crate::entity::spawn::is_unobstructed(ctx, bb, e.id)
    }
    /// vanilla LivingEntity.doPush(entity) extras before the push (IronGolem targets enemies)
    fn on_push(&mut self, e: &mut EntityBase, ctx: &mut Ctx, other: i32, other_kind: mc_data::EntityKind) {}
}

/// Create the living state for a fresh mob of `kind` (vanilla LivingEntity constructor:
/// `setHealth(getMaxHealth())`, yRot = random * 2π degrees… vanilla uses radians-like scale).
pub fn init_living(e: &mut EntityBase, seed: i64) {
    init_living_with(e, seed, &mut |_, _| {});
}

/// [`init_living`] with the constructor's earlier random draws (`construct_random`).
pub fn init_living_with(e: &mut EntityBase, seed: i64, pre: &mut dyn FnMut(&mut EntityBase, &mut mc_worldgen::random::LegacyRandom)) {
    let mut st = LivingState::new(e.kind, seed);
    pre(e, &mut st.random);
    // vanilla LivingEntity constructor: setYRot(random.nextFloat() * 6.2831855f); yHeadRot = yRot
    let r = st.random.next_float() * 6.2831855;
    e.y_rot = r;
    e.y_head_rot = r;
    st.y_body_rot = r;
    let max = st.max_health();
    e.living = Some(Box::new(st));
    e.data.set(living::data::HEALTH, crate::entity::DataValue::Float(max));
}

/// The living state of a mob being loaded from NBT: created like the vanilla constructor (the
/// constructor's random yaw draw happens, then the saved rotation is kept).
pub fn ensure_living_for_load(e: &mut EntityBase) {
    ensure_living_for_load_with(e, &mut |_, _| {});
}

/// [`ensure_living_for_load`] with the constructor's earlier random draws.
pub fn ensure_living_for_load_with(e: &mut EntityBase, pre: &mut dyn FnMut(&mut EntityBase, &mut mc_worldgen::random::LegacyRandom)) {
    if e.living.is_some() {
        return;
    }
    let (y, x, h) = (e.y_rot, e.x_rot, e.y_head_rot);
    init_living_with(e, rand::random(), pre);
    e.y_rot = y;
    e.x_rot = x;
    e.y_head_rot = h;
    if let Some(st) = e.living.as_deref_mut() {
        // vanilla Entity.load: setYBodyRot(yRot) / setYHeadRot(yRot)
        st.y_body_rot = y;
        st.y_body_rot_o = y;
        st.y_head_rot_o = h;
    }
}

/// vanilla Mob.finalizeSpawn's common part: FOLLOW_RANGE random spawn bonus (triangle(0,
/// 0.11485)), left-handedness (5%).
pub fn finalize_spawn(m: &mut Mob, e: &mut EntityBase, random: &mut mc_worldgen::random::LegacyRandom) {
    let st = e.liv();
    if !st.attributes.has_modifier(attr::FOLLOW_RANGE, "minecraft:random_spawn_bonus") {
        // vanilla RandomSource.triangle(mode, deviation) = mode + deviation * (nextDouble() - nextDouble())
        let bonus = 0.0 + 0.11485000000000001 * (random.next_double() - random.next_double());
        st.attributes.add_permanent(attr::FOLLOW_RANGE, Modifier::new("minecraft:random_spawn_bonus", bonus, Op::AddMultipliedBase));
    }
    m.left_handed = random.next_float() < 0.05;
    let flags = e.data.byte(living::data::MOB_FLAGS);
    let nf = if m.left_handed { flags | 2 } else { flags & !2 };
    e.data.set(living::data::MOB_FLAGS, crate::entity::DataValue::Byte(nf));
}

/// vanilla Mob.setAggressive (data flag 4)
pub fn set_aggressive(m: &mut Mob, e: &mut EntityBase, v: bool) {
    m.aggressive = v;
    let flags = e.data.byte(living::data::MOB_FLAGS);
    let nf = if v { flags | 4 } else { flags & !4 };
    e.data.set(living::data::MOB_FLAGS, crate::entity::DataValue::Byte(nf));
}

/// vanilla Mob.setTarget (asValidTarget: no creative/spectator players, canAttack)
pub fn set_target<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx, target: Option<i32>) {
    if let Some(id) = target
        && !m.accepts_target(ctx, id)
    {
        return;
    }
    let t = target.filter(|id| sensing::is_valid_target(ctx, *id));
    if m.ai().target != t {
        m.ai_mut().target = t;
        m.ai_mut().nav.has_target = t.is_some();
        m.on_target_changed(e, ctx, t);
    }
    m.after_set_target(e, ctx, t);
}

/// vanilla Mob.getTarget (re-validated each call)
pub fn get_target(m: &Mob, ctx: &Ctx) -> Option<i32> {
    m.target.filter(|id| sensing::is_valid_target(ctx, *id))
}

/// The full vanilla tick of a mob: `Mob.tick` → `LivingEntity.tick` → baseTick + aiStep.
pub fn mob_tick<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    if !m.ai().registered {
        m.ai_mut().registered = true;
        m.register_goals(e);
    }
    m.before_tick(e, ctx);
    // ---- LivingEntity.baseTick (+ Mob.baseTick: ambient sounds)
    living::tick::living_base_tick(e, m, ctx);
    if e.removed.is_some() {
        if e.removed == Some(crate::entity::RemovalReason::Killed) && e.is_dead_or_dying() {
            m.on_death_removal(e, ctx);
        }
        return;
    }
    if e.is_alive_living() {
        let r = e.liv().random.next_int_bound(1000);
        let mob = m.ai_mut();
        let t = mob.ambient_sound_time;
        mob.ambient_sound_time += 1;
        if r < t {
            mob.ambient_sound_time = -mob.ambient_sound_interval;
            if let Some(s) = m.ambient_sound(e) {
                let vol = m.sound_volume(e);
                let base = if m.is_baby(e) { m.baby_voice_base() } else { 1.0 };
                let pitch = living::hurt::voice_pitch_base(e.liv(), base);
                living::tick::play_entity_sound(e, ctx, &s, vol, pitch);
            }
        }
    }
    // ---- LivingEntity.tick (server part before aiStep)
    living::updating_using_item(e);
    tick_arrows(e);
    let changes = living::collect_equipment_changes(e.liv());
    if !changes.is_empty() {
        let reg: &crate::data::GameData = &ctx.shared.data;
        let pkt = mc_protocol::packets::play::SetEquipment {
            id: e.id,
            slots: changes.into_iter().map(|(s, st)| (s as u8, st.to_network(reg))).collect(),
        };
        e.tracked.broadcast(&pkt);
        living::tick::clamp_health_after_attributes(e);
    }
    if e.tick_count % 20 == 0 {
        let tc = e.tick_count;
        let alive = e.is_alive_living();
        let _ = e.liv().combat.recheck_status(tc, alive);
    }
    if e.removed.is_none() {
        ai_step(m, e, ctx);
    }
    // vanilla Mob.tickHeadTurn → BodyRotationControl.clientTick
    let max_head = m.ai().max_head_y_rot as f32;
    let carrying = false;
    let mut body = std::mem::take(&mut m.ai_mut().body);
    body.client_tick(e, max_head, carrying);
    m.ai_mut().body = body;
    e.liv().refresh_dirty_attributes();
    living::tick::clamp_health_after_attributes(e);
    let st = e.liv();
    if st.impulse_grace > 0 {
        st.impulse_grace -= 1;
    }
    // ---- Mob.tick
    if e.tick_count % 5 == 0 {
        update_control_flags(m, e);
    }
    let glowing = e.glowing_tag;
    if let Some(st) = e.living.as_deref_mut() {
        living::update_dirty_effects(st, &mut e.data, glowing);
    }
    m.after_tick(e, ctx);
}

/// vanilla LivingEntity.tick arrow/stinger counters
fn tick_arrows(e: &mut EntityBase) {
    use crate::entity::DataValue;
    for (slot, timer) in [(living::data::ARROW_COUNT, 0usize), (living::data::STINGER_COUNT, 1)] {
        let count = e.data.int(slot);
        if count <= 0 {
            continue;
        }
        let st = e.liv();
        let t = if timer == 0 { &mut st.remove_arrow_time } else { &mut st.remove_stinger_time };
        if *t <= 0 {
            *t = 20 * (30 - count);
        }
        *t -= 1;
        if *t <= 0 {
            e.data.set(slot, DataValue::Int(count - 1));
        }
    }
}

/// vanilla Mob.updateControlFlags (no mob passengers / boats in mcrs yet: all enabled)
fn update_control_flags<M: MobLike>(m: &mut M, e: &EntityBase) {
    let no_controller = true;
    let not_in_boat = e.vehicle.is_none();
    let g = m.goals();
    g.set_control_flag(flag::MOVE, no_controller);
    g.set_control_flag(flag::JUMP, no_controller && not_in_boat);
    g.set_control_flag(flag::LOOK, no_controller);
}

/// vanilla Mob.aiStep → LivingEntity.aiStep (+ Mob additions).
fn ai_step<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    m.before_ai_step(e, ctx);
    if m.is_monster() {
        // vanilla Monster.updateNoActionTime
        let br = sensing::light_level_dependent_magic_value(ctx, e);
        if br > 0.5 {
            e.liv().no_action_time += 2;
        }
    }
    living::travel::ai_step_pre(e);
    if e.is_dead_or_dying() {
        let st = e.liv();
        st.jumping = false;
        st.xxa = 0.0;
        st.zza = 0.0;
    } else if !m.ai().no_ai {
        server_ai_step(m, e, ctx);
    }
    let sprinting = m.is_sprinting();
    let effective_ai = !m.ai().no_ai;
    living::travel::ai_step_post(e, m, ctx, sprinting, effective_ai);
    if crate::entity::living::entity_has_tag(e.kind, "minecraft:burn_in_daylight") {
        burn_undead(m, e, ctx);
    }
    // vanilla Mob.aiStep looting: canPickUpLoot && alive && !dead && mob_griefing
    if m.ai().can_pick_up_loot && e.is_alive_living() && !e.liv().dead && ctx.rule_bool("minecraft:mob_griefing") {
        let (rx, ry, rz) = m.pickup_reach();
        let area = e.bb().inflate(rx, ry, rz);
        let item_kind = crate::entity::types::kind("minecraft:item");
        let mut found: Vec<(crate::entity::Handle, crate::item::ItemStack)> = Vec::new();
        ctx.level.entities.query(&area, |h, x| {
            if x.base.kind == item_kind
                && x.base.removed.is_none()
                && x.base.bb().intersects(&area)
                && let Some(it) = x.logic_as::<crate::entity::types::item::ItemEntity>()
                && !it.item.is_empty()
                && it.pickup_delay <= 0
            {
                found.push((h, it.item.clone()));
            }
            true
        });
        for (h, stack) in found {
            // vanilla re-checks isRemoved / isEmpty / pickup delay per entity in list order
            let still = ctx.level.entities.get(h).is_some_and(|x| x.base.removed.is_none());
            if still && m.wants_to_pick_up(e, ctx, &stack) {
                m.pick_up_item(e, ctx, h);
            }
        }
    }
    m.after_ai_step(e, ctx);
}

/// vanilla Mob.getBaseExperienceReward: xpReward + 1..3 per worn item whose drop chance ≤ 1
pub fn base_experience_reward(m: &Mob, e: &mut EntityBase) -> i32 {
    if m.xp_reward <= 0 {
        return m.xp_reward;
    }
    let mut r = m.xp_reward;
    for s in crate::combat::items::Slot::ALL {
        // vanilla EquipmentSlot.canIncreaseExperience: humanoid slots (not body / saddle)
        if matches!(s, crate::combat::items::Slot::Body | crate::combat::items::Slot::Saddle) {
            continue;
        }
        let st = e.liv();
        if !st.equipment[s as usize].is_empty() && m.drop_chances[s as usize] <= 1.0 {
            r += 1 + st.random.next_int_bound(3);
        }
    }
    r
}

/// vanilla Mob.serverAiStep
fn server_ai_step<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    e.liv().no_action_time += 1;
    m.ai_mut().sensing.tick();
    let id_tick = e.tick_count.wrapping_add(e.id);
    let mut targets = std::mem::take(m.target_goals());
    let mut goals = std::mem::take(m.goals());
    if id_tick % 2 == 0 || e.tick_count <= 1 {
        targets.tick(m, e, ctx);
        goals.tick(m, e, ctx);
    } else {
        targets.tick_running(m, e, ctx, false);
        goals.tick_running(m, e, ctx, false);
    }
    *m.target_goals() = targets;
    *m.goals() = goals;
    // navigation.tick → moveControl.setWantedPosition
    let malus = m.ai().malus.clone();
    let wanted = m.ai_mut().nav.tick(e, ctx, &malus);
    if let Some((x, y, z, s)) = wanted {
        m.ai_mut().move_control.set_wanted_position(x, y, z, s);
    }
    m.custom_server_ai_step(e, ctx);
    // controls: move, look, jump
    let jump = m.tick_move_control(e, ctx);
    if jump {
        m.ai_mut().jump = true;
    }
    let nav_done = m.ai().nav.is_done();
    let max_head = m.ai().max_head_y_rot as f32;
    let mut look = std::mem::take(&mut m.ai_mut().look);
    look.tick(e, nav_done, max_head, true);
    m.ai_mut().look = look;
    let j = std::mem::take(&mut m.ai_mut().jump);
    e.liv().jumping = j;
}

/// vanilla Mob.burnUndead / isSunBurnTick
fn burn_undead<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    if !e.is_alive_living() || !is_sun_burn_tick(e, ctx) {
        return;
    }
    let slot = m.sun_protection_slot();
    let st = e.liv();
    let helmet = &st.equipment[slot as usize];
    if !helmet.is_empty() {
        if helmet.is_damageable_item() {
            let amount = st.random.next_int_bound(2);
            let mut stack = std::mem::take(&mut st.equipment[slot as usize]);
            if crate::combat::equipment::hurt_and_break(&mut stack, amount, false, &mut st.random) {
                crate::combat::packets::broadcast_entity_event(e, crate::combat::equipment::break_event(slot));
            }
            e.liv().equipment[slot as usize] = stack;
        }
        return;
    }
    // vanilla igniteForSeconds(8)
    if e.remaining_fire_ticks < 160 {
        e.remaining_fire_ticks = 160;
    }
}

/// vanilla Mob.isSunBurnTick (MONSTERS_BURN: overworld daytime with sky darkening below 4)
#[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN semantics of vanilla's float comparisons
pub fn is_sun_burn_tick(e: &mut EntityBase, ctx: &Ctx) -> bool {
    if !sensing::monsters_burn(ctx) {
        return false;
    }
    let br = sensing::light_level_dependent_magic_value(ctx, e);
    let rounded = BlockPos::new(crate::physics::floor(e.pos.x), crate::physics::floor(e.eye_y()), crate::physics::floor(e.pos.z));
    // vanilla evaluates left to right: the random is only drawn when br > 0.5
    if !(br > 0.5) {
        return false;
    }
    let r = e.liv().random.next_float();
    if !(r * 30.0 < (br - 0.4) * 2.0) {
        return false;
    }
    let in_non_burnable = e.in_water() || crate::entity::living::travel::is_in_rain(e, ctx) || e.in_powder_snow || e.was_in_powder_snow;
    !in_non_burnable && sensing::can_see_sky(ctx, rounded)
}

/// vanilla Mob.checkDespawn (called by the level for every entity in the tick list)
pub fn check_despawn<M: MobLike>(m: &mut M, e: &mut EntityBase, ctx: &mut Ctx) {
    if ctx.world.difficulty as i32 == 0 && !sensing::allowed_in_peaceful(e.kind) {
        e.discard();
        return;
    }
    // vanilla requiresCustomPersistence: passengers (Mob default)
    let persistent = m.ai().persistence_required || e.vehicle.is_some();
    let Some((_, dist_sqr)) = sensing::nearest_player(ctx, e.pos, -1.0, sensing::not_spectator) else {
        e.liv().no_action_time = 0;
        return;
    };
    let cat = sensing::category_of(e.kind);
    let despawn = cat.despawn_distance.wrapping_mul(cat.despawn_distance);
    if !persistent && dist_sqr > despawn as f64 && <M as MobLike>::remove_when_far_away(m, e, dist_sqr) {
        e.discard();
    }
    let no_despawn = cat.no_despawn_distance.wrapping_mul(cat.no_despawn_distance);
    // vanilla evaluates `random.nextInt(800)` only after the persistence and idle checks
    if !persistent
        && e.liv().no_action_time > 600
        && e.liv().random.next_int_bound(800) == 0
        && dist_sqr > no_despawn as f64
        && <M as MobLike>::remove_when_far_away(m, e, dist_sqr)
    {
        e.discard();
    } else if dist_sqr < no_despawn as f64 {
        e.liv().no_action_time = 0;
    }
}

// ---- persistence ------------------------------------------------------------------------------

/// Keys of vanilla Mob.addAdditionalSaveData (+ LivingEntity's).
pub const MOB_KEYS: &[&str] = &["CanPickUpLoot", "PersistenceRequired", "drop_chances", "home_radius", "home_pos", "LeftHanded", "NoAI"];

/// vanilla LivingEntity + Mob addAdditionalSaveData
pub fn save_mob_common(m: &Mob, e: &EntityBase, out: &mut Compound) {
    if let Some(st) = e.living.as_deref() {
        living::save_living(st, e.health(), e.tick_count, out);
    }
    out.insert("CanPickUpLoot".into(), Tag::Byte(m.can_pick_up_loot as i8));
    out.insert("PersistenceRequired".into(), Tag::Byte(m.persistence_required as i8));
    if m.drop_chances.iter().any(|c| *c != DEFAULT_DROP_CHANCE) {
        let mut dc = Compound::new();
        for s in crate::combat::items::Slot::ALL {
            let v = m.drop_chances[s as usize];
            if v != DEFAULT_DROP_CHANCE {
                dc.insert(s.name().into(), Tag::Float(v));
            }
        }
        out.insert("drop_chances".into(), Tag::Compound(dc));
    } else {
        out.shift_remove("drop_chances");
    }
    if let Some((p, r)) = m.home {
        out.insert("home_radius".into(), Tag::Int(r));
        out.insert("home_pos".into(), Tag::IntArray(vec![p.x, p.y, p.z]));
    }
    out.insert("LeftHanded".into(), Tag::Byte(m.left_handed as i8));
    if m.no_ai {
        out.insert("NoAI".into(), Tag::Byte(1));
    } else {
        out.shift_remove("NoAI");
    }
}

/// vanilla LivingEntity + Mob readAdditionalSaveData
pub fn load_mob_common(m: &mut Mob, e: &mut EntityBase, c: &Compound) {
    let tc = e.tick_count;
    if let Some(st) = e.living.as_deref_mut() {
        let h = living::load_living(st, tc, c);
        let max = st.max_health();
        e.data.set(living::data::HEALTH, crate::entity::DataValue::Float(h.clamp(0.0, max)));
    }
    m.can_pick_up_loot = c.get("CanPickUpLoot").and_then(|v| v.as_bool()).unwrap_or(false);
    m.persistence_required = c.get("PersistenceRequired").and_then(|v| v.as_bool()).unwrap_or(false);
    if let Some(Tag::Compound(dc)) = c.get("drop_chances") {
        for s in crate::combat::items::Slot::ALL {
            if let Some(v) = dc.get(s.name()).and_then(|v| v.as_f64()) {
                m.drop_chances[s as usize] = v as f32;
            }
        }
    }
    let r = c.get("home_radius").and_then(|v| v.as_i32()).unwrap_or(-1);
    if r >= 0 {
        let p = c
            .get("home_pos")
            .and_then(|v| v.as_int_array())
            .filter(|a| a.len() == 3)
            .map(|a| BlockPos::new(a[0], a[1], a[2]))
            .unwrap_or(BlockPos::new(0, 0, 0));
        m.home = Some((p, r));
    }
    m.left_handed = c.get("LeftHanded").and_then(|v| v.as_bool()).unwrap_or(false);
    m.no_ai = c.get("NoAI").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut flags = e.data.byte(living::data::MOB_FLAGS);
    flags = if m.no_ai { flags | 1 } else { flags & !1 };
    flags = if m.left_handed { flags | 2 } else { flags & !2 };
    e.data.set(living::data::MOB_FLAGS, crate::entity::DataValue::Byte(flags));
    e.glowing_tag = c.get("Glowing").and_then(|v| v.as_bool()).unwrap_or(false);
    // vanilla readAdditionalSaveData marks the effect state dirty; flags follow on the next sync
    let _ = base::SHARED_FLAGS;
}

/// vanilla Mob.dropCustomDeathLoot equipment part (dropPreservedEquipment by chance): items whose
/// drop chance > 1 are always dropped undamaged; others with probability chance (+ looting:
/// agent C) and random damage.
pub fn drop_mob_equipment(m: &Mob, e: &mut EntityBase, ctx: &mut Ctx, killed_by_player: bool) {
    for slot in crate::combat::items::Slot::ALL {
        let chance = m.drop_chances[slot as usize];
        let st = e.liv();
        let item = st.equipment[slot as usize].clone();
        if item.is_empty() {
            continue;
        }
        let always = chance > 1.0;
        let roll = st.random.next_float();
        if !item.is_empty() && (killed_by_player || always) && roll < chance.max(0.0) {
            let mut drop = item.clone();
            if !always && drop.is_damageable_item() {
                let max = drop.max_damage();
                let a = st.random.next_int_bound((max - 3).max(1));
                let b = st.random.next_int_bound((max - 3).max(1) + 1).max(0);
                let dmg = max - a - 1 - b.min(0);
                drop.set("minecraft:damage", Tag::Int(dmg.clamp(0, max)));
            }
            crate::entity::living::hurt::spawn_at_location(ctx, e, drop, 0.0);
            e.liv().equipment[slot as usize] = crate::item::ItemStack::EMPTY;
        }
    }
}
