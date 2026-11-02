//! vanilla `IronGolem` (`net.minecraft.world.entity.animal.golem`) with its goals:
//! `MoveTowardsTargetGoal`, `MoveBackToVillageGoal`, `GolemRandomStrollInVillageGoal`,
//! `OfferFlowerGoal`, `DefendVillageTargetGoal`, plus the NeutralMob anger
//! (`crate::entity::mobs::neutral`).
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::InteractionResult;
use crate::entity::ai::goal::{Goal, GoalSelector, flag, reduced_tick_delay};
use crate::entity::ai::goals::{
    HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal, RandomLookAroundGoal, TargetKind, TargetState,
};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::sensing::{self, TargetInfo, TargetingConditions};
use crate::entity::ai::{Mob, MobLike, random_pos, set_target};
use crate::entity::attributes::attr;
use crate::entity::damage::DamageSource;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::neutral::{self, Anger, NeutralMob};
use crate::entity::poi;
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;

/// IronGolem synched data (after Mob's flags at 15)
pub mod data {
    pub const FLAGS: u8 = 16;
}

pub const KEYS: &[&str] = &["PlayerCreated", "anger_end_time", "angry_at", "AngerTime"];

/// vanilla OfferFlowerGoal.OFFER_TICKS
pub const OFFER_TICKS: i32 = 400;
/// `target_filter` id of the `isAngryAt` player selector
const FILTER_ANGRY_AT: u8 = 1;

/// vanilla isPlayerCreated (flag bit 0)
pub fn is_player_created(e: &EntityBase) -> bool {
    e.data.byte(data::FLAGS) & 1 != 0
}

pub fn set_player_created(e: &mut EntityBase, v: bool) {
    let cur = e.data.byte(data::FLAGS);
    e.data.set(data::FLAGS, DataValue::Byte(if v { cur | 1 } else { cur & !1 }));
}

/// vanilla `Crackiness.GOLEM.byFraction(health / maxHealth)` (0 none … 3 high)
pub fn crackiness(e: &EntityBase) -> u8 {
    let Some(st) = e.living.as_deref() else { return 0 };
    let f = e.health() / st.max_health();
    if f < 0.25 {
        3
    } else if f < 0.5 {
        2
    } else if f < 0.75 {
        1
    } else {
        0
    }
}

pub struct IronGolem {
    pub mob: Mob,
    goals: GoalSelector<IronGolem>,
    targets: GoalSelector<IronGolem>,
    pub attack_animation_tick: i32,
    pub offer_flower_tick: i32,
    pub anger: Anger,
    crack_before: Option<u8>,
}

impl Default for IronGolem {
    fn default() -> Self {
        Self::new()
    }
}

impl IronGolem {
    pub fn new() -> IronGolem {
        let mut mob = Mob::new(kind("minecraft:iron_golem"), NavKind::Ground);
        // vanilla AbstractGolem.getAmbientSoundInterval
        mob.ambient_sound_interval = 120;
        IronGolem {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            attack_animation_tick: 0,
            offer_flower_tick: 0,
            anger: Anger::default(),
            crack_before: None,
        }
    }
    /// vanilla offerFlower(offer): entity events 11 / 34
    pub fn offer_flower(&mut self, e: &EntityBase, offer: bool) {
        if offer {
            self.offer_flower_tick = OFFER_TICKS;
            crate::combat::packets::broadcast_entity_event(e, 11);
        } else {
            self.offer_flower_tick = 0;
            crate::combat::packets::broadcast_entity_event(e, 34);
        }
    }
}

impl NeutralMob for IronGolem {
    fn anger(&mut self) -> &mut Anger {
        &mut self.anger
    }
    fn anger_ref(&self) -> &Anger {
        &self.anger
    }
    /// vanilla PERSISTENT_ANGER_TIME = TimeUtil.rangeOfSeconds(20, 39)
    fn start_persistent_anger_timer(&mut self, e: &mut EntityBase, ctx: &Ctx) {
        let t = neutral::sample_uniform(&mut e.liv().random, 400, 780);
        self.anger.set_time_to_remain_angry(ctx, t as i64);
    }
}

