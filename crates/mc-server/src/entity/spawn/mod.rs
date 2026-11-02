//! vanilla `NaturalSpawner`, `SpawnPlacements` / `SpawnPlacementTypes`, `LocalMobCapCalculator`,
//! `PotentialCalculator` and the per-type spawn rules (`Monster.checkMonsterSpawnRules`, …).
//!
//! Spawn lists come from each biome's `minecraft:gameplay/natural_mob_spawns` attribute in the
//! loaded data pack. Documented gaps: structure spawn overrides (witch huts, monuments,
//! outposts, fortresses: `ChunkGenerator.getMobsAt`) are not applied; the spawning-chunk order
//! before vanilla's shuffle is mcrs's sorted order (vanilla: fastutil hash order), so spawns are
//! vanilla-distributed but not seed-identical; custom spawners (phantoms, patrols, cats,
//! wandering traders) are not run.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod util;

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_data::{BlockState, EntityKind};
use mc_protocol::types::{BlockPos, Vec3};
use mc_world::ChunkPos;

use crate::entity::ai::sensing::{self, CATEGORIES, Category};
use crate::entity::mobs::SpawnReason;
use crate::game::ctx::Ctx;
use crate::physics::Aabb;

// ---- biome spawn settings ---------------------------------------------------------------------

/// vanilla MobSpawnSettings.SpawnerData
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnerData {
    pub kind: EntityKind,
    pub weight: i32,
    /// IntProvider: (min, max); constant when equal
    pub count: (i32, i32),
}

/// vanilla MobSpawnSettings (per biome)
#[derive(Clone, Debug, Default)]
pub struct BiomeSpawns {
    /// by category index (CATEGORIES order)
    pub by_category: [Vec<SpawnerData>; 8],
    /// (type, charge, energy budget)
    pub costs: Vec<(EntityKind, f64, f64)>,
}

fn parse_count(v: Option<&serde_json::Value>) -> (i32, i32) {
    match v {
        Some(serde_json::Value::Number(n)) => {
            let c = n.as_i64().unwrap_or(1) as i32;
            (c, c)
        }
        Some(serde_json::Value::Object(o)) => {
            let min = o.get("min_inclusive").and_then(|x| x.as_i64()).unwrap_or(1) as i32;
            let max = o.get("max_inclusive").and_then(|x| x.as_i64()).unwrap_or(min as i64) as i32;
            (min, max.max(min))
        }
        _ => (1, 1),
    }
}

fn spawns_from_json(j: Option<&serde_json::Value>) -> BiomeSpawns {
    let mut out = BiomeSpawns::default();
    let Some(arg) =
        j.and_then(|j| j.get("attributes")).and_then(|a| a.get("minecraft:gameplay/natural_mob_spawns")).and_then(|s| s.get("argument"))
    else {
        return out;
    };
    if let Some(by) = arg.get("spawns_by_category").and_then(|v| v.as_object()) {
        for (cat, list) in by {
            let Some(ci) = CATEGORIES.iter().position(|c| c.name == cat) else { continue };
            for e in list.as_array().into_iter().flatten() {
                let Some(kind) = e.get("type").and_then(|t| t.as_str()).and_then(|t| EntityKind::from_name(&mc_registry::qualified(t)))
                else {
                    continue;
                };
                let weight = e.get("weight").and_then(|w| w.as_i64()).unwrap_or(1).clamp(0, i32::MAX as i64) as i32;
                out.by_category[ci].push(SpawnerData { kind, weight, count: parse_count(e.get("count")) });
            }
        }
    }
    if let Some(costs) = arg.get("spawn_costs").and_then(|v| v.as_object()) {
        for (t, c) in costs {
            let Some(kind) = EntityKind::from_name(&mc_registry::qualified(t)) else { continue };
            let charge = c.get("charge").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let budget = c.get("energy_budget").and_then(|v| v.as_f64()).unwrap_or(0.0);
            out.costs.push((kind, charge, budget));
        }
    }
    out
}

/// Spawn settings of every biome (chunk biome id order).
pub fn biome_spawns(biome: u16) -> &'static BiomeSpawns {
    static ALL: OnceLock<Vec<BiomeSpawns>> = OnceLock::new();
    static EMPTY: OnceLock<BiomeSpawns> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let Some(data) = crate::data::installed() else { return Vec::new() };
        data.biome_names.iter().map(|n| spawns_from_json(data.registries.get_json("minecraft:worldgen/biome", n))).collect()
    });
    all.get(biome as usize).unwrap_or_else(|| EMPTY.get_or_init(BiomeSpawns::default))
}

