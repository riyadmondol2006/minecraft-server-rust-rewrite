//! vanilla `Enderman` (`net.minecraft.world.entity.monster.Enderman`): staring aggression
//! (`EndermanLookForPlayerGoal`, `EndermanFreezeWhenLookedAt`), random / towards-target
//! teleports (`LivingEntity.randomTeleport`), projectile dodging, daylight and water
//! teleports, water sensitivity, block carrying (`EndermanTakeBlockGoal` /
//! `EndermanLeaveBlockGoal`) and the carried block's drops, NeutralMob anger.
//!
//! Not simulated: thrown potions (agent C2/A2 projectiles) — the clean-water branch of
//! `hurtServer` is unreachable until they exist; endermites are not simulated (the target goal
//! is registered and never finds one).
//!
//! OWNERSHIP: agent A2.

use mc_data::BlockState;
use mc_nbt::Compound;
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::ai::goal::{Goal, GoalSelector, adjusted_tick_delay, flag};
use crate::entity::ai::goals::{
    FloatGoal, HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal, RandomLookAroundGoal, RandomStrollGoal,
    TargetKind, TargetState,
};
use crate::entity::ai::nav::PathType;
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::sensing::{self, TargetInfo, TargetingConditions};
use crate::entity::ai::{Mob, MobLike, get_target, set_target};
use crate::entity::attributes::{Modifier, Op, attr};
use crate::entity::damage::DamageSource;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::mobs::neutral::{self, Anger, NeutralMob};
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;

/// Enderman synched data (after Mob's flags at 15)
pub mod data {
    pub const CARRY_STATE: u8 = 16;
    pub const CREEPY: u8 = 17;
    pub const STARED_AT: u8 = 18;
}

pub const KEYS: &[&str] = &["carriedBlockState", "anger_end_time", "angry_at", "AngerTime"];

const FILTER_ANGRY_AT: u8 = 1;

pub struct Enderman {
    pub mob: Mob,
    goals: GoalSelector<Enderman>,
    targets: GoalSelector<Enderman>,
    pub last_stare_sound: i32,
    pub target_change_time: i32,
    pub anger: Anger,
}

impl Default for Enderman {
    fn default() -> Self {
        Self::new()
    }
}

pub fn carried(e: &EntityBase) -> Option<BlockState> {
    match e.data.get(data::CARRY_STATE) {
        Some(DataValue::OptBlockState(s)) => *s,
        _ => None,
    }
}

pub fn set_carried(e: &mut EntityBase, s: Option<BlockState>) {
    e.data.set(data::CARRY_STATE, DataValue::OptBlockState(s));
}

/// vanilla calculateViewVector(xRot, yRot)
fn view_vector(x_rot: f32, y_rot: f32) -> Vec3 {
    use crate::physics::{mth_cos, mth_sin};
    let xr = x_rot * 0.017453292;
    let yr = -y_rot * 0.017453292;
    let (yc, ys) = (mth_cos(yr as f64), mth_sin(yr as f64));
    let (xc, xs) = (mth_cos(xr as f64), mth_sin(xr as f64));
    Vec3::new((ys * xc) as f64, (-xs) as f64, (yc * xc) as f64)
}

fn normalize(v: Vec3) -> Vec3 {
    let l = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    if l < 1.0E-5 { Vec3::ZERO } else { Vec3::new(v.x / l, v.y / l, v.z / l) }
}