impl HurtHooks for IronGolem {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some("minecraft:entity.iron_golem.hurt".into())
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.iron_golem.death".into())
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
    fn before_actually_hurt(&mut self, e: &mut EntityBase, _ctx: &mut Ctx, _src: &DamageSource, _amount: f32) {
        if self.crack_before.is_none() {
            self.crack_before = Some(crackiness(e));
        }
    }
    /// vanilla IronGolem.hurtServer: the damage sound when the crackiness level changed
    fn after_hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, _amount: f32) {
        if let Some(before) = self.crack_before.take()
            && crackiness(e) != before
        {
            crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.iron_golem.damage", 1.0, 1.0);
        }
    }
}

impl MobLike for IronGolem {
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
        self.goals.add(1, MeleeAttackGoal::new(1.0, true));
        self.goals.add(2, Box::new(MoveTowardsTargetGoal { speed: 0.9, within: 32.0, target: None, wanted: Vec3::ZERO }));
        self.goals.add(2, VillageStrollGoal::move_back(0.6));
        self.goals.add(4, VillageStrollGoal::in_village(0.6));
        self.goals.add(5, Box::new(OfferFlowerGoal { entity: None, tick: 0 }));
        self.goals.add(7, LookAtPlayerGoal::player(6.0));
        self.goals.add(8, RandomLookAroundGoal::new());
        self.targets.add(1, Box::new(DefendVillageTargetGoal { potential_target: None, base: TargetState::new(false, true) }));
        self.targets.add(2, HurtByTargetGoal::new(Vec::new()));
        self.targets.add(3, NearestAttackableTargetGoal::full(TargetKind::Player, 10, true, false, None).with_mob_filter(FILTER_ANGRY_AT));
        self.targets.add(3, NearestAttackableTargetGoal::full(TargetKind::Mobs, 5, false, false, Some(enemy_not_creeper)));
        self.targets.add(4, neutral::ResetUniversalAngerTargetGoal::new());
    }
    fn target_filter(&self, e: &EntityBase, ctx: &Ctx, filter: u8, t: &TargetInfo) -> bool {
        match filter {
            // vanilla NeutralMob.isAngryAt (canAttack first)
            FILTER_ANGRY_AT => sensing::can_attack(ctx, e, t) && self.anger.is_angry_at(ctx, t),
            _ => true,
        }
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        None
    }
    fn remove_when_far_away(&self, _e: &EntityBase, _d: f64) -> bool {
        false
    }
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let mut anger = std::mem::take(&mut self.anger);
        anger.resolve_loaded(self, e, ctx);
        self.anger = anger;
    }
    /// vanilla IronGolem.aiStep after super.aiStep
    fn after_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.attack_animation_tick > 0 {
            self.attack_animation_tick -= 1;
        }
        if self.offer_flower_tick > 0 {
            self.offer_flower_tick -= 1;
        }
        neutral::update_persistent_anger(self, e, ctx, true);
    }
    /// vanilla IronGolem.doPush: enemies (not creepers) become the target 1 time in 20
    fn on_push(&mut self, e: &mut EntityBase, ctx: &mut Ctx, other: i32, other_kind: mc_data::EntityKind) {
        if crate::entity::mobs::is_enemy(other_kind) && other_kind != kind("minecraft:creeper") && e.liv().random.next_int_bound(20) == 0 {
            // vanilla setTarget (no validity filter on set)
            if self.mob.target != Some(other) {
                set_target(self, e, ctx, Some(other));
            }
        }
    }
    /// vanilla IronGolem.doHurtTarget
    fn do_hurt_target(&mut self, e: &mut EntityBase, ctx: &mut Ctx, target: crate::combat::Target) -> bool {
        self.attack_animation_tick = 10;
        crate::combat::packets::broadcast_entity_event(e, 4);
        let attack = crate::entity::living::hurt::attribute(e, attr::ATTACK_DAMAGE) as f32;
        let damage = if (attack as i32) > 0 { attack / 2.0 + e.liv().random.next_int_bound(attack as i32) as f32 } else { attack };
        let src = DamageSource::by("minecraft:mob_attack", crate::combat::actor_of_entity(e));
        let hurt = crate::combat::hurt(ctx, target, &src, damage);
        if hurt {
            match target {
                crate::combat::Target::Player(j) => {
                    let p = &mut ctx.players[j];
                    let res = p.combat.living.attributes.value(attr::KNOCKBACK_RESISTANCE);
                    p.combat.delta.y += 0.4000000059604645 * (1.0 - res).max(0.0);
                    p.combat.sync_velocity = true;
                }
                crate::combat::Target::Entity(h) => {
                    if let Some(x) = ctx.level.entities.get_mut(h) {
                        let res = x.base.living.as_deref().map(|l| l.attributes.value(attr::KNOCKBACK_RESISTANCE)).unwrap_or(0.0);
                        x.base.delta.y += 0.4000000059604645 * (1.0 - res).max(0.0);
                    }
                }
            }
            let weapon = e.liv().main_hand().clone();
            crate::combat::enchant::post_attack_effects(&weapon);
        }
        crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.iron_golem.attack", 1.0, 1.0);
        hurt
    }
    /// vanilla IronGolem.mobInteract: iron ingots heal 25
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
        let stack = ctx.players[player].item_in_hand(main_hand).clone();
        if !stack.is("minecraft:iron_ingot") {
            return InteractionResult::Pass;
        }
        let before = e.health();
        crate::entity::living::tick::heal(e, 25.0);
        if e.health() == before {
            return InteractionResult::Pass;
        }
        let r = &mut e.liv().random;
        let pitch = 1.0 + (r.next_float() - r.next_float()) * 0.2;
        crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.iron_golem.repair", 1.0, pitch);
        crate::combat::items::use_player_item(ctx, player, main_hand);
        InteractionResult::Success
    }
    fn spawn_obstruction(&self, e: &EntityBase, ctx: &Ctx, _bb: &crate::physics::Aabb) -> bool {
        check_spawn_obstruction(e, ctx)
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::FLAGS, DataValue::Byte(0));
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("PlayerCreated".into(), Tag::Byte(is_player_created(e) as i8));
        self.anger.save(out);
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        set_player_created(e, c.get("PlayerCreated").and_then(|v| v.as_bool()).unwrap_or(false));
        self.anger.load(c);
    }
}

