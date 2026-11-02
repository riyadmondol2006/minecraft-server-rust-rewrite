//! vanilla `Sensing`, `TargetingConditions`, `MobCategory`, `EntitySelector` helpers, and a
//! uniform view of potential targets (players live outside the entity store in mcrs).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::EntityKind;
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::EntityBase;
use crate::game::ctx::Ctx;
use crate::physics::raycast::{ClipBlock, clip};
use crate::physics::{Aabb, floor};

/// vanilla LivingEntity.MAX_LINE_OF_SIGHT_TEST_RANGE
pub const MAX_LINE_OF_SIGHT_TEST_RANGE: f64 = 128.0;

/// What AI code needs to know about a potential target (player or entity).
#[derive(Clone, Debug)]
pub struct TargetInfo {
    pub id: i32,
    pub player: Option<usize>,
    pub kind: EntityKind,
    pub pos: Vec3,
    pub eye_y: f64,
    pub bb: Aabb,
    pub delta: Vec3,
    pub y_rot: f32,
    pub alive: bool,
    pub living: bool,
    pub spectator: bool,
    pub creative: bool,
    /// vanilla isInvulnerable (entity tag / player abilities.invulnerable)
    pub invulnerable: bool,
    pub invisible: bool,
    /// vanilla isDiscrete (sneaking players)
    pub discrete: bool,
    pub armor_cover: f32,
    pub on_ground: bool,
    pub baby: bool,
    pub health: f32,
    /// vanilla isInWater
    pub in_water: bool,
    /// vanilla getBbHeight (float)
    pub height: f32,
}

impl TargetInfo {
    /// vanilla canBeSeenByAnyone
    pub fn seen_by_anyone(&self) -> bool {
        !self.spectator && self.alive
    }
    /// vanilla canBeSeenAsEnemy
    pub fn seen_as_enemy(&self) -> bool {
        !self.invulnerable && self.seen_by_anyone()
    }
    pub fn is_player(&self) -> bool {
        self.player.is_some()
    }
}

/// Player `i` as a target.
pub fn info_player(ctx: &Ctx, i: usize) -> TargetInfo {
    let p = &ctx.players[i];
    let kind = crate::entity::types::kind("minecraft:player");
    let h: f32 = if p.sneaking { 1.5 } else { 1.8 };
    let eye = if p.sneaking { 1.27 } else { 1.62 };
    let flags = crate::combat::player::shared_flags_of(p) as u8;
    TargetInfo {
        id: p.entity_id,
        player: Some(i),
        kind,
        pos: p.pos,
        eye_y: p.pos.y + eye,
        bb: Aabb::for_entity(p.pos, 0.6, h),
        height: h,
        delta: p.combat.known_movement,
        y_rot: p.y_rot,
        alive: !p.removed && p.health > 0.0,
        living: true,
        spectator: p.game_mode == crate::config::properties::GameMode::Spectator,
        creative: p.game_mode == crate::config::properties::GameMode::Creative,
        invulnerable: p.abilities.invulnerable,
        invisible: flags & 0x20 != 0,
        discrete: p.sneaking,
        armor_cover: crate::combat::player::armor_cover_percentage(p),
        on_ground: p.on_ground,
        baby: false,
        health: p.health,
        in_water: p.combat.living.in_water(),
    }
}

/// A stored entity as a target.
pub fn info_entity(e: &EntityBase) -> TargetInfo {
    let flags = e.data.byte(crate::entity::data::base::SHARED_FLAGS);
    let armor_cover = e.living.as_deref().map(|l| {
        let worn = (2..6).filter(|s| !l.equipment[*s].is_empty()).count();
        worn as f32 / 4.0
    });
    TargetInfo {
        id: e.id,
        player: None,
        kind: e.kind,
        pos: e.pos,
        eye_y: e.eye_y(),
        bb: e.bb(),
        delta: e.delta,
        y_rot: e.y_rot,
        alive: e.is_alive_living(),
        living: e.living.is_some(),
        spectator: false,
        creative: false,
        invulnerable: e.permanently_invulnerable,
        invisible: flags & 0x20 != 0,
        discrete: false,
        armor_cover: armor_cover.unwrap_or(0.0),
        on_ground: e.on_ground,
        baby: crate::entity::mobs::is_baby_data(e),
        health: e.health(),
        in_water: e.in_water(),
        height: e.dims()[1],
    }
}