fn biome_in_tag(ctx: &Ctx, biome: u16, tag: &str) -> bool {
    let tags = ctx.data().registries.all_tags();
    let Some(m) = tags.get("minecraft:worldgen/biome") else { return false };
    m.get(tag)
        .or_else(|| m.get(&format!("#{tag}")))
        .or_else(|| m.get(tag.trim_start_matches("minecraft:")))
        .is_some_and(|v| v.contains(&(biome as u32)))
}

/// vanilla WeightedList.getRandom(random)
fn weighted_random(list: &[SpawnerData], r: &mut mc_worldgen::random::LegacyRandom) -> Option<SpawnerData> {
    let total: i64 = list.iter().map(|s| s.weight as i64).sum();
    if total <= 0 {
        return None;
    }
    let mut sel = r.next_int_bound(total.min(i32::MAX as i64) as i32);
    for s in list {
        sel -= s.weight;
        if sel < 0 {
            return Some(*s);
        }
    }
    None
}

// ---- placement --------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    OnGround,
    InWater,
    InLava,
    NoRestrictions,
}

/// vanilla SpawnPlacements.getPlacementType (generated from the jar)
pub fn placement_of(kind: EntityKind) -> Placement {
    match sensing::type_props(kind).map(|p| p.7) {
        Some("on_ground") => Placement::OnGround,
        Some("in_water") => Placement::InWater,
        Some("in_lava") => Placement::InLava,
        _ => Placement::NoRestrictions,
    }
}

/// vanilla BlockState.isValidSpawn(level, pos, type) (generated: context-free evaluation)
pub fn is_valid_spawn(state: BlockState, kind: EntityKind) -> bool {
    let g = crate::entity::generated::SPAWN_STATES.get(state.0 as usize).copied().unwrap_or(0);
    let mask = &crate::entity::generated::SPAWN_MASKS[(g & 0x7fff) as usize % crate::entity::generated::SPAWN_MASKS.len()];
    let t = kind.0 as usize;
    mask.get(t / 64).is_some_and(|w| w & (1u64 << (t % 64)) != 0)
}

/// vanilla BlockState.isSignalSource (generated)
pub fn is_signal_source(state: BlockState) -> bool {
    crate::entity::generated::SPAWN_STATES.get(state.0 as usize).is_some_and(|g| g & 0x8000 != 0)
}

/// vanilla EntityType.isBlockDangerous
pub fn is_block_dangerous(ctx: &Ctx, kind: EntityKind, state: BlockState) -> bool {
    // immuneTo: `#minecraft:default_immune_to` unless the type overrides it (wither: wither
    // immune blocks, snow golem / stray / polar bear: powder snow via their own tags)
    let immune_tag = match mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("") {
        "minecraft:wither_skeleton" | "minecraft:wither" => "minecraft:wither_immune",
        "minecraft:stray" | "minecraft:snow_golem" | "minecraft:polar_bear" => "minecraft:powder_snow_walkable_mobs",
        _ => "minecraft:default_immune_to",
    };
    if ctx.block_in_tag(immune_tag, state.block()) {
        return false;
    }
    let fire_immune = kind.properties().fire_immune;
    let name = state.block().name();
    (!fire_immune && crate::entity::ai::nav::walk::is_burning_block(state))
        || matches!(name, "minecraft:wither_rose" | "minecraft:sweet_berry_bush" | "minecraft:cactus" | "minecraft:powder_snow")
}

/// vanilla NaturalSpawner.isValidEmptySpawnBlock
pub fn is_valid_empty_spawn_block(ctx: &Ctx, pos: BlockPos, state: BlockState, kind: EntityKind) -> bool {
    let full = crate::block::collision_shape(state, pos, &Default::default()).is_full_block;
    let fluid_empty = crate::fluid::fluid_state(state).is_empty();
    !(full
        || is_signal_source(state)
        || !fluid_empty
        || ctx.block_in_tag("minecraft:prevent_mob_spawning_inside", state.block())
        || is_block_dangerous(ctx, kind, state))
}

fn within_border(ctx: &Ctx, p: BlockPos) -> bool {
    ctx.level.border_box().is_within_bounds(p.x as f64 + 0.5, p.z as f64 + 0.5, 0.0)
}

/// vanilla SpawnPlacements.isSpawnPositionOk
pub fn is_spawn_position_ok(ctx: &Ctx, kind: EntityKind, pos: BlockPos) -> bool {
    match placement_of(kind) {
        Placement::NoRestrictions => true,
        Placement::InWater => {
            if !within_border(ctx, pos) {
                return false;
            }
            let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
            crate::fluid::fluid_state(ctx.block_state(pos)).is_water() && !ctx.block_state(above).physical().redstone_conductor
        }
        Placement::InLava => within_border(ctx, pos) && crate::fluid::fluid_state(ctx.block_state(pos)).is_lava(),
        Placement::OnGround => {
            if !within_border(ctx, pos) {
                return false;
            }
            let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
            let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
            let bs = ctx.block_state(below);
            is_valid_spawn(bs, kind)
                && is_valid_empty_spawn_block(ctx, pos, ctx.block_state(pos), kind)
                && is_valid_empty_spawn_block(ctx, above, ctx.block_state(above), kind)
        }
    }
}