/// vanilla `(target instanceof Enemy) && !(target instanceof Creeper)`
fn enemy_not_creeper(t: &TargetInfo, _ctx: &Ctx) -> bool {
    crate::entity::mobs::is_enemy(t.kind) && t.kind != kind("minecraft:creeper")
}

/// vanilla NaturalSpawner.isValidEmptySpawnBlock with an explicit fluid (`None` = EMPTY)
fn valid_empty_spawn_block(ctx: &Ctx, pos: BlockPos, state: mc_data::BlockState, check_fluid: bool, k: mc_data::EntityKind) -> bool {
    let full = crate::block::collision_shape(state, pos, &Default::default()).is_full_block;
    let fluid_empty = !check_fluid || crate::fluid::fluid_state(state).is_empty();
    !(full
        || crate::entity::spawn::is_signal_source(state)
        || !fluid_empty
        || ctx.block_in_tag("minecraft:prevent_mob_spawning_inside", state.block())
        || crate::entity::spawn::is_block_dangerous(ctx, k, state))
}

/// vanilla IronGolem.checkSpawnObstruction (villager-summoned golems)
pub fn check_spawn_obstruction(e: &EntityBase, ctx: &Ctx) -> bool {
    let pos = e.block_position();
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    let bs = ctx.block_state(below);
    // vanilla entityCanStandOn: Block.isFaceFull(collision shape for the entity, UP)
    let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
    if !crate::block::shapes::is_face_full(&crate::block::collision_shape(bs, below, &cctx), mc_protocol::types::Direction::Up) {
        return false;
    }
    for i in 1..3 {
        let p = BlockPos::new(pos.x, pos.y + i, pos.z);
        if !valid_empty_spawn_block(ctx, p, ctx.block_state(p), true, e.kind) {
            return false;
        }
    }
    valid_empty_spawn_block(ctx, pos, ctx.block_state(pos), false, e.kind) && crate::entity::spawn::is_unobstructed(ctx, &e.bb(), e.id)
}

crate::impl_mob_logic!(IronGolem);

// ---- goals ------------------------------------------------------------------------------------