/// Look up a target by network id in the current level (players first). An entity that is
/// currently ticking (taken out of the store) is not found.
pub fn info(ctx: &Ctx, id: i32) -> Option<TargetInfo> {
    if let Some(i) = ctx.players.iter().position(|p| p.entity_id == id && p.level == ctx.li && !p.removed) {
        return Some(info_player(ctx, i));
    }
    let h = ctx.level.entities.handle_of_id(id)?;
    ctx.level.entities.get(h).map(|e| info_entity(&e.base))
}

/// vanilla LivingEntity.hasLineOfSight(target) (COLLIDER, Fluid.NONE, target eye y)
pub fn has_line_of_sight(e: &EntityBase, ctx: &Ctx, t: &TargetInfo) -> bool {
    has_line_of_sight_to(e, ctx, t.pos.x, t.eye_y, t.pos.z)
}

pub fn has_line_of_sight_to(e: &EntityBase, ctx: &Ctx, x: f64, y: f64, z: f64) -> bool {
    let from = Vec3::new(e.pos.x, e.eye_y(), e.pos.z);
    let to = Vec3::new(x, y, z);
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    if (dx * dx + dy * dy + dz * dz).sqrt() > MAX_LINE_OF_SIGHT_TEST_RANGE {
        return false;
    }
    let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(e.pos.y), descending: false, is_player: false };
    clip(&*ctx.level, from, to, ClipBlock::Collider, &cctx).miss
}

/// vanilla Sensing (per-tick line-of-sight cache).
#[derive(Clone, Debug, Default)]
pub struct Sensing {
    seen: Vec<i32>,
    unseen: Vec<i32>,
}

impl Sensing {
    pub fn tick(&mut self) {
        self.seen.clear();
        self.unseen.clear();
    }
    pub fn has_line_of_sight(&mut self, e: &EntityBase, ctx: &Ctx, t: &TargetInfo) -> bool {
        if self.seen.contains(&t.id) {
            return true;
        }
        if self.unseen.contains(&t.id) {
            return false;
        }
        let r = has_line_of_sight(e, ctx, t);
        // bounded by the number of distinct targets a mob's goals query in one tick
        if r {
            self.seen.push(t.id)
        } else {
            self.unseen.push(t.id)
        }
        r
    }
}

/// vanilla LivingEntity.getVisibilityPercent (mob_visibility components: agent C's items)
pub fn visibility_percent(t: &TargetInfo, _targeter: Option<EntityKind>) -> f64 {
    let mut v = 1.0f64;
    if t.discrete {
        v *= 0.8;
    }
    if t.invisible {
        let mut cover = t.armor_cover;
        if cover < 0.1 {
            cover = 0.1;
        }
        v *= 0.7 * cover as f64;
    }
    v.clamp(0.0, 10.0)
}

/// vanilla TargetingConditions
#[derive(Clone, Copy, Debug)]
pub struct TargetingConditions {
    pub combat: bool,
    pub range: f64,
    pub check_line_of_sight: bool,
    pub test_invisible: bool,
}

impl TargetingConditions {
    pub fn for_combat() -> Self {
        TargetingConditions { combat: true, range: -1.0, check_line_of_sight: true, test_invisible: true }
    }
    pub fn for_non_combat() -> Self {
        TargetingConditions { combat: false, range: -1.0, check_line_of_sight: true, test_invisible: true }
    }
    pub fn range(mut self, r: f64) -> Self {
        self.range = r;
        self
    }
    pub fn ignore_line_of_sight(mut self) -> Self {
        self.check_line_of_sight = false;
        self
    }
    pub fn ignore_invisibility_testing(mut self) -> Self {
        self.test_invisible = false;
        self
    }
    /// vanilla test(level, targeter, target) with a mob targeter (`sensing` = its LOS cache;
    /// `None` for non-mob targeters).
    pub fn test(
        &self,
        ctx: &Ctx,
        targeter: Option<(&EntityBase, Option<&mut Sensing>)>,
        t: &TargetInfo,
        selector: Option<&dyn Fn(&TargetInfo) -> bool>,
    ) -> bool {
        if targeter.as_ref().is_some_and(|(e, _)| e.id == t.id) || !t.seen_by_anyone() {
            return false;
        }
        if let Some(sel) = selector
            && !sel(t)
        {
            return false;
        }
        let Some((e, sensing)) = targeter else {
            if !self.combat {
                return true;
            }
            return t.seen_as_enemy() && ctx.world.difficulty as i32 != 0;
        };
        if self.combat && (!can_attack(ctx, e, t) || is_allied(ctx, e, t)) {
            return false;
        }
        if self.range > 0.0 {
            let m = if self.test_invisible { visibility_percent(t, Some(e.kind)) } else { 1.0 };
            let vis = (self.range * m).max(2.0);
            let (dx, dy, dz) = (e.pos.x - t.pos.x, e.pos.y - t.pos.y, e.pos.z - t.pos.z);
            if dx * dx + dy * dy + dz * dz > vis * vis {
                return false;
            }
        }
        if !self.check_line_of_sight {
            return true;
        }
        match sensing {
            Some(s) => s.has_line_of_sight(e, ctx, t),
            None => true,
        }
    }
}