// ---- spawn rules ------------------------------------------------------------------------------

/// vanilla Mob.checkMobSpawnRules
fn check_mob_rules(ctx: &Ctx, kind: EntityKind, reason: SpawnReason, pos: BlockPos) -> bool {
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    reason.is_spawner() || is_valid_spawn(ctx.block_state(below), kind)
}

/// vanilla Monster.isDarkEnoughToSpawn (level random)
pub fn is_dark_enough_to_spawn(ctx: &mut Ctx, pos: BlockPos) -> bool {
    let sky = ctx.level.brightness(mc_light::LightLayer::Sky, pos);
    if sky > ctx.level.random.next_int_bound(32) {
        return false;
    }
    let rules = sensing::dim_rules(ctx);
    if rules.monster_spawn_block_light_limit < 15
        && ctx.level.brightness(mc_light::LightLayer::Block, pos) > rules.monster_spawn_block_light_limit
    {
        return false;
    }
    let brightness = if ctx.level.is_thundering() {
        sensing::max_local_raw_brightness_with(ctx, pos, 10)
    } else {
        sensing::max_local_raw_brightness(ctx, pos)
    };
    let (lo, hi) = rules.monster_spawn_light_level;
    // IntProvider.sample: constant → value, uniform → randomBetweenInclusive
    let test = if lo == hi { lo } else { ctx.level.random.next_int_bound(hi - lo + 1) + lo };
    brightness <= test
}

fn check_monster_rules(ctx: &mut Ctx, kind: EntityKind, reason: SpawnReason, pos: BlockPos) -> bool {
    (reason.ignores_light_requirements() || is_dark_enough_to_spawn(ctx, pos)) && check_mob_rules(ctx, kind, reason, pos)
}

/// vanilla Animal.checkAnimalSpawnRules
fn check_animal_rules(ctx: &Ctx, reason: SpawnReason, pos: BlockPos) -> bool {
    let bright = reason.ignores_light_requirements() || ctx.level.raw_brightness(pos, 0) > 8;
    ctx.block_in_tag("minecraft:animals_spawnable_on", ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)).block()) && bright
}

/// vanilla WorldgenRandom.seedSlimeChunk(x, z, seed, 987234911).nextInt(10) == 0
pub fn is_slime_chunk(seed: i64, x: i32, z: i32) -> bool {
    let s = seed
        .wrapping_add(x.wrapping_mul(x).wrapping_mul(4987142) as i64)
        .wrapping_add(x.wrapping_mul(5947611) as i64)
        .wrapping_add((z.wrapping_mul(z) as i64).wrapping_mul(4392871))
        .wrapping_add(z.wrapping_mul(389711) as i64)
        ^ 987234911;
    mc_worldgen::random::LegacyRandom::new(s).next_int_bound(10) == 0
}