/// vanilla isBeingStaredBy(player): no gaze disguise on the head and
/// `isLookingAtMe(player, 0.025, true, false, eyeY)`
pub fn is_being_stared_by(e: &EntityBase, ctx: &Ctx, player: usize) -> bool {
    let p = &ctx.players[player];
    let head = crate::combat::equipment::player_item(p, crate::combat::items::Slot::Head);
    if crate::combat::items::has_tag(&head, "minecraft:gaze_disguise_equipment") {
        return false;
    }
    let look = normalize(view_vector(p.x_rot, p.y_rot));
    let peye = p.eye_pos();
    let gaze = e.eye_y();
    let dir = Vec3::new(e.pos.x - p.pos.x, gaze - peye.y, e.pos.z - p.pos.z);
    let dist = (dir.x * dir.x + dir.y * dir.y + dir.z * dir.z).sqrt();
    let n = normalize(dir);
    let dot = look.x * n.x + look.y * n.y + look.z * n.z;
    if dot > 1.0 - 0.025 / dist {
        // player.hasLineOfSight(this, COLLIDER, NONE, gazeHeight)
        let to = Vec3::new(e.pos.x, gaze, e.pos.z);
        let (dx, dy, dz) = (to.x - peye.x, to.y - peye.y, to.z - peye.z);
        if (dx * dx + dy * dy + dz * dz).sqrt() > sensing::MAX_LINE_OF_SIGHT_TEST_RANGE {
            return false;
        }
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(p.pos.y), descending: false, is_player: true };
        return crate::physics::raycast::clip(&*ctx.level, peye, to, crate::physics::raycast::ClipBlock::Collider, &cctx).miss;
    }
    false
}

/// vanilla LivingEntity.randomTeleport(x, y, z, showParticles, invalid-position predicate) with
/// Enderman.canRandomlyTeleportTo (not onto water)
pub fn random_teleport(
    e: &mut EntityBase,
    ctx: &mut Ctx,
    x: f64,
    y: f64,
    z: f64,
    particles: bool,
    invalid: &dyn Fn(BlockState) -> bool,
) -> bool {
    // vanilla WorldBorder.clampVec3ToBound (max - 1.0E-5F)
    let border = ctx.level.border_box();
    let eps = 1.0E-5f32 as f64;
    let cx = x.max(border.min_x).min(border.max_x - eps);
    let cz = z.max(border.min_z).min(border.max_z - eps);
    let mut y = y;
    let mut pos = BlockPos::new(crate::physics::floor(cx), crate::physics::floor(y), crate::physics::floor(cz));
    if !ctx.is_loaded(pos) {
        return false;
    }
    let min_y = ctx.level.dim.min_y;
    while pos.y > min_y {
        pos.y -= 1;
        let state = ctx.block_state(pos);
        if crate::block::tags::state_has(state, "minecraft:entities_can_teleport_to") {
            // vanilla checkPositionAndTeleport
            if invalid(state) {
                return false;
            }
            let [w, h, _] = e.dims();
            let bb = crate::physics::Aabb::for_entity(Vec3::new(cx, y, cz), w, h);
            if !crate::entity::motion::no_collision(e, ctx, &bb) || crate::entity::living::fluid::contains_any_liquid(&*ctx.level, &bb) {
                return false;
            }
            // vanilla findBlocksIn(aabb): containing(min) ..= containing(max)
            let f = crate::physics::floor;
            let mut found_invalid = false;
            'scan: for bx in f(bb.min[0])..=f(bb.max[0]) {
                for by in f(bb.min[1])..=f(bb.max[1]) {
                    for bz in f(bb.min[2])..=f(bb.max[2]) {
                        if invalid(ctx.block_state(BlockPos::new(bx, by, bz))) {
                            found_invalid = true;
                            break 'scan;
                        }
                    }
                }
            }
            // Enderman.canRandomlyTeleportTo: the block below is not water
            let below = BlockPos::new(crate::physics::floor(cx), crate::physics::floor(y) - 1, crate::physics::floor(cz));
            let water_below = crate::fluid::fluid_state(ctx.block_state(below)).is_water();
            if found_invalid || water_below {
                return false;
            }
            // vanilla teleportTo → snapTo (old position = new position)
            let np = Vec3::new(cx, y, cz);
            e.pos = np;
            e.old_pos = np;
            e.needs_sync = true;
            if particles {
                crate::combat::packets::broadcast_entity_event(e, 46);
            }
            return true;
        }
        y -= 1.0;
    }
    false
}