/// vanilla Mob.canAttack (no ghasts) → LivingEntity.canAttack
pub fn can_attack(ctx: &Ctx, e: &EntityBase, t: &TargetInfo) -> bool {
    if t.kind == crate::entity::types::kind("minecraft:ghast") {
        return false;
    }
    // vanilla IronGolem.canAttack: never creepers, never players when player-built
    if e.kind == crate::entity::types::kind("minecraft:iron_golem")
        && (t.kind == crate::entity::types::kind("minecraft:creeper")
            || (t.is_player() && crate::entity::mobs::golem::is_player_created(e)))
    {
        return false;
    }
    if t.is_player() && ctx.world.difficulty as i32 == 0 {
        return false;
    }
    t.seen_as_enemy()
}

/// vanilla isAlliedTo (teams: agent C's scoreboard; vehicles/owners not modelled) — false.
pub fn is_allied(_ctx: &Ctx, _e: &EntityBase, _t: &TargetInfo) -> bool {
    false
}

/// vanilla Mob.asValidTarget: creative/spectator players and non-attackable targets are dropped.
pub fn is_valid_target(ctx: &Ctx, id: i32) -> bool {
    let Some(t) = info(ctx, id) else { return false };
    if t.is_player() && (t.creative || t.spectator) {
        return false;
    }
    if t.kind == crate::entity::types::kind("minecraft:ghast") {
        return false;
    }
    if t.is_player() && ctx.world.difficulty as i32 == 0 {
        return false;
    }
    t.seen_as_enemy()
}

/// vanilla EntitySelector.NO_CREATIVE_OR_SPECTATOR
pub fn no_creative_or_spectator(t: &TargetInfo) -> bool {
    !(t.is_player() && (t.creative || t.spectator))
}

/// vanilla EntityGetter.getNearestPlayer(x, y, z, maxDist, predicate) — `max_dist < 0` = any.
/// Returns (player index, distance²).
pub fn nearest_player(
    ctx: &Ctx,
    pos: Vec3,
    max_dist: f64,
    mut filter: impl FnMut(&crate::game::player::Player) -> bool,
) -> Option<(usize, f64)> {
    let mut best = -1.0f64;
    let mut found = None;
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        if !filter(p) {
            continue;
        }
        let (dx, dy, dz) = (p.pos.x - pos.x, p.pos.y - pos.y, p.pos.z - pos.z);
        let d = dx * dx + dy * dy + dz * dz;
        if (max_dist < 0.0 || d < max_dist * max_dist) && (best == -1.0 || d < best) {
            best = d;
            found = Some((i, d));
        }
    }
    found
}

/// vanilla EntitySelector.NO_SPECTATORS for players (despawn checks use `getNearestPlayer(this,
/// -1)` with that predicate).
pub fn not_spectator(p: &crate::game::player::Player) -> bool {
    p.game_mode != crate::config::properties::GameMode::Spectator
}

/// Living targets (players + living entities) whose bounding box intersects `area`, in vanilla
/// `getEntitiesOfClass` order (entity sections, then players — mcrs keeps players separate, so
/// they are visited after the stored entities). `exclude` = the querying entity's id.
pub fn living_in(ctx: &Ctx, area: &Aabb, exclude: i32) -> Vec<TargetInfo> {
    let mut out = Vec::new();
    ctx.level.entities.query(area, |_, e| {
        if e.base.id != exclude && e.base.living.is_some() && e.base.bb().intersects(area) {
            out.push(info_entity(&e.base));
        }
        out.len() < 4096
    });
    for i in ctx.level_players() {
        let t = info_player(ctx, i);
        if t.id != exclude && t.bb.intersects(area) {
            out.push(t);
        }
    }
    out
}