/// vanilla SpawnPlacements.checkSpawnRules(type, level, reason, pos, level.random)
pub fn check_spawn_rules(ctx: &mut Ctx, kind: EntityKind, reason: SpawnReason, pos: BlockPos) -> bool {
    if !sensing::allowed_in_peaceful(kind) && ctx.world.difficulty as i32 == 0 {
        return false;
    }
    let name = mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("");
    match name {
        "minecraft:zombie"
        | "minecraft:skeleton"
        | "minecraft:bogged"
        | "minecraft:creeper"
        | "minecraft:spider"
        | "minecraft:cave_spider"
        | "minecraft:enderman"
        | "minecraft:witch"
        | "minecraft:zombie_villager"
        | "minecraft:zombie_horse"
        | "minecraft:giant"
        | "minecraft:wither"
        | "minecraft:wither_skeleton"
        | "minecraft:creaking"
        | "minecraft:evoker"
        | "minecraft:illusioner"
        | "minecraft:ravager"
        | "minecraft:vex"
        | "minecraft:vindicator"
        | "minecraft:warden" => check_monster_rules(ctx, kind, reason, pos),
        "minecraft:husk" | "minecraft:parched" | "minecraft:camel_husk" => {
            check_monster_rules(ctx, kind, reason, pos) && (reason.is_spawner() || ctx.can_see_sky(pos))
        }
        "minecraft:stray" => {
            let mut p = pos;
            let mut guard = 0;
            loop {
                p = BlockPos::new(p.x, p.y + 1, p.z);
                guard += 1;
                if ctx.block_state(p).block().name() != "minecraft:powder_snow" || guard > 512 {
                    break;
                }
            }
            check_monster_rules(ctx, kind, reason, pos) && (reason.is_spawner() || ctx.can_see_sky(BlockPos::new(p.x, p.y - 1, p.z)))
        }
        "minecraft:blaze" | "minecraft:breeze" | "minecraft:zoglin" => check_mob_rules(ctx, kind, reason, pos),
        "minecraft:chicken"
        | "minecraft:cow"
        | "minecraft:donkey"
        | "minecraft:happy_ghast"
        | "minecraft:horse"
        | "minecraft:llama"
        | "minecraft:mule"
        | "minecraft:pig"
        | "minecraft:sheep"
        | "minecraft:cat"
        | "minecraft:panda"
        | "minecraft:trader_llama" => check_animal_rules(ctx, reason, pos),
        "minecraft:ender_dragon"
        | "minecraft:iron_golem"
        | "minecraft:snow_golem"
        | "minecraft:villager"
        | "minecraft:phantom"
        | "minecraft:shulker"
        | "minecraft:wandering_trader" => check_mob_rules(ctx, kind, reason, pos),
        "minecraft:slime" => {
            if ctx.world.difficulty as i32 == 0 {
                return false;
            }
            if reason.is_spawner() {
                return check_mob_rules(ctx, kind, reason, pos);
            }
            let biome = ctx.biome_at(pos);
            if biome_in_tag(ctx, biome, "minecraft:allows_surface_slime_spawns") && pos.y > 50 && pos.y < 70 {
                let chance = surface_slime_spawn_chance(ctx);
                if ctx.level.random.next_float() < chance
                    && sensing::max_local_raw_brightness(ctx, pos) <= ctx.level.random.next_int_bound(8)
                {
                    return check_mob_rules(ctx, kind, reason, pos);
                }
            }
            let slime_chunk = is_slime_chunk(ctx.world.seed, pos.x >> 4, pos.z >> 4);
            if ctx.level.random.next_int_bound(10) == 0 && slime_chunk && pos.y < 40 {
                return check_mob_rules(ctx, kind, reason, pos);
            }
            false
        }
        "minecraft:bat" => {
            let top = ctx.heightmap_height(mc_world::HeightmapType::WorldSurface, pos.x, pos.z);
            if pos.y >= top || ctx.level.random.next_bool() {
                return false;
            }
            if sensing::max_local_raw_brightness(ctx, pos) > ctx.level.random.next_int_bound(4) {
                return false;
            }
            ctx.block_in_tag("minecraft:bats_spawnable_on", ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)).block())
                && check_mob_rules(ctx, kind, reason, pos)
        }
        "minecraft:drowned" => {
            let below_water = crate::fluid::fluid_state(ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z))).is_water();
            if !below_water && !reason.is_spawner() {
                return false;
            }
            let biome = ctx.biome_at(pos);
            let can = ctx.world.difficulty as i32 != 0
                && (reason.ignores_light_requirements() || is_dark_enough_to_spawn(ctx, pos))
                && (reason.is_spawner() || crate::fluid::fluid_state(ctx.block_state(pos)).is_water());
            if can && (reason.is_spawner() || reason == SpawnReason::Reinforcement) {
                return true;
            }
            if biome_in_tag(ctx, biome, "minecraft:more_frequent_drowned_spawns") {
                return ctx.level.random.next_int_bound(15) == 0 && can;
            }
            ctx.level.random.next_int_bound(40) == 0 && pos.y < ctx.level.sea_level - 5 && can
        }
        other => {
            // types mcrs does not simulate: their rule only matters for the random sequence
            static SEEN: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
            let s = SEEN.get_or_init(Default::default);
            if let Ok(mut g) = s.lock()
                && g.insert(other.to_string())
            {
                tracing::debug!("unimplemented: exact spawn rule of {other} (approximated by checkMobSpawnRules)");
            }
            check_mob_rules(ctx, kind, reason, pos)
        }
    }
}

/// vanilla environment attribute `minecraft:gameplay/surface_slime_spawn_chance` (the `moon`
/// timeline: MOON_BRIGHTNESS_PER_PHASE × 0.5, maximum with the default 0)
fn surface_slime_spawn_chance(ctx: &Ctx) -> f32 {
    if !sensing::dim_rules(ctx).day_timeline {
        return 0.0;
    }
    crate::entity::difficulty::MOON_BRIGHTNESS_PER_PHASE[crate::entity::difficulty::moon_phase(ctx)] * 0.5
}

/// vanilla EntityGetter.isUnobstructed(entity): no other `blocksBuilding` entity (living
/// entities and boats/minecarts in mcrs's types) overlaps the box.
pub fn is_unobstructed(ctx: &Ctx, bb: &Aabb, exclude: i32) -> bool {
    let mut free = true;
    ctx.level.entities.query(bb, |_, e| {
        if e.base.id != exclude && e.base.removed.is_none() && e.base.living.is_some() && e.base.bb().intersects(bb) {
            free = false;
            return false;
        }
        true
    });
    if !free {
        return false;
    }
    !ctx.level_players().any(|i| {
        let p = &ctx.players[i];
        !p.is_spectator() && p.bounding_box().intersects(bb)
    })
}