impl Enderman {
    pub fn new() -> Enderman {
        let mut mob = Mob::new(kind("minecraft:enderman"), NavKind::Ground);
        mob.xp_reward = 5;
        mob.malus.set(PathType::Water, -1.0);
        Enderman {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            last_stare_sound: i32::MIN,
            target_change_time: 0,
            anger: Anger::default(),
        }
    }
    pub fn is_creepy(e: &EntityBase) -> bool {
        e.data.bool(data::CREEPY)
    }
    /// vanilla teleport(): a random position within 32 blocks
    pub fn teleport(&mut self, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if !e.is_alive_living() {
            return false;
        }
        let p0 = e.pos;
        let r = &mut e.liv().random;
        let xx = p0.x + (r.next_double() - 0.5) * 64.0;
        let yy = p0.y + (r.next_int_bound(64) - 32) as f64;
        let zz = p0.z + (r.next_double() - 0.5) * 64.0;
        self.teleport_to(e, ctx, xx, yy, zz)
    }
    /// vanilla teleportTowards(entity)
    fn teleport_towards(&mut self, e: &mut EntityBase, ctx: &mut Ctx, t: &TargetInfo) -> bool {
        let dir = normalize(Vec3::new(e.pos.x - t.pos.x, e.pos.y + e.dims()[1] as f64 * 0.5 - t.eye_y, e.pos.z - t.pos.z));
        let p0 = e.pos;
        let r = &mut e.liv().random;
        let xx = p0.x + (r.next_double() - 0.5) * 8.0 - dir.x * 16.0;
        let yy = p0.y + (r.next_int_bound(16) - 8) as f64 - dir.y * 16.0;
        let zz = p0.z + (r.next_double() - 0.5) * 8.0 - dir.z * 16.0;
        self.teleport_to(e, ctx, xx, yy, zz)
    }
    /// vanilla teleport(x, y, z): particles level event 2018 and the teleport sounds
    pub fn teleport_to(&mut self, e: &mut EntityBase, ctx: &mut Ctx, x: f64, y: f64, z: f64) -> bool {
        if e.vehicle.is_some() {
            return false;
        }
        let old = e.pos;
        let ok = random_teleport(e, ctx, x, y, z, true, &|s| crate::block::tags::state_has(s, "minecraft:enderman_does_not_teleport_to"));
        if ok {
            self.mob.nav.stop();
            if !e.data.bool(crate::entity::data::base::SILENT) {
                let ob = BlockPos::new(crate::physics::floor(old.x), crate::physics::floor(old.y), crate::physics::floor(old.z));
                let nb = e.block_position();
                let packed = (((nb.x - ob.x).clamp(-127, 127) + 127) & 255) << 16
                    | (((nb.y - ob.y).clamp(-127, 127) + 127) & 255) << 8
                    | (((nb.z - ob.z).clamp(-127, 127) + 127) & 255);
                ctx.level_event(None, 2018, ob, packed);
                let src = crate::entity::living::hurt::sound_source(e.kind);
                // vanilla plays at xo/yo/zo, which snapTo has already moved to the new position
                ctx.play_sound(None, e.old_pos, "minecraft:entity.enderman.teleport", src, 1.0, 1.0);
                crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.enderman.teleport", 1.0, 1.0);
            }
        }
        ok
    }
    /// vanilla repeatedlyTryToTeleport (64 attempts)
    fn repeatedly_try_to_teleport(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if e.vehicle.is_none() {
            for _ in 0..64 {
                if self.teleport(e, ctx) {
                    break;
                }
            }
        }
    }
}

impl NeutralMob for Enderman {
    fn anger(&mut self) -> &mut Anger {
        &mut self.anger
    }
    fn anger_ref(&self) -> &Anger {
        &self.anger
    }
    fn start_persistent_anger_timer(&mut self, e: &mut EntityBase, ctx: &Ctx) {
        let t = neutral::sample_uniform(&mut e.liv().random, 400, 780);
        self.anger.set_time_to_remain_angry(ctx, t as i64);
    }
}