/// vanilla TargetingConditions-filtered nearest (`getNearestEntity(list, conditions, source, x, y,
/// z)`): the first strictly-closest candidate in list order.
pub fn nearest_of(
    ctx: &Ctx,
    e: &EntityBase,
    sensing: &mut Sensing,
    list: &[TargetInfo],
    cond: &TargetingConditions,
    pos: Vec3,
    selector: Option<&dyn Fn(&TargetInfo) -> bool>,
) -> Option<TargetInfo> {
    let mut best = -1.0f64;
    let mut found: Option<&TargetInfo> = None;
    for t in list {
        if !cond.test(ctx, Some((e, Some(sensing))), t, selector) {
            continue;
        }
        let (dx, dy, dz) = (t.pos.x - pos.x, t.pos.y - pos.y, t.pos.z - pos.z);
        let d = dx * dx + dy * dy + dz * dz;
        if best == -1.0 || d < best {
            best = d;
            found = Some(t);
        }
    }
    found.cloned()
}

/// vanilla getNearestPlayer(conditions, source, x, y, z)
pub fn nearest_player_cond(ctx: &Ctx, e: &EntityBase, sensing: &mut Sensing, cond: &TargetingConditions, pos: Vec3) -> Option<TargetInfo> {
    let list: Vec<TargetInfo> = ctx.level_players().map(|i| info_player(ctx, i)).collect();
    nearest_of(ctx, e, sensing, &list, cond, pos, None)
}

// ---- dimension rules -------------------------------------------------------------------------

/// The dimension-type fields AI and spawning need (vanilla data pack values; custom dimension
/// types fall back to the overworld's and log once).
#[derive(Clone, Copy, Debug)]
pub struct DimRules {
    pub ambient_light: f32,
    pub monster_spawn_block_light_limit: i32,
    /// (min, max) of the uniform monster_spawn_light_level provider
    pub monster_spawn_light_level: (i32, i32),
    /// the `minecraft:day` timeline applies (overworld timelines)
    pub day_timeline: bool,
    pub piglin_safe: bool,
}

pub fn dim_rules(ctx: &Ctx) -> DimRules {
    match ctx.level.dim.name.as_str() {
        "minecraft:overworld" | "minecraft:overworld_caves" => DimRules {
            ambient_light: 0.0,
            monster_spawn_block_light_limit: 0,
            monster_spawn_light_level: (0, 7),
            day_timeline: true,
            piglin_safe: false,
        },
        "minecraft:the_nether" => DimRules {
            ambient_light: 0.1,
            monster_spawn_block_light_limit: 15,
            monster_spawn_light_level: (7, 7),
            day_timeline: false,
            piglin_safe: true,
        },
        "minecraft:the_end" => DimRules {
            ambient_light: 0.25,
            monster_spawn_block_light_limit: 0,
            monster_spawn_light_level: (15, 15),
            day_timeline: false,
            piglin_safe: false,
        },
        other => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            let o = other.to_string();
            ONCE.call_once(move || tracing::warn!("unimplemented: data-driven dimension type rules for {o}; using overworld values"));
            DimRules {
                ambient_light: 0.0,
                monster_spawn_block_light_limit: 0,
                monster_spawn_light_level: (0, 7),
                day_timeline: true,
                piglin_safe: false,
            }
        }
    }
}

/// vanilla environment attribute `minecraft:gameplay/monsters_burn` (the `day` timeline track:
/// `false` from tick 12542, `true` from 23460, period 24000, on the overworld clock).
pub fn monsters_burn(ctx: &Ctx) -> bool {
    if !dim_rules(ctx).day_timeline {
        return false;
    }
    let t = ctx.world.clock_ticks("minecraft:overworld").rem_euclid(24000);
    !(12542..23460).contains(&t)
}

/// vanilla LevelReader.getLightLevelDependentMagicValue(BlockPos.containing(x, eyeY, z)) via
/// Entity.getLightLevelDependentMagicValue (0 when the chunk is not loaded).
pub fn light_level_dependent_magic_value(ctx: &Ctx, e: &EntityBase) -> f32 {
    let pos = BlockPos::new(floor(e.pos.x), floor(e.eye_y()), floor(e.pos.z));
    if !ctx.is_loaded(BlockPos::new(floor(e.pos.x), 0, floor(e.pos.z))) {
        return 0.0;
    }
    light_magic_at(ctx, pos)
}

