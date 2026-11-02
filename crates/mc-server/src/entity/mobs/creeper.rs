//! vanilla `Creeper` (`net.minecraft.world.entity.monster.Creeper`) and `SwellGoal`.
//!
//! The fuse, ignition (flint and steel / fire charge: `#minecraft:creeper_igniters`), the powered
//! flag (NBT / summon only: lightning is not simulated), fall-damage swell, the vanilla goal set
//! and the explosion (`combat::explosion`, MOB interaction: mob griefing + drop decay rules).
//!
//! Not simulated (explicit, logged): the lingering potion cloud of a creeper with effects
//! (AreaEffectCloud), charged-creeper head drops (`killedEntity` → `entities/charged_creeper`),
//! `onMobRemoved` effects (oozing / weaving / wind charged). The cat / ocelot avoidance goals are
//! registered but those mobs are not simulated yet, so they never trigger.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_nbt::{Compound, Tag};

use crate::block::InteractionResult;
use crate::entity::ai::goal::{Goal, GoalSelector, flag};
use crate::entity::ai::goals::{
    AvoidEntityGoal, FloatGoal, HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal, RandomLookAroundGoal,
    RandomStrollGoal, TargetKind, target_info,
};
use crate::entity::ai::nav::navigation::NavKind;
use crate::entity::ai::{Mob, MobLike, random_pos};
use crate::entity::damage::DamageSource;
use crate::entity::living::hurt::HurtHooks;
use crate::entity::types::kind;
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;

/// Creeper synched data (after Mob's flags at 15)
pub mod data {
    pub const SWELL_DIR: u8 = 16;
    pub const POWERED: u8 = 17;
    pub const IGNITED: u8 = 18;
}

pub const KEYS: &[&str] = &["powered", "Fuse", "ExplosionRadius", "ignited"];

pub struct Creeper {
    pub mob: Mob,
    goals: GoalSelector<Creeper>,
    targets: GoalSelector<Creeper>,
    pub old_swell: i32,
    pub swell: i32,
    pub max_swell: i32,
    pub explosion_radius: i32,
}

impl Default for Creeper {
    fn default() -> Self {
        Self::new()
    }
}

impl Creeper {
    pub fn new() -> Creeper {
        let mut mob = Mob::new(kind("minecraft:creeper"), NavKind::Ground);
        mob.xp_reward = 5;
        mob.nav.max_fall_rule = Some(creeper_max_fall_distance);
        Creeper {
            mob,
            goals: GoalSelector::default(),
            targets: GoalSelector::default(),
            old_swell: 0,
            swell: 0,
            max_swell: 30,
            explosion_radius: 3,
        }
    }
    pub fn swell_dir(e: &EntityBase) -> i32 {
        e.data.int(data::SWELL_DIR)
    }
    pub fn set_swell_dir(e: &mut EntityBase, dir: i32) {
        e.data.set(data::SWELL_DIR, DataValue::Int(dir));
    }
    pub fn is_powered(e: &EntityBase) -> bool {
        e.data.bool(data::POWERED)
    }
    pub fn is_ignited(e: &EntityBase) -> bool {
        e.data.bool(data::IGNITED)
    }
    /// vanilla ignite
    pub fn ignite(e: &mut EntityBase) {
        e.data.set(data::IGNITED, DataValue::Bool(true));
    }
    /// vanilla Creeper.explodeCreeper
    fn explode_creeper(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let multiplier = if Self::is_powered(e) { 2.0f32 } else { 1.0 };
        e.liv().dead = true;
        let src = crate::combat::explosion::living_source(e);
        let radius = self.explosion_radius as f32 * multiplier;
        crate::combat::explosion::explode(ctx, Some(src), e.pos, radius, false, crate::combat::explosion::Interaction::Mob);
        // spawnLingeringCloud + triggerOnDeathMobEffects
        let st = e.liv();
        if !st.effects.is_empty() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!("unimplemented: the lingering effect cloud of an exploding creeper (AreaEffectCloud is not simulated)")
            });
            st.effects.list.clear();
            st.effects.dirty = true;
        }
        e.discard();
    }
}