impl HurtHooks for Enderman {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some("minecraft:entity.enderman.hurt".into())
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.enderman.death".into())
    }
    fn experience_reward(&mut self, e: &mut EntityBase, _ctx: &mut Ctx) -> i32 {
        crate::entity::ai::base_experience_reward(&self.mob, e)
    }
    /// vanilla Enderman.dropCustomDeathLoot: the carried block's drops (silk-touch diamond axe,
    /// `enderman_loot_drop` enchantment provider)
    fn drop_custom_death_loot(&mut self, e: &mut EntityBase, ctx: &mut Ctx, _src: &DamageSource, killed_by_player: bool) {
        crate::entity::ai::drop_mob_equipment(&self.mob, e, ctx, killed_by_player);
        let Some(state) = carried(e) else { return };
        let Some(mut tool) = crate::item::ItemStack::of("minecraft:diamond_axe", 1) else { return };
        crate::enchant::enchant(&mut tool, "minecraft:silk_touch", 1);
        let Some(table_id) = crate::loot::world::block_loot_table(state) else { return };
        let res = crate::item::resources::get();
        let Some(table) = res.loot.tables.get(&table_id).cloned() else { return };
        let params = crate::loot::LootParams { origin: Some(e.pos), tool: Some(tool), block_state: Some(state), ..Default::default() };
        for s in crate::loot::world::run_table(ctx, &table, &params, 0) {
            crate::entity::living::hurt::spawn_at_location(ctx, e, s, 0.0);
        }
    }
    fn should_drop_loot(&self, _e: &EntityBase, ctx: &Ctx) -> bool {
        ctx.rule_bool("minecraft:mob_drops")
    }
}

impl MobLike for Enderman {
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
        let float = FloatGoal::new(self);
        self.goals.add(0, float);
        self.goals.add(1, Box::new(FreezeWhenLookedAtGoal { target: None }));
        self.goals.add(2, MeleeAttackGoal::new(1.0, false));
        self.goals.add(7, RandomStrollGoal::water_avoiding_p(1.0, 0.0));
        self.goals.add(8, LookAtPlayerGoal::player(8.0));
        self.goals.add(8, RandomLookAroundGoal::new());
        self.goals.add(10, Box::new(LeaveBlockGoal));
        self.goals.add(11, Box::new(TakeBlockGoal));
        self.targets.add(
            1,
            Box::new(LookForPlayerGoal {
                pending: None,
                aggro_time: 0,
                teleport_time: 0,
                base: TargetState::new(false, false),
                target: None,
            }),
        );
        self.targets.add(2, HurtByTargetGoal::new(Vec::new()));
        self.targets.add(3, NearestAttackableTargetGoal::full(TargetKind::Kinds(vec![kind("minecraft:endermite")]), 10, true, false, None));
        self.targets.add(4, neutral::ResetUniversalAngerTargetGoal::new());
    }
    fn target_filter(&self, e: &EntityBase, ctx: &Ctx, filter: u8, t: &TargetInfo) -> bool {
        match filter {
            FILTER_ANGRY_AT => sensing::can_attack(ctx, e, t) && self.anger.is_angry_at(ctx, t),
            _ => true,
        }
    }
    fn ambient_sound(&self, e: &EntityBase) -> Option<String> {
        Some(if Self::is_creepy(e) { "minecraft:entity.enderman.scream" } else { "minecraft:entity.enderman.ambient" }.into())
    }
    fn is_monster(&self) -> bool {
        true
    }
    /// vanilla getWalkTargetValue = 0
    fn walk_weight(&self) -> fn(&Ctx, BlockPos) -> f64 {
        crate::entity::ai::random_pos::zero_weight
    }
    fn is_sensitive_to_water(&self) -> bool {
        true
    }
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let mut anger = std::mem::take(&mut self.anger);
        anger.resolve_loaded(self, e, ctx);
        self.anger = anger;
    }
    /// vanilla Enderman.aiStep before super.aiStep
    fn before_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        e.liv().jumping = false;
        neutral::update_persistent_anger(self, e, ctx, true);
    }
    /// vanilla Enderman.setTarget: attacking speed modifier, creepy flag, target change time
    fn after_set_target(&mut self, e: &mut EntityBase, _ctx: &mut Ctx, target: Option<i32>) {
        let st = e.liv();
        match target {
            None => {
                self.target_change_time = 0;
                e.data.set(data::CREEPY, DataValue::Bool(false));
                e.data.set(data::STARED_AT, DataValue::Bool(false));
                e.liv().attributes.remove_modifier(attr::MOVEMENT_SPEED, "minecraft:attacking");
            }
            Some(_) => {
                let has = st.attributes.get(attr::MOVEMENT_SPEED).is_some_and(|i| i.modifier("minecraft:attacking").is_some());
                if !has {
                    st.attributes
                        .add_transient(attr::MOVEMENT_SPEED, Modifier::new("minecraft:attacking", 0.15000000596046448, Op::AddValue));
                }
                self.target_change_time = e.tick_count;
                e.data.set(data::CREEPY, DataValue::Bool(true));
            }
        }
    }
    /// vanilla customServerAiStep: daylight teleports
    fn custom_server_ai_step(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if sensing::is_bright_outside(ctx) && e.tick_count >= self.target_change_time + 600 {
            let br = sensing::light_level_dependent_magic_value(ctx, e);
            if br > 0.5 && ctx.level.can_see_sky(e.block_position()) && e.liv().random.next_float() * 30.0 < (br - 0.4) * 2.0 {
                set_target(self, e, ctx, None);
                self.teleport(e, ctx);
            }
        }
    }
    /// vanilla Enderman.hurtServer: projectiles make it teleport away instead
    fn hurt_override(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, amount: f32) -> Option<bool> {
        if crate::entity::living::hurt::is_invulnerable_to_base(e, src) || self.invulnerable_to(e, src) {
            return Some(false);
        }
        if src.is(crate::entity::damage::tag::IS_PROJECTILE) && e.vehicle.is_none() {
            self.repeatedly_try_to_teleport(e, ctx);
            return Some(false);
        }
        let result = crate::entity::living::hurt::hurt_server(ctx, e, self, src, amount);
        let living_source = src.causing.as_ref().is_some_and(|c| c.is_living);
        if !living_source && e.liv().random.next_int_bound(10) != 0 {
            self.teleport(e, ctx);
        }
        Some(result)
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::CARRY_STATE, DataValue::OptBlockState(None));
        d.define(data::CREEPY, DataValue::Bool(false));
        d.define(data::STARED_AT, DataValue::Bool(false));
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        match carried(e) {
            Some(s) => {
                out.insert("carriedBlockState".into(), crate::entity::persist::block_state_tag(s));
            }
            None => {
                out.shift_remove("carriedBlockState");
            }
        }
        self.anger.save(out);
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        let s = c.get("carriedBlockState").and_then(crate::entity::persist::block_state_from_tag).filter(|s| !s.is_air());
        set_carried(e, s);
        self.anger.load(c);
    }
    /// vanilla requiresCustomPersistence: carrying a block
    fn remove_when_far_away(&self, e: &EntityBase, _dist_sqr: f64) -> bool {
        carried(e).is_none()
    }
}