/// vanilla `day` timeline track `minecraft:gameplay/sky_light_level` (modifier multiply, linear
/// easing, period 24000): the factor at overworld clock `t`.
fn day_sky_factor(t: i64) -> f32 {
    // segments as KeyframeTrackSampler.bakeSegments builds them (wrap-around first and last)
    const KF: [(i32, f32); 4] = [(133, 1.0), (11867, 1.0), (13670, 0.26666668), (22330, 0.26666668)];
    let t = t.rem_euclid(24000);
    let mut segs: Vec<(i32, f32, i32, f32)> = Vec::with_capacity(5);
    segs.push((KF[3].0 - 24000, KF[3].1, KF[0].0, KF[0].1));
    for w in KF.windows(2) {
        segs.push((w[0].0, w[0].1, w[1].0, w[1].1));
    }
    segs.push((KF[3].0, KF[3].1, KF[0].0 + 24000, KF[0].1));
    let seg = segs.iter().find(|s| t < s.2 as i64).copied().unwrap_or(segs[segs.len() - 1]);
    if t <= seg.0 as i64 {
        return seg.1;
    }
    if t >= seg.2 as i64 {
        return seg.3;
    }
    // (float)(t - from) / (float)(to - from) (bytecode: l2f / i2f / fdiv)
    let alpha = (t - seg.0 as i64) as f32 / (seg.2 - seg.0) as f32;
    seg.1 + alpha * (seg.3 - seg.1)
}

/// vanilla environment attribute `minecraft:gameplay/sky_light_level` for the level (dimension
/// default 15, the overworld `day` timeline, then the rain / thunder layers of
/// WeatherAttributes with ALPHA_BLEND (4.0, 0.3125) / (4.0, 0.52734375)).
pub fn sky_light_level(ctx: &Ctx) -> f32 {
    let mut v = 15.0f32;
    if dim_rules(ctx).day_timeline {
        v *= day_sky_factor(ctx.world.clock_ticks("minecraft:overworld"));
    }
    let rain = ctx.level.rain_level;
    // vanilla getThunderLevel(1) = thunder × rain
    let thunder = ctx.level.thunder_level * rain;
    let rain_only = rain - thunder;
    let blend = |x: f32, target: f32, alpha: f32| x + alpha * (target - x);
    if rain_only > 0.0 {
        let to = blend(v, 4.0, 0.3125);
        v = blend(v, to, rain_only);
    }
    if thunder > 0.0 {
        let to = blend(v, 4.0, 0.52734375);
        v = blend(v, to, thunder);
    }
    v
}

/// vanilla Level.updateSkyBrightness: `skyDarken = (int)(15 - skyLightLevel)`.
pub fn sky_darken(ctx: &Ctx) -> i32 {
    (15.0 - sky_light_level(ctx)) as i32
}

/// vanilla Level.getMaxLocalRawBrightness(pos) with [`sky_darken`] (mc-light values).
pub fn max_local_raw_brightness(ctx: &Ctx, pos: BlockPos) -> i32 {
    max_local_raw_brightness_with(ctx, pos, sky_darken(ctx))
}

/// vanilla getMaxLocalRawBrightness(pos, skyDarken): 0..15, 15 above the build height
pub fn max_local_raw_brightness_with(ctx: &Ctx, pos: BlockPos, darken: i32) -> i32 {
    let min = ctx.level.dim.min_y;
    if pos.y >= min + ctx.level.dim.height as i32 {
        return 15;
    }
    if pos.y < min {
        return 0;
    }
    ctx.level.raw_brightness(pos, darken)
}

/// vanilla Level.isBrightOutside: `!hasFixedTime && skyDarken < 4` (overworld-type dimensions
/// are the ones without fixed time).
pub fn is_bright_outside(ctx: &Ctx) -> bool {
    dim_rules(ctx).day_timeline && sky_darken(ctx) < 4
}

pub fn light_magic_at(ctx: &Ctx, pos: BlockPos) -> f32 {
    let v = max_local_raw_brightness(ctx, pos) as f32 / 15.0;
    let curved = v / (4.0 - 3.0 * v);
    let a = dim_rules(ctx).ambient_light;
    // Mth.lerp(alpha, a, b) = a + alpha * (b - a)
    a + curved * (1.0 - a)
}