/// vanilla MoveTowardsTargetGoal
struct MoveTowardsTargetGoal {
    speed: f64,
    within: f32,
    target: Option<i32>,
    wanted: Vec3,
}

impl Goal<IronGolem> for MoveTowardsTargetGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.target = crate::entity::ai::get_target(&m.mob, ctx);
        let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) else { return false };
        let w = (self.within * self.within) as f64;
        if dist_sqr(t.pos, e.pos) > w {
            return false;
        }
        let weight = m.walk_weight();
        let Some(p) = random_pos::default_pos_towards(e, &m.mob, ctx, 16, 7, t.pos, 1.5707963705062866, &weight) else { return false };
        self.wanted = p;
        true
    }
    fn can_continue_to_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) else { return false };
        !m.mob.nav.is_done() && t.alive && dist_sqr(t.pos, e.pos) < (self.within * self.within) as f64
    }
    fn stop(&mut self, _m: &mut IronGolem, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.target = None;
    }
    fn start(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) {
        let w = self.wanted;
        let mob = &mut m.mob;
        mob.nav.move_to_pos(e, ctx, &mob.malus, w.x, w.y, w.z, 1, self.speed);
    }
    fn name(&self) -> &'static str {
        "move_towards_target"
    }
}

fn dist_sqr(a: Vec3, b: Vec3) -> f64 {
    let (x, y, z) = (a.x - b.x, a.y - b.y, a.z - b.z);
    x * x + y * y + z * z
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StrollKind {
    /// vanilla MoveBackToVillageGoal (interval 10, no `checkNoActionTime`)
    MoveBack,
    /// vanilla GolemRandomStrollInVillageGoal (interval 240)
    InVillage,
}

/// vanilla RandomStrollGoal subclasses with village-aware positions.
struct VillageStrollGoal {
    kind: StrollKind,
    speed: f64,
    interval: i32,
    wanted: Vec3,
}

impl VillageStrollGoal {
    fn move_back(speed: f64) -> Box<Self> {
        Box::new(VillageStrollGoal { kind: StrollKind::MoveBack, speed, interval: 10, wanted: Vec3::ZERO })
    }
    fn in_village(speed: f64) -> Box<Self> {
        Box::new(VillageStrollGoal { kind: StrollKind::InVillage, speed, interval: 240, wanted: Vec3::ZERO })
    }
    fn position(&self, m: &IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> Option<Vec3> {
        let w = m.walk_weight();
        match self.kind {
            StrollKind::MoveBack => {
                let bp = e.block_position();
                let sec = (bp.x >> 4, bp.y >> 4, bp.z >> 4);
                let best = crate::entity::ai::brain::behaviors::section_closest_to_village(ctx, sec, 2);
                if best == sec {
                    return None;
                }
                let c = Vec3::new(((best.0 << 4) + 8) as f64 + 0.5, ((best.1 << 4) + 8) as f64, ((best.2 << 4) + 8) as f64 + 0.5);
                random_pos::default_pos_towards(e, &m.mob, ctx, 10, 7, c, 1.5707963705062866, &w)
            }
            StrollKind::InVillage => {
                let anywhere = |e: &mut EntityBase, ctx: &Ctx| random_pos::land_pos(e, &m.mob, ctx, 10, 7, &w);
                if ctx.level.random.next_float() < 0.3 {
                    return anywhere(e, ctx);
                }
                let target = if ctx.level.random.next_float() < 0.7 {
                    self.towards_villager_who_wants_golem(m, e, ctx).or_else(|| self.towards_poi(m, e, ctx))
                } else {
                    self.towards_poi(m, e, ctx).or_else(|| self.towards_villager_who_wants_golem(m, e, ctx))
                };
                target.or_else(|| anywhere(e, ctx))
            }
        }
    }
    fn towards_villager_who_wants_golem(&self, m: &IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> Option<Vec3> {
        let area = e.bb().inflate(32.0, 32.0, 32.0);
        let vk = kind("minecraft:villager");
        let gt = ctx.game_time();
        let mut list: Vec<Vec3> = Vec::new();
        ctx.level.entities.query(&area, |_, x| {
            if x.base.kind == vk
                && x.base.bb().intersects(&area)
                && let Some(v) = x.logic_as::<crate::entity::mobs::villager::Villager>()
                && v.wants_to_spawn_golem(gt)
            {
                list.push(x.base.pos);
            }
            list.len() < 4096
        });
        if list.is_empty() {
            return None;
        }
        let i = ctx.level.random.next_int_bound(list.len() as i32) as usize;
        let w = m.walk_weight();
        random_pos::land_pos_towards(e, &m.mob, ctx, 10, 7, list[i], &w)
    }
    fn towards_poi(&self, m: &IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> Option<Vec3> {
        let bp = e.block_position();
        let (sx, sy, sz) = (bp.x >> 4, bp.y >> 4, bp.z >> 4);
        // vanilla SectionPos.cube(of(mob), 2) filtered by sectionsToVillage == 0
        let mut sections = Vec::new();
        for z in sz - 2..=sz + 2 {
            for y in sy - 2..=sy + 2 {
                for x in sx - 2..=sx + 2 {
                    if poi::sections_to_village(ctx, x, y, z) == 0 {
                        sections.push((x, y, z));
                    }
                }
            }
        }
        if sections.is_empty() {
            return None;
        }
        let s = sections[ctx.level.random.next_int_bound(sections.len() as i32) as usize];
        let center = BlockPos::new((s.0 << 4) + 8, (s.1 << 4) + 8, (s.2 << 4) + 8);
        let pois = poi::in_range(ctx, |_| true, center, 8, poi::Occupancy::IsOccupied);
        if pois.is_empty() {
            return None;
        }
        let p = pois[ctx.level.random.next_int_bound(pois.len() as i32) as usize].pos;
        let w = m.walk_weight();
        random_pos::land_pos_towards(e, &m.mob, ctx, 10, 7, Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5), &w)
    }
}

impl Goal<IronGolem> for VillageStrollGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        // vanilla MoveBackToVillageGoal.canUse: only outside villages
        if self.kind == StrollKind::MoveBack && poi::is_village(ctx, e.block_position()) {
            return false;
        }
        // vanilla RandomStrollGoal.canUse (checkNoActionTime = false for both)
        let b = reduced_tick_delay(self.interval);
        if e.liv().random.next_int_bound(b) != 0 {
            return false;
        }
        let Some(p) = self.position(m, e, ctx) else { return false };
        self.wanted = p;
        true
    }
    fn can_continue_to_use(&mut self, m: &mut IronGolem, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        !m.mob.nav.is_done()
    }
    fn start(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) {
        let w = self.wanted;
        let mob = &mut m.mob;
        mob.nav.move_to_pos(e, ctx, &mob.malus, w.x, w.y, w.z, 1, self.speed);
    }
    fn stop(&mut self, m: &mut IronGolem, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.mob.nav.stop();
    }
    fn name(&self) -> &'static str {
        match self.kind {
            StrollKind::MoveBack => "move_back_to_village",
            StrollKind::InVillage => "golem_random_stroll_in_village",
        }
    }
}