crate::impl_mob_logic!(Enderman);

// ---- goals ------------------------------------------------------------------------------------

/// vanilla EndermanFreezeWhenLookedAt
struct FreezeWhenLookedAtGoal {
    target: Option<i32>,
}

impl Goal<Enderman> for FreezeWhenLookedAtGoal {
    fn flags(&self) -> u8 {
        flag::JUMP | flag::MOVE
    }
    fn can_use(&mut self, m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        self.target = get_target(&m.mob, ctx);
        let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) else { return false };
        let Some(i) = t.player else { return false };
        let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
        if dx * dx + dy * dy + dz * dz > 256.0 {
            return false;
        }
        is_being_stared_by(e, ctx, i)
    }
    fn start(&mut self, m: &mut Enderman, _e: &mut EntityBase, _ctx: &mut Ctx) {
        m.mob.nav.stop();
    }
    fn tick(&mut self, m: &mut Enderman, _e: &mut EntityBase, ctx: &mut Ctx) {
        if let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) {
            m.mob.look_at(Vec3::new(t.pos.x, t.eye_y, t.pos.z));
        }
    }
    fn name(&self) -> &'static str {
        "enderman_freeze_when_looked_at"
    }
}

/// vanilla EndermanLookForPlayerGoal (a NearestAttackableTargetGoal<Player> with its own
/// start / continue logic; the random interval of its constructor is never used)
struct LookForPlayerGoal {
    pending: Option<usize>,
    aggro_time: i32,
    teleport_time: i32,
    base: TargetState,
    /// NearestAttackableTargetGoal.target (network id)
    target: Option<i32>,
}