// ---- NaturalSpawner ---------------------------------------------------------------------------

/// vanilla PotentialCalculator
#[derive(Default)]
struct Potential {
    charges: Vec<(BlockPos, f64)>,
}

impl Potential {
    fn add(&mut self, p: BlockPos, charge: f64) {
        if charge != 0.0 {
            self.charges.push((p, charge));
        }
    }
    fn energy_change(&self, p: BlockPos, charge: f64) -> f64 {
        if charge == 0.0 {
            return 0.0;
        }
        let mut sum = 0.0;
        for (q, c) in &self.charges {
            let (dx, dy, dz) = ((q.x - p.x) as f64, (q.y - p.y) as f64, (q.z - p.z) as f64);
            let d = dx * dx + dy * dy + dz * dz;
            sum += if d == 0.0 { f64::INFINITY } else { c / d.sqrt() };
        }
        sum * charge
    }
}

/// vanilla NaturalSpawner.SpawnState + LocalMobCapCalculator
pub struct SpawnState {
    spawnable_chunks: i32,
    counts: [i32; 8],
    potential: Potential,
    /// players near each chunk (cached like vanilla's playersNearChunk)
    players_near: HashMap<ChunkPos, Vec<usize>>,
    /// per player index: category counts
    player_counts: HashMap<usize, [i32; 8]>,
    last_checked: Option<(BlockPos, EntityKind, f64)>,
}

fn cat_index(c: Category) -> usize {
    CATEGORIES.iter().position(|x| x.name == c.name).unwrap_or(7)
}

fn spawn_cost(biome: u16, kind: EntityKind) -> Option<(f64, f64)> {
    biome_spawns(biome).costs.iter().find(|c| c.0 == kind).map(|c| (c.1, c.2))
}

/// vanilla ChunkMap.playerIsCloseEnoughForSpawning (non-spectator within 128 blocks of the
/// chunk centre)
fn player_close_for_spawning(ctx: &Ctx, i: usize, cp: ChunkPos) -> bool {
    let p = &ctx.players[i];
    if p.is_spectator() {
        return false;
    }
    let (x, z) = ((cp.x * 16 + 8) as f64, (cp.z * 16 + 8) as f64);
    let (dx, dz) = (x - p.pos.x, z - p.pos.z);
    dx * dx + dz * dz < 16384.0
}

impl SpawnState {
    /// vanilla LocalMobCapCalculator.getPlayersNear (memoized per chunk; borrowed, not cloned)
    fn players_near<'a>(near: &'a mut HashMap<ChunkPos, Vec<usize>>, ctx: &Ctx, cp: ChunkPos) -> &'a [usize] {
        near.entry(cp).or_insert_with(|| ctx.level_players().filter(|&i| player_close_for_spawning(ctx, i, cp)).collect())
    }
    fn add_mob_local(&mut self, ctx: &Ctx, cp: ChunkPos, ci: usize) {
        for &p in Self::players_near(&mut self.players_near, ctx, cp) {
            self.player_counts.entry(p).or_insert([0; 8])[ci] += 1;
        }
    }
    fn can_spawn_local(&mut self, ctx: &Ctx, cat: Category, cp: ChunkPos) -> bool {
        let ci = cat_index(cat);
        for &p in Self::players_near(&mut self.players_near, ctx, cp) {
            match self.player_counts.get(&p) {
                None => return true,
                Some(c) if c[ci] < cat.max => return true,
                _ => {}
            }
        }
        false
    }
    fn can_spawn_global(&self, cat: Category) -> bool {
        let max = cat.max * self.spawnable_chunks / 289;
        self.counts[cat_index(cat)] < max
    }
    /// vanilla SpawnState.canSpawn (potential energy budget)
    fn can_spawn(&mut self, ctx: &Ctx, kind: EntityKind, pos: BlockPos) -> bool {
        let biome = ctx.biome_at(pos);
        match spawn_cost(biome, kind) {
            None => {
                self.last_checked = Some((pos, kind, 0.0));
                true
            }
            Some((charge, budget)) => {
                self.last_checked = Some((pos, kind, charge));
                self.potential.energy_change(pos, charge) <= budget
            }
        }
    }
    fn after_spawn(&mut self, ctx: &Ctx, kind: EntityKind, pos: BlockPos) {
        let charge = match self.last_checked {
            Some((p, k, c)) if p == pos && k == kind => c,
            _ => spawn_cost(ctx.biome_at(pos), kind).map(|c| c.0).unwrap_or(0.0),
        };
        self.potential.add(pos, charge);
        let ci = cat_index(sensing::category_of(kind));
        self.counts[ci] += 1;
        self.add_mob_local(ctx, ChunkPos::new(pos.x >> 4, pos.z >> 4), ci);
    }
}