/// vanilla OfferFlowerGoal
struct OfferFlowerGoal {
    entity: Option<i32>,
    tick: i32,
}

fn golem_gift_box(e: &EntityBase) -> crate::physics::Aabb {
    e.bb().inflate(6.0, 2.0, 6.0)
}

impl Goal<IronGolem> for OfferFlowerGoal {
    fn flags(&self) -> u8 {
        flag::MOVE | flag::LOOK
    }
    fn can_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !sensing::is_bright_outside(ctx) || e.liv().random.next_int_bound(8000) != 0 {
            return false;
        }
        let area = golem_gift_box(e);
        let list: Vec<TargetInfo> = sensing::living_in(ctx, &area, e.id)
            .into_iter()
            .filter(|t| crate::entity::living::entity_has_tag(t.kind, "minecraft:candidate_for_iron_golem_gift"))
            .collect();
        let cond = TargetingConditions::for_non_combat().range(6.0);
        let mut s = std::mem::take(&mut m.mob.sensing);
        let found = sensing::nearest_of(ctx, e, &mut s, &list, &cond, e.pos, None);
        m.mob.sensing = s;
        self.entity = found.map(|t| t.id);
        self.entity.is_some()
    }
    fn can_continue_to_use(&mut self, _m: &mut IronGolem, _e: &mut EntityBase, _ctx: &mut Ctx) -> bool {
        self.tick > 0
    }
    fn start(&mut self, m: &mut IronGolem, e: &mut EntityBase, _ctx: &mut Ctx) {
        self.tick = reduced_tick_delay(OFFER_TICKS);
        m.offer_flower(e, true);
    }
    fn stop(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) {
        m.offer_flower(e, false);
        if self.tick == 0
            && let Some(id) = self.entity
            && let Some(h) = ctx.level.entities.handle_of_id(id)
        {
            let area = golem_gift_box(e);
            if let Some(x) = ctx.level.entities.get_mut(h)
                && crate::entity::living::entity_has_tag(x.base.kind, "minecraft:accepts_iron_golem_gift")
                && x.base.bb().intersects(&area)
                && x.base.living.is_some()
                && x.logic.mob().is_some()
            {
                // vanilla CopperGolem.EQUIPMENT_SLOT_ANTENNA = SADDLE
                let slot = crate::combat::items::Slot::Saddle as usize;
                if x.base.liv().equipment[slot].is_empty()
                    && let Some(poppy) = crate::item::ItemStack::of("minecraft:poppy", 1)
                {
                    x.base.liv().equipment[slot] = poppy;
                    if let Some(mob) = x.logic.mob_mut() {
                        mob.drop_chances[slot] = 2.0;
                    }
                }
            }
        }
        self.entity = None;
    }
    fn tick(&mut self, m: &mut IronGolem, _e: &mut EntityBase, ctx: &mut Ctx) {
        if let Some(t) = self.entity.and_then(|id| sensing::info(ctx, id)) {
            // vanilla setLookAt(entity, 30, 30): the target's eye height
            m.mob.look.set_look_at(Vec3::new(t.pos.x, t.eye_y, t.pos.z), 30.0, 30.0);
        }
        self.tick -= 1;
    }
    fn name(&self) -> &'static str {
        "offer_flower"
    }
}