/// vanilla isAngerInducing: stared at or angry at, and not an indirect passenger
fn anger_inducing(m: &Enderman, e: &EntityBase, ctx: &Ctx, player: usize) -> bool {
    let t = sensing::info_player(ctx, player);
    (is_being_stared_by(e, ctx, player) || (sensing::can_attack(ctx, e, &t) && m.anger.is_angry_at(ctx, &t)))
        && !crate::entity::riding::has_indirect_passenger(ctx, e, t.id)
}

impl Goal<Enderman> for LookForPlayerGoal {
    fn flags(&self) -> u8 {
        flag::TARGET
    }
    fn can_use(&mut self, m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        // getNearestPlayer(forCombat().range(follow).selector(isAngerInducing), enderman)
        let fr = crate::entity::living::hurt::attribute(e, attr::FOLLOW_RANGE);
        let cond = TargetingConditions::for_combat().range(fr);
        let mut s = std::mem::take(&mut m.mob.sensing);
        let mut best: Option<(usize, f64)> = None;
        for i in ctx.level_players().collect::<Vec<_>>() {
            let t = sensing::info_player(ctx, i);
            if !anger_inducing(m, e, ctx, i) || !cond.test(ctx, Some((e, Some(&mut s))), &t, None) {
                continue;
            }
            let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
            let d = dx * dx + dy * dy + dz * dz;
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        m.mob.sensing = s;
        self.pending = best.map(|(i, _)| i);
        self.pending.is_some()
    }
    fn start(&mut self, _m: &mut Enderman, e: &mut EntityBase, _ctx: &mut Ctx) {
        self.aggro_time = adjusted_tick_delay(false, 5);
        self.teleport_time = 0;
        e.data.set(data::STARED_AT, DataValue::Bool(true));
    }
    fn stop(&mut self, m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) {
        self.pending = None;
        self.base.stop(m, e, ctx);
    }
    fn can_continue_to_use(&mut self, m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if let Some(p) = self.pending {
            if p >= ctx.players.len() || !anger_inducing(m, e, ctx, p) {
                return false;
            }
            let t = sensing::info_player(ctx, p);
            crate::entity::ai::control::mob_look_at(e, t.pos, t.eye_y, 10.0, 10.0);
            return true;
        }
        if let Some(t) = self.target.and_then(|id| sensing::info(ctx, id)) {
            if crate::entity::riding::has_indirect_passenger(ctx, e, t.id) {
                return false;
            }
            let cond = TargetingConditions::for_combat().ignore_line_of_sight();
            if cond.test(ctx, Some((e, None)), &t, None) {
                return true;
            }
        }
        self.base.can_continue(m, e, ctx)
    }
    fn tick(&mut self, m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) {
        if get_target(&m.mob, ctx).is_none() {
            self.target = None;
        }
        if let Some(p) = self.pending {
            self.aggro_time -= 1;
            if self.aggro_time <= 0 {
                self.target = (p < ctx.players.len()).then(|| ctx.players[p].entity_id);
                self.pending = None;
                // NearestAttackableTargetGoal.start: setTarget + TargetGoal.start
                set_target(m, e, ctx, self.target);
                self.base.start();
            }
            return;
        }
        if let Some(t) = self.target.and_then(|id| sensing::info(ctx, id))
            && e.vehicle.is_none()
        {
            let (dx, dy, dz) = (t.pos.x - e.pos.x, t.pos.y - e.pos.y, t.pos.z - e.pos.z);
            let d = dx * dx + dy * dy + dz * dz;
            if t.player.is_some_and(|i| is_being_stared_by(e, ctx, i)) {
                if d < 16.0 {
                    m.teleport(e, ctx);
                }
                self.teleport_time = 0;
            } else if d > 256.0 {
                let tt = self.teleport_time;
                self.teleport_time += 1;
                if tt >= adjusted_tick_delay(false, 30) && m.teleport_towards(e, ctx, &t) {
                    self.teleport_time = 0;
                }
            }
        }
    }
    fn name(&self) -> &'static str {
        "enderman_look_for_player"
    }
}