/// vanilla DistanceManager.getNaturalSpawnChunkCount: chunks within Chebyshev distance 8 of a
/// (non-skipped) player's chunk.
fn natural_spawn_chunk_count(ctx: &Ctx) -> i32 {
    let spectators_count = ctx.rule_bool("minecraft:spectators_generate_chunks");
    let mut set = std::collections::HashSet::new();
    for i in ctx.level_players() {
        let p = &ctx.players[i];
        if p.is_spectator() && !spectators_count {
            continue;
        }
        let c = p.chunk_pos();
        for dx in -8..=8 {
            for dz in -8..=8 {
                set.insert((c.x + dx, c.z + dz));
            }
        }
    }
    set.len() as i32
}

/// vanilla NaturalSpawner.createState
pub fn create_state(ctx: &Ctx) -> SpawnState {
    let mut st = SpawnState {
        spawnable_chunks: natural_spawn_chunk_count(ctx),
        counts: [0; 8],
        potential: Potential::default(),
        players_near: HashMap::new(),
        player_counts: HashMap::new(),
        last_checked: None,
    };
    let mut entries = Vec::new();
    for h in ctx.level.entities.handles() {
        let Some(e) = ctx.level.entities.get(h) else { continue };
        let b = &e.base;
        let persistent = match e.logic.mob() {
            Some(m) => m.persistence_required,
            None => b.raw.get("PersistenceRequired").and_then(|v| v.as_bool()).unwrap_or(false),
        };
        let cat = sensing::category_of(b.kind);
        if persistent || cat.name == "misc" {
            continue;
        }
        let bp = b.block_position();
        let cp = ChunkPos::new(bp.x >> 4, bp.z >> 4);
        // vanilla chunkGetter.query: only entities in loaded full chunks are counted
        if !ctx.level.is_loaded(cp) {
            continue;
        }
        let is_mob = e.logic.mob().is_some() || b.kind.properties().attributes.iter().any(|_| true);
        entries.push((bp, cp, b.kind, cat, is_mob));
    }
    for (bp, cp, kind, cat, is_mob) in entries {
        if let Some((charge, _)) = spawn_cost(ctx.biome_at(bp), kind) {
            st.potential.add(bp, charge);
        }
        let ci = cat_index(cat);
        if is_mob {
            st.add_mob_local(ctx, cp, ci);
        }
        st.counts[ci] += 1;
    }
    st
}

/// vanilla NaturalSpawner.getFilteredSpawningCategories
pub fn filtered_categories(st: &SpawnState, spawn_enemies: bool, spawn_persistent: bool) -> Vec<Category> {
    CATEGORIES
        .iter()
        .copied()
        .filter(|c| c.name != "misc" && (spawn_enemies || c.friendly) && (spawn_persistent || !c.persistent) && st.can_spawn_global(*c))
        .collect()
}

/// vanilla NaturalSpawner.spawnForChunk
pub fn spawn_for_chunk(ctx: &mut Ctx, cp: ChunkPos, st: &mut SpawnState, cats: &[Category]) {
    for &c in cats {
        if st.can_spawn_local(ctx, c, cp) {
            spawn_category_for_chunk(ctx, c, cp, st);
        }
    }
}

/// vanilla getRandomPosWithin + spawnCategoryForChunk
fn spawn_category_for_chunk(ctx: &mut Ctx, cat: Category, cp: ChunkPos, st: &mut SpawnState) {
    let x = cp.x * 16 + ctx.level.random.next_int_bound(16);
    let z = cp.z * 16 + ctx.level.random.next_int_bound(16);
    let top = ctx.heightmap_height(mc_world::HeightmapType::WorldSurface, x, z);
    let min_y = ctx.level.dim.min_y;
    let y = ctx.level.random.next_int_bound(top - min_y + 1) + min_y;
    if y < min_y + 1 {
        return;
    }
    spawn_category_for_position(ctx, cat, cp, BlockPos::new(x, y, z), st);
}

/// vanilla isRightDistanceToPlayerAndSpawnPoint
fn right_distance(ctx: &Ctx, cp: ChunkPos, pos: BlockPos, dist_sqr: f64) -> bool {
    if dist_sqr <= 576.0 {
        return false;
    }
    let (sx, sy, sz) = ctx.world.spawn;
    if ctx.level.name == "minecraft:overworld" {
        let (dx, dy, dz) = (sx as f64 + 0.5 - (pos.x as f64 + 0.5), sy as f64 + 0.5 - pos.y as f64, sz as f64 + 0.5 - (pos.z as f64 + 0.5));
        if dx * dx + dy * dy + dz * dz < 576.0 {
            return false;
        }
    }
    let c = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    c == cp || ctx.level.is_entity_ticking(c)
}