/// vanilla Creeper.getMaxFallDistance: with a target, `getComfortableFallDistance(health - 1)`
fn creeper_max_fall_distance(e: &EntityBase, _ctx: &Ctx, has_target: bool) -> i32 {
    let allowed = if has_target { e.health() - 1.0 } else { 0.0 };
    crate::physics::floor((allowed + 3.0) as f64)
}

impl HurtHooks for Creeper {
    fn hurt_sound(&self, _e: &EntityBase, _src: &DamageSource) -> Option<String> {
        Some("minecraft:entity.creeper.hurt".into())
    }
    fn death_sound(&self, _e: &EntityBase) -> Option<String> {
        Some("minecraft:entity.creeper.death".into())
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

impl MobLike for Creeper {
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
        self.goals.add(1, float);
        self.goals.add(2, Box::new(SwellGoal { target: None }));
        self.goals.add(3, AvoidEntityGoal::new(TargetKind::Kinds(vec![kind("minecraft:ocelot")]), 6.0, 1.0, 1.2));
        self.goals.add(3, AvoidEntityGoal::new(TargetKind::Kinds(vec![kind("minecraft:cat")]), 6.0, 1.0, 1.2));
        self.goals.add(4, MeleeAttackGoal::new(1.0, false));
        self.goals.add(5, RandomStrollGoal::water_avoiding(0.8));
        self.goals.add(6, LookAtPlayerGoal::player(8.0));
        self.goals.add(6, RandomLookAroundGoal::new());
        self.targets.add(1, NearestAttackableTargetGoal::players(true));
        self.targets.add(2, HurtByTargetGoal::new(Vec::new()));
    }
    fn ambient_sound(&self, _e: &EntityBase) -> Option<String> {
        None
    }
    /// vanilla Creeper.tick before super.tick()
    fn before_tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if !e.is_alive_living() {
            return;
        }
        self.old_swell = self.swell;
        if Self::is_ignited(e) {
            Self::set_swell_dir(e, 1);
        }
        let dir = Self::swell_dir(e);
        if dir > 0 && self.swell == 0 {
            crate::entity::living::tick::play_entity_sound(e, ctx, "minecraft:entity.creeper.primed", 1.0, 0.5);
        }
        self.swell += dir;
        if self.swell < 0 {
            self.swell = 0;
        }
        if self.swell >= self.max_swell {
            self.swell = self.max_swell;
            self.explode_creeper(e, ctx);
        }
    }
    fn accepts_target(&self, ctx: &Ctx, target: i32) -> bool {
        // vanilla Creeper.setTarget: goats are never targeted
        crate::entity::ai::sensing::info(ctx, target).is_none_or(|t| t.kind != kind("minecraft:goat"))
    }
    fn after_fall_damage(&mut self, _e: &mut EntityBase, fall_distance: f64) {
        self.swell += (fall_distance * 1.5) as i32;
        if self.swell > self.max_swell - 5 {
            self.swell = self.max_swell - 5;
        }
    }
    fn walk_weight(&self) -> fn(&Ctx, mc_protocol::types::BlockPos) -> f64 {
        random_pos::monster_weight
    }
    fn is_monster(&self) -> bool {
        true
    }
    /// vanilla Creeper.doHurtTarget: no melee damage (it only gets close to swell)
    fn do_hurt_target(&mut self, _e: &mut EntityBase, _ctx: &mut Ctx, _target: crate::combat::Target) -> bool {
        true
    }
    fn mob_interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
        let stack = ctx.players[player].item_in_hand(main_hand).clone();
        if stack.is_empty() || !crate::item::resources::get().item_in_tag("minecraft:creeper_igniters", stack.item) {
            return InteractionResult::Pass;
        }
        let sound =
            if stack.item_name() == "minecraft:fire_charge" { "minecraft:item.firecharge.use" } else { "minecraft:item.flintandsteel.use" };
        let pitch = e.liv().random.next_float() * 0.4 + 0.8;
        let src = crate::entity::living::hurt::sound_source(e.kind);
        ctx.play_sound(Some(player), e.pos, sound, src, 1.0, pitch);
        Self::ignite(e);
        if !stack.is_damageable_item() {
            crate::combat::items::use_player_item(ctx, player, main_hand);
        } else {
            crate::combat::items::hurt_held_item(ctx, player, main_hand, 1);
        }
        InteractionResult::Success
    }
    fn define_type_data(&self, d: &mut SynchedData) {
        d.define(data::SWELL_DIR, DataValue::Int(-1));
        d.define(data::POWERED, DataValue::Bool(false));
        d.define(data::IGNITED, DataValue::Bool(false));
    }
    fn type_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn save_mob(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("powered".into(), Tag::Byte(Self::is_powered(e) as i8));
        out.insert("Fuse".into(), Tag::Short(self.max_swell as i16));
        out.insert("ExplosionRadius".into(), Tag::Byte(self.explosion_radius as i8));
        out.insert("ignited".into(), Tag::Byte(Self::is_ignited(e) as i8));
    }
    fn load_mob(&mut self, e: &mut EntityBase, c: &Compound) {
        e.data.set(data::POWERED, DataValue::Bool(c.get("powered").and_then(|v| v.as_bool()).unwrap_or(false)));
        self.max_swell = match c.get("Fuse") {
            Some(Tag::Short(v)) => *v as i32,
            _ => 30,
        };
        self.explosion_radius = match c.get("ExplosionRadius") {
            Some(Tag::Byte(v)) => *v as i32,
            _ => 3,
        };
        if c.get("ignited").and_then(|v| v.as_bool()).unwrap_or(false) {
            Self::ignite(e);
        }
    }
}