/// vanilla DefendVillageTargetGoal (mustSee false, mustReach true)
struct DefendVillageTargetGoal {
    /// vanilla never clears `potentialTarget`
    potential_target: Option<i32>,
    base: TargetState,
}

impl Goal<IronGolem> for DefendVillageTargetGoal {
    fn flags(&self) -> u8 {
        flag::TARGET
    }
    fn can_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        let grow = e.bb().inflate(10.0, 8.0, 10.0);
        let cond = TargetingConditions::for_combat().range(64.0);
        let vk = kind("minecraft:villager");
        let mut s = std::mem::take(&mut m.mob.sensing);
        let villagers: Vec<TargetInfo> = sensing::living_in(ctx, &grow, e.id)
            .into_iter()
            .filter(|t| t.kind == vk)
            .filter(|t| cond.test(ctx, Some((e, Some(&mut s))), t, None))
            .collect();
        let players: Vec<(i32, uuid::Uuid)> = ctx
            .level_players()
            .filter_map(|i| {
                let t = sensing::info_player(ctx, i);
                (t.bb.intersects(&grow) && cond.test(ctx, Some((e, Some(&mut s))), &t, None)).then(|| (t.id, ctx.players[i].profile.id))
            })
            .collect();
        m.mob.sensing = s;
        for v in &villagers {
            for (pid, pu) in &players {
                let rep = crate::entity::ai::brain::read_other::<crate::entity::mobs::villager::Villager, _>(ctx, v.id, |vv, _| {
                    vv.gossips.reputation(*pu, |_| true)
                })
                .unwrap_or(0);
                if rep <= -100 {
                    self.potential_target = Some(*pid);
                }
            }
        }
        let Some(t) = self.potential_target.and_then(|id| sensing::info(ctx, id)) else { return false };
        !(t.is_player() && (t.spectator || t.creative))
    }
    fn can_continue_to_use(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.base.can_continue(m, e, ctx)
    }
    fn start(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) {
        set_target(m, e, ctx, self.potential_target);
        self.base.start();
    }
    fn stop(&mut self, m: &mut IronGolem, e: &mut EntityBase, ctx: &mut Ctx) {
        self.base.stop(m, e, ctx);
    }
    fn name(&self) -> &'static str {
        "defend_village_target"
    }
}