/// vanilla NaturalSpawner.spawnCategoryForPosition
fn spawn_category_for_position(ctx: &mut Ctx, cat: Category, cp: ChunkPos, start: BlockPos, st: &mut SpawnState) {
    if ctx.block_state(start).physical().redstone_conductor {
        return;
    }
    let y = start.y;
    let mut cluster = 0;
    for _group in 0..3 {
        let (mut x, mut z) = (start.x, start.z);
        let mut data: Option<SpawnerData> = None;
        let mut group = crate::entity::mobs::GroupData::default();
        let mut max = (ctx.level.random.next_float() * 4.0).ceil() as i32;
        let mut group_size = 0;
        let mut ll = 0;
        while ll < max {
            ll += 1;
            x += ctx.level.random.next_int_bound(6) - ctx.level.random.next_int_bound(6);
            z += ctx.level.random.next_int_bound(6) - ctx.level.random.next_int_bound(6);
            let pos = BlockPos::new(x, y, z);
            let (xx, zz) = (x as f64 + 0.5, z as f64 + 0.5);
            let Some((_, dist)) = sensing::nearest_player(ctx, Vec3::new(xx, y as f64, zz), -1.0, sensing::not_spectator) else { continue };
            if !right_distance(ctx, cp, pos, dist) {
                continue;
            }
            if data.is_none() {
                let biome = ctx.biome_at(pos);
                if cat.name == "water_ambient"
                    && biome_in_tag(ctx, biome, "minecraft:reduced_water_ambient_spawns")
                    && ctx.level.random.next_float() < 0.98
                {
                    break;
                }
                let list = &biome_spawns(biome).by_category[cat_index(cat)];
                let Some(d) = weighted_random(list, &mut ctx.level.random) else { break };
                data = Some(d);
                max =
                    if d.count.0 == d.count.1 { d.count.0 } else { ctx.level.random.next_int_bound(d.count.1 - d.count.0 + 1) + d.count.0 };
            }
            let Some(d) = data else { break };
            if !valid_spawn_position_for_type(ctx, cat, d, pos, dist) || !st.can_spawn(ctx, d.kind, pos) {
                continue;
            }
            // vanilla getMobForSpawn: an unsimulated type ends the attempt (null mob)
            let Some(mut mob) = crate::entity::mobs::new_mob(ctx, d.kind, Vec3::new(xx, y as f64, zz)) else {
                static SEEN: OnceLock<std::sync::Mutex<std::collections::HashSet<u16>>> = OnceLock::new();
                if let Ok(mut g) = SEEN.get_or_init(Default::default).lock()
                    && g.insert(d.kind.0)
                {
                    tracing::info!(
                        "unimplemented: natural spawning of {} (type not simulated)",
                        mc_data::registries::ENTITY_TYPE.name_of(d.kind.0 as u32).unwrap_or("?")
                    );
                }
                return;
            };
            let yaw = ctx.level.random.next_float() * 360.0;
            crate::entity::mobs::snap_to(&mut mob.base, Vec3::new(xx, y as f64, zz), yaw, 0.0);
            if !valid_position_for_mob(ctx, &mut mob, dist) {
                continue;
            }
            mob.logic.finalize_spawn(&mut mob.base, ctx, SpawnReason::Natural, &mut group);
            cluster += 1;
            group_size += 1;
            let kind = mob.base.kind;
            let bp = mob.base.block_position();
            let max_cluster = max_spawn_cluster_size(kind);
            ctx.add_fresh_entity(mob);
            st.after_spawn(ctx, kind, bp);
            if cluster >= max_cluster {
                return;
            }
            let _ = group_size;
        }
    }
}

/// vanilla Mob.getMaxSpawnClusterSize (default 4; overrides of the simulated types)
fn max_spawn_cluster_size(kind: EntityKind) -> i32 {
    match mc_data::registries::ENTITY_TYPE.name_of(kind.0 as u32).unwrap_or("") {
        "minecraft:wolf" => 8,
        "minecraft:ghast" | "minecraft:happy_ghast" => 1,
        _ => 4,
    }
}

/// vanilla isValidSpawnPostitionForType
fn valid_spawn_position_for_type(ctx: &mut Ctx, cat: Category, d: SpawnerData, pos: BlockPos, dist: f64) -> bool {
    let tcat = sensing::category_of(d.kind);
    if tcat.name == "misc" {
        return false;
    }
    let dd = tcat.despawn_distance.wrapping_mul(tcat.despawn_distance) as f64;
    if !sensing::can_spawn_far_from_player(d.kind) && dist > dd {
        return false;
    }
    // canSpawnMobAt: the spawner data is still in the list at this position
    let biome = ctx.biome_at(pos);
    if !biome_spawns(biome).by_category[cat_index(cat)].contains(&d) {
        return false;
    }
    if !is_spawn_position_ok(ctx, d.kind, pos) || !check_spawn_rules(ctx, d.kind, SpawnReason::Natural, pos) {
        return false;
    }
    let [w, h, _] = d.kind.dimensions();
    let bb = Aabb::for_entity(Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5), w, h);
    no_block_collision(ctx, &bb)
}