/// vanilla SwellGoal
struct SwellGoal {
    target: Option<i32>,
}

impl Goal<Creeper> for SwellGoal {
    fn flags(&self) -> u8 {
        flag::MOVE
    }
    fn can_use(&mut self, m: &mut Creeper, e: &mut EntityBase, ctx: &mut Ctx) -> bool {
        if Creeper::swell_dir(e) > 0 {
            return true;
        }
        let Some(t) = target_info(m, ctx) else { return false };
        // !target.isDeadOrDying() && distanceToSqr < 9
        t.health > 0.0 && dist_sqr(e, t.pos) < 9.0
    }
    fn start(&mut self, m: &mut Creeper, _e: &mut EntityBase, ctx: &mut Ctx) {
        m.mob.nav.stop();
        self.target = crate::entity::ai::get_target(&m.mob, ctx);
    }
    fn stop(&mut self, _m: &mut Creeper, _e: &mut EntityBase, _ctx: &mut Ctx) {
        self.target = None;
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, m: &mut Creeper, e: &mut EntityBase, ctx: &mut Ctx) {
        let t = self.target.and_then(|id| crate::entity::ai::sensing::info(ctx, id));
        let dir = match t {
            Some(t) if t.health > 0.0 && t.alive => {
                // too far, or not in sight (short-circuit like vanilla: no sight check when far)
                if dist_sqr(e, t.pos) > 49.0 || !m.mob.sensing.has_line_of_sight(e, ctx, &t) { -1 } else { 1 }
            }
            _ => -1,
        };
        Creeper::set_swell_dir(e, dir);
    }
    fn name(&self) -> &'static str {
        "swell"
    }
}

fn dist_sqr(e: &EntityBase, p: mc_protocol::types::Vec3) -> f64 {
    let (dx, dy, dz) = (e.pos.x - p.x, e.pos.y - p.y, e.pos.z - p.z);
    dx * dx + dy * dy + dz * dz
}

crate::impl_mob_logic!(Creeper);