/// vanilla Level.canSeeSky
pub fn can_see_sky(ctx: &Ctx, pos: BlockPos) -> bool {
    ctx.can_see_sky(pos)
}

// ---- mob categories ---------------------------------------------------------------------------

/// vanilla MobCategory
#[cfg(test)]
mod tests {
    #[test]
    fn day_sky_factor_matches_keyframes() {
        assert_eq!(super::day_sky_factor(6000), 1.0);
        assert_eq!(super::day_sky_factor(18000), 0.26666668);
        // linear between 11867 and 13670
        let mid = super::day_sky_factor(12768);
        assert!(mid < 1.0 && mid > 0.26666668);
        // wrap-around segment from 22330 (night) to 24133 (day)
        let dawn = super::day_sky_factor(0);
        assert!(dawn > 0.9 && dawn < 1.0, "{dawn}");
        assert_eq!(super::day_sky_factor(24000 + 6000), 1.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Category {
    pub name: &'static str,
    pub max: i32,
    pub friendly: bool,
    pub persistent: bool,
    pub despawn_distance: i32,
    pub no_despawn_distance: i32,
}

pub const MONSTER: Category =
    Category { name: "monster", max: 70, friendly: false, persistent: false, despawn_distance: 128, no_despawn_distance: 32 };
pub const CREATURE: Category =
    Category { name: "creature", max: 10, friendly: true, persistent: true, despawn_distance: 128, no_despawn_distance: 32 };
pub const AMBIENT: Category =
    Category { name: "ambient", max: 15, friendly: true, persistent: false, despawn_distance: 128, no_despawn_distance: 32 };
pub const AXOLOTLS: Category =
    Category { name: "axolotls", max: 5, friendly: true, persistent: false, despawn_distance: 128, no_despawn_distance: 32 };
pub const UNDERGROUND_WATER_CREATURE: Category = Category {
    name: "underground_water_creature",
    max: 5,
    friendly: true,
    persistent: false,
    despawn_distance: 128,
    no_despawn_distance: 32,
};
pub const WATER_CREATURE: Category =
    Category { name: "water_creature", max: 5, friendly: true, persistent: false, despawn_distance: 128, no_despawn_distance: 32 };
pub const WATER_AMBIENT: Category =
    Category { name: "water_ambient", max: 20, friendly: true, persistent: false, despawn_distance: 64, no_despawn_distance: 32 };
pub const MISC: Category =
    Category { name: "misc", max: -1, friendly: true, persistent: true, despawn_distance: 128, no_despawn_distance: 32 };

/// Spawn categories in vanilla enum order (NaturalSpawner iterates `MobCategory.values()`).
pub const CATEGORIES: [Category; 8] =
    [MONSTER, CREATURE, AMBIENT, AXOLOTLS, UNDERGROUND_WATER_CREATURE, WATER_CREATURE, WATER_AMBIENT, MISC];

/// Generated vanilla EntityType properties: (name, category, fire_immune,
/// can_spawn_far_from_player, allowed_in_peaceful, client_tracking_range, update_interval,
/// spawn placement type, heightmap).
pub type TypeProps = (&'static str, &'static str, bool, bool, bool, i32, i32, &'static str, &'static str);

pub fn type_props(kind: EntityKind) -> Option<&'static TypeProps> {
    crate::entity::generated::ENTITY_TYPES.get(kind.0 as usize)
}

/// The category of an entity type (vanilla EntityType.getCategory).
pub fn category_of(kind: EntityKind) -> Category {
    let name = type_props(kind).map(|p| p.1).unwrap_or("misc");
    CATEGORIES.iter().copied().find(|c| c.name == name).unwrap_or(MISC)
}

/// vanilla EntityType.isAllowedInPeaceful
pub fn allowed_in_peaceful(kind: EntityKind) -> bool {
    type_props(kind).is_none_or(|p| p.4)
}

/// vanilla EntityType.fireImmune
pub fn fire_immune(kind: EntityKind) -> bool {
    type_props(kind).is_some_and(|p| p.2)
}

/// vanilla EntityType.canSpawnFarFromPlayer
pub fn can_spawn_far_from_player(kind: EntityKind) -> bool {
    type_props(kind).is_some_and(|p| p.3)
}