/// vanilla EndermanLeaveBlockGoal
struct LeaveBlockGoal;

impl Goal<Enderman> for LeaveBlockGoal {
    fn can_use(&mut self, _m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        // reducedTickDelay(LevelEvent.PARTICLES_SHOOT_SMOKE = 2000)
        carried(e).is_some()
            && ctx.rule_bool("minecraft:mob_griefing")
            && e.liv().random.next_int_bound(crate::entity::ai::goal::reduced_tick_delay(2000)) == 0
    }
    fn tick(&mut self, _m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) {
        let p0 = e.pos;
        let r = &mut e.liv().random;
        let xt = crate::physics::floor(p0.x - 1.0 + r.next_double() * 2.0);
        let yt = crate::physics::floor(p0.y + r.next_double() * 2.0);
        let zt = crate::physics::floor(p0.z - 1.0 + r.next_double() * 2.0);
        let pos = BlockPos::new(xt, yt, zt);
        let target = ctx.block_state(pos);
        let below = BlockPos::new(xt, yt - 1, zt);
        let below_state = ctx.block_state(below);
        let Some(carried_state) = carried(e) else { return };
        let placed = crate::block::commands::update_from_neighbour_shapes(ctx, carried_state, pos);
        // canPlaceBlock
        let full = crate::block::collision_shape(below_state, below, &Default::default()).is_full_block;
        let bb =
            crate::physics::Aabb::new(pos.x as f64, pos.y as f64, pos.z as f64, pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0);
        let mut entity_inside = false;
        let me = e.id;
        ctx.level.entities.query(&bb, |_, x| {
            if x.base.id != me && x.base.bb().intersects(&bb) {
                entity_inside = true;
            }
            !entity_inside
        });
        let player_inside = ctx.level_players().any(|i| ctx.players[i].bounding_box().intersects(&bb));
        if target.is_air()
            && !below_state.is_air()
            && below_state.block().name() != "minecraft:bedrock"
            && full
            && crate::block::registry::behaviour(placed.block()).can_survive(placed, ctx, pos)
            && !entity_inside
            && !player_inside
        {
            ctx.set_block_and_update(pos, placed);
            set_carried(e, None);
        }
    }
    fn name(&self) -> &'static str {
        "enderman_leave_block"
    }
}

/// vanilla EndermanTakeBlockGoal
struct TakeBlockGoal;

impl Goal<Enderman> for TakeBlockGoal {
    fn can_use(&mut self, _m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        carried(e).is_none()
            && ctx.rule_bool("minecraft:mob_griefing")
            && e.liv().random.next_int_bound(crate::entity::ai::goal::reduced_tick_delay(20)) == 0
    }
    fn tick(&mut self, _m: &mut Enderman, e: &mut EntityBase, ctx: &mut Ctx) {
        let p0 = e.pos;
        let r = &mut e.liv().random;
        let xt = crate::physics::floor(p0.x - 2.0 + r.next_double() * 4.0);
        let yt = crate::physics::floor(p0.y + r.next_double() * 3.0);
        let zt = crate::physics::floor(p0.z - 2.0 + r.next_double() * 4.0);
        let pos = BlockPos::new(xt, yt, zt);
        let state = ctx.block_state(pos);
        let bp = e.block_position();
        let from = Vec3::new(bp.x as f64 + 0.5, yt as f64 + 0.5, bp.z as f64 + 0.5);
        let to = Vec3::new(xt as f64 + 0.5, yt as f64 + 0.5, zt as f64 + 0.5);
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
        let hit = crate::physics::raycast::clip(&*ctx.level, from, to, crate::physics::raycast::ClipBlock::Outline, &cctx);
        // vanilla compares the hit result's block position (a miss reports the end block)
        let reachable = hit.pos == pos;
        if crate::block::tags::state_has(state, "minecraft:enderman_holdable") && reachable {
            ctx.remove_block(pos, false);
            set_carried(e, Some(state.block().default_state()));
        }
    }
    fn name(&self) -> &'static str {
        "enderman_take_block"
    }
}