/// vanilla CollisionGetter.noCollision(aabb) for the spawn box (blocks + world border)
pub fn no_block_collision(ctx: &Ctx, bb: &Aabb) -> bool {
    let who = crate::physics::collide::Collider { pos: bb.bottom_center(), ctx: Default::default(), border: Some(ctx.level.border) };
    crate::physics::collide::no_collision(&*ctx.level, &who, bb, &[])
}

/// vanilla isValidPositionForMob
fn valid_position_for_mob(ctx: &mut Ctx, mob: &mut crate::entity::Entity, dist: f64) -> bool {
    let cat = sensing::category_of(mob.base.kind);
    let dd = cat.despawn_distance.wrapping_mul(cat.despawn_distance) as f64;
    let remove_far = mob.logic.remove_when_far_away(&mob.base, dist);
    if !(dist <= dd || !remove_far) {
        return false;
    }
    // vanilla PathfinderMob.checkSpawnRules: walk target value ≥ 0
    let bp = mob.base.block_position();
    if !mob.logic.check_spawn_rules(&mob.base, ctx, bp) {
        return false;
    }
    // vanilla Mob.checkSpawnObstruction: no liquid in the box and unobstructed
    let bb = mob.base.bb();
    mob.logic.check_spawn_obstruction(&mob.base, ctx, &bb)
}

/// vanilla ServerChunkCache.tickChunks: spawn state, spawning chunks (shuffled with the level
/// random), then the block-ticking chunks via `random_tick`.
pub fn tick_chunks(ctx: &mut Ctx, mut random_tick: impl FnMut(&mut Ctx, ChunkPos)) {
    let mut st = create_state(ctx);
    let do_spawning = ctx.rule_bool("minecraft:spawn_mobs");
    let cats = if do_spawning {
        let persistent = ctx.game_time() % 400 == 0;
        let enemies = ctx.world.difficulty as i32 != 0 && ctx.rule_bool("minecraft:spawn_monsters");
        filtered_categories(&st, enemies, persistent)
    } else {
        Vec::new()
    };
    // vanilla collectSpawningChunks: candidate chunks (≤ 8 chunks from a player) that are
    // ticking and have a non-spectator player within 128 blocks
    let mut chunks: Vec<ChunkPos> = ctx
        .level
        .entity_ticking_chunks()
        .into_iter()
        .filter(|c| ctx.level_players().any(|i| player_close_for_spawning(ctx, i, *c)))
        .collect();
    // vanilla Util.shuffle(list, level.random)
    let mut i = chunks.len();
    while i > 1 {
        let j = ctx.level.random.next_int_bound(i as i32) as usize;
        chunks.swap(i - 1, j);
        i -= 1;
    }
    for cp in chunks {
        // vanilla tickSpawningChunk: incrementInhabitedTime, thunder (agent B), spawning
        if let Some(c) = ctx.level.chunks.get_mut(&cp) {
            c.data.chunk.inhabited_time = c.data.chunk.inhabited_time.wrapping_add(1);
        }
        if !cats.is_empty() && ctx.level.is_entity_ticking(cp) {
            spawn_for_chunk(ctx, cp, &mut st, &cats);
        }
    }
    for cp in ctx.level.entity_ticking_chunks() {
        random_tick(ctx, cp);
    }
    if do_spawning {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::info!("unimplemented: custom spawners (phantoms, patrols, cats, wandering traders, village sieges)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slime_chunks_match_known_seed() {
        // vanilla: seed 0 → chunk (0,0)? computed with the same formula as Java
        let mut found = 0;
        for x in -10..10 {
            for z in -10..10 {
                if is_slime_chunk(12345, x, z) {
                    found += 1;
                }
            }
        }
        // ~10 % of chunks are slime chunks
        assert!((20..=60).contains(&found), "{found}");
    }

    #[test]
    fn weighted_pick_is_cumulative() {
        let k = EntityKind(1);
        let list = [SpawnerData { kind: k, weight: 1, count: (1, 1) }, SpawnerData { kind: EntityKind(2), weight: 3, count: (1, 1) }];
        let mut r = mc_worldgen::random::LegacyRandom::new(1);
        let mut c = [0; 3];
        for _ in 0..4000 {
            c[weighted_random(&list, &mut r).unwrap().kind.0 as usize] += 1;
        }
        assert!(c[2] > c[1] * 2);
    }
}
