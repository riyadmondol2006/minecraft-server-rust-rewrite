//! vanilla features: `lake`, `spring_feature`, `freeze_top_layer`, `monster_room`, `geode`;
//! biome freezing/snowing helpers (`Biome.shouldFreeze` / `shouldSnow`).

use std::sync::Arc;

use mc_data::BlockState;
use serde_json::Value;

use super::blocks::{self, Dir, FluidKind, T, blk};
use super::predicate::{BlockList, BlockPredicate};
use super::provider::Provider;
use super::survive::can_survive;
use super::{FeatureImpl, FeatureLoader};
use crate::density::DfError;
use crate::density::parse::{PResult, int_value};
use crate::noise::Noise;
use crate::proto::Hm;
use crate::random::{LegacyRandom, RandomSource, Rng};
use crate::region::{UPDATE_CLIENTS, WorldGenRegion};
use crate::valueprov::{IntProvider, get, opt_bool, opt_i32};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// vanilla `Biome.warmEnoughToRain(pos, seaLevel)` for an internal biome index.
fn warm_enough_to_rain(r: &WorldGenRegion, biome: u16, x: i32, y: i32, z: i32) -> bool {
    let c = r.core.biomes.climate(biome);
    r.feature_data().temperature.temperature(c, x, y, z, r.sea_level()) >= 0.15
}

/// vanilla `Biome.shouldFreeze(level, pos, checkNeighbors)` (block light is 0 while decorating).
pub fn should_freeze(r: &WorldGenRegion, biome: u16, x: i32, y: i32, z: i32, check_neighbors: bool) -> bool {
    if warm_enough_to_rain(r, biome, x, y, z) || r.is_outside_build_height(y) {
        return false;
    }
    let s = r.block(x, y, z);
    // fluidState.is(Fluids.WATER) (source) && block instanceof LiquidBlock
    if s.block() == blk().water && blocks::fluid_is_source(s) {
        if !check_neighbors {
            return true;
        }
        let water_at = |dx: i32, dz: i32| blocks::fluid_kind(r.block(x + dx, y, z + dz)) == FluidKind::Water;
        let surrounded = water_at(-1, 0) && water_at(1, 0) && water_at(0, -1) && water_at(0, 1);
        return !surrounded;
    }
    false
}

/// vanilla `Biome.shouldSnow(level, pos)`.
pub fn should_snow(r: &WorldGenRegion, biome: u16, x: i32, y: i32, z: i32) -> bool {
    let c = r.core.biomes.climate(biome);
    // getPrecipitationAt == SNOW: has precipitation and cold enough.
    if !c.has_precipitation || warm_enough_to_rain(r, biome, x, y, z) || r.is_outside_build_height(y) {
        return false;
    }
    let s = r.block(x, y, z);
    (s.is_air() || s.block() == blk().snow) && can_survive(r, blk().snow.default_state(), x, y, z)
}

// ---------------------------------------------------------------- lake

pub struct Lake {
    fluid: Arc<Provider>,
    barrier: Arc<Provider>,
    can_place: BlockPredicate,
    can_replace_air_or_fluid: BlockPredicate,
    can_replace_barrier: BlockPredicate,
}

impl Lake {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(Lake {
            fluid: l.provider(get(v, "fluid")?)?,
            barrier: l.provider(get(v, "barrier")?)?,
            can_place: BlockPredicate::parse(l, get(v, "can_place_feature")?)?,
            can_replace_air_or_fluid: BlockPredicate::parse(l, get(v, "can_replace_with_air_or_fluid")?)?,
            can_replace_barrier: BlockPredicate::parse(l, get(v, "can_replace_with_barrier")?)?,
        })
    }
}

impl FeatureImpl for Lake {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        if o.1 <= r.min_y() + 4 {
            return false;
        }
        let o = (o.0 - 8, o.1 - 4, o.2 - 8);
        let mut grid = [false; 2048];
        let spots = rnd.next_int_bound(4) + 4;
        for _ in 0..spots {
            let xr = rnd.next_double() * 6.0 + 3.0;
            let yr = rnd.next_double() * 4.0 + 2.0;
            let zr = rnd.next_double() * 6.0 + 3.0;
            let xp = rnd.next_double() * (16.0 - xr - 2.0) + 1.0 + xr / 2.0;
            let yp = rnd.next_double() * (8.0 - yr - 4.0) + 2.0 + yr / 2.0;
            let zp = rnd.next_double() * (16.0 - zr - 2.0) + 1.0 + zr / 2.0;
            for xx in 1..15 {
                for zz in 1..15 {
                    for yy in 1..7 {
                        let xd = (xx as f64 - xp) / (xr / 2.0);
                        let yd = (yy as f64 - yp) / (yr / 2.0);
                        let zd = (zz as f64 - zp) / (zr / 2.0);
                        if xd * xd + yd * yd + zd * zd < 1.0 {
                            grid[((xx * 16 + zz) * 8 + yy) as usize] = true;
                        }
                    }
                }
            }
        }
        let g = |x: i32, z: i32, y: i32| grid[((x * 16 + z) * 8 + y) as usize];
        let edge = |x: i32, z: i32, y: i32| -> bool {
            !g(x, z, y)
                && ((x < 15 && g(x + 1, z, y))
                    || (x > 0 && g(x - 1, z, y))
                    || (z < 15 && g(x, z + 1, y))
                    || (z > 0 && g(x, z - 1, y))
                    || (y < 7 && g(x, z, y + 1))
                    || (y > 0 && g(x, z, y - 1)))
        };
        let fluid = self.fluid.get_state(r, rnd, o.0, o.1, o.2);
        for xx in 0..16 {
            for zz in 0..16 {
                for yy in 0..8 {
                    if edge(xx, zz, yy) {
                        let (px, py, pz) = (o.0 + xx, o.1 + yy, o.2 + zz);
                        let s = r.block(px, py, pz);
                        if yy >= 4 && blocks::is_liquid(s) {
                            return false;
                        }
                        if yy < 4 && !blocks::is_solid(s) && s != fluid {
                            return false;
                        }
                        if !self.can_place.test(r, px, py, pz) {
                            return false;
                        }
                    }
                }
            }
        }
        let cave_air = blk().cave_air.default_state();
        for xx in 0..16 {
            for zz in 0..16 {
                for yy in 0..8 {
                    if g(xx, zz, yy) {
                        let (px, py, pz) = (o.0 + xx, o.1 + yy, o.2 + zz);
                        if self.can_replace_air_or_fluid.test(r, px, py, pz) {
                            let air = yy >= 4;
                            r.set_block(px, py, pz, if air { cave_air } else { fluid }, UPDATE_CLIENTS);
                            if air {
                                r.schedule_block_tick(px, py, pz, blk().cave_air);
                                super::f_patch::mark_above_for_post_processing(r, px, py, pz);
                            }
                        }
                    }
                }
            }
        }
        let barrier = self.barrier.get_state(r, rnd, o.0, o.1, o.2);
        if !barrier.is_air() {
            for xx in 0..16 {
                for zz in 0..16 {
                    for yy in 0..8 {
                        if edge(xx, zz, yy) && (yy < 4 || rnd.next_int_bound(2) != 0) {
                            let (px, py, pz) = (o.0 + xx, o.1 + yy, o.2 + zz);
                            let s = r.block(px, py, pz);
                            if blocks::is_solid(s) && self.can_replace_barrier.test(r, px, py, pz) {
                                r.set_block(px, py, pz, barrier, UPDATE_CLIENTS);
                                super::f_patch::mark_above_for_post_processing(r, px, py, pz);
                            }
                        }
                    }
                }
            }
        }
        if blocks::fluid_kind(fluid) == FluidKind::Water {
            let ice = blk().ice.default_state();
            for xx in 0..16 {
                for zz in 0..16 {
                    let (px, py, pz) = (o.0 + xx, o.1 + 4, o.2 + zz);
                    let b = r.biome(px, py, pz);
                    if should_freeze(r, b, px, py, pz, false) && self.can_replace_air_or_fluid.test(r, px, py, pz) {
                        r.set_block(px, py, pz, ice, UPDATE_CLIENTS);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- spring

pub struct Spring {
    /// The legacy block of the fluid state (`createLegacyBlock`) and its fluid id.
    block: BlockState,
    fluid: &'static str,
    requires_block_below: bool,
    rock_count: i32,
    hole_count: i32,
    valid: BlockList,
}

impl Spring {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let st = get(v, "state")?;
        let id =
            st.get("id").or_else(|| st.get("Name")).and_then(|x| x.as_str()).ok_or_else(|| DfError("fluid state needs an id".into()))?;
        let (block, fluid) = match crate::density::parse::normalize_id(id).as_str() {
            // A source fluid's legacy block is level 0 regardless of `falling`.
            "minecraft:water" => (blk().water.default_state(), "minecraft:water"),
            "minecraft:lava" => (blk().lava.default_state(), "minecraft:lava"),
            o => return err(format!("unsupported spring fluid {o}")),
        };
        Ok(Spring {
            block: blocks::set_int(block, "level", 0),
            fluid,
            requires_block_below: opt_bool(v, "requires_block_below", true)?,
            rock_count: opt_i32(v, "rock_count", 4)?,
            hole_count: opt_i32(v, "hole_count", 1)?,
            valid: l.block_list(get(v, "valid_blocks")?)?,
        })
    }
}

impl FeatureImpl for Spring {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let (x, y, z) = o;
        let is_valid = |s: BlockState| self.valid.contains(s.block());
        if !is_valid(r.block(x, y + 1, z)) {
            return false;
        }
        if self.requires_block_below && !is_valid(r.block(x, y - 1, z)) {
            return false;
        }
        let cur = r.block(x, y, z);
        if !cur.is_air() && !is_valid(cur) {
            return false;
        }
        let around = [(-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1), (0, -1, 0)];
        let rock = around.iter().filter(|d| is_valid(r.block(x + d.0, y + d.1, z + d.2))).count() as i32;
        let hole = around.iter().filter(|d| r.is_empty_block(x + d.0, y + d.1, z + d.2)).count() as i32;
        if rock == self.rock_count && hole == self.hole_count {
            r.set_block(x, y, z, self.block, UPDATE_CLIENTS);
            r.schedule_fluid_tick(x, y, z, self.fluid);
            return true;
        }
        false
    }
}

// ---------------------------------------------------------------- freeze top layer

pub struct FreezeTopLayer;

impl FeatureImpl for FreezeTopLayer {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let b = blk();
        let ice = b.ice.default_state();
        let snow = b.snow.default_state();
        for dx in 0..16 {
            for dz in 0..16 {
                let (x, z) = (o.0 + dx, o.2 + dz);
                let y = r.height(Hm::MotionBlocking, x, z);
                let biome = r.biome(x, y, z);
                if should_freeze(r, biome, x, y - 1, z, false) {
                    r.set_block(x, y - 1, z, ice, UPDATE_CLIENTS);
                }
                if should_snow(r, biome, x, y, z) {
                    r.set_block(x, y, z, snow, UPDATE_CLIENTS);
                    let below = r.block(x, y - 1, z);
                    if below.get("snowy").is_some() {
                        r.set_block(x, y - 1, z, blocks::set_bool(below, "snowy", true), UPDATE_CLIENTS);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- monster room

pub struct MonsterRoom;

/// vanilla `StructurePiece.reorient` (chest facing from solid neighbours).
pub fn reorient_chest(r: &WorldGenRegion, x: i32, y: i32, z: i32, s: BlockState) -> BlockState {
    let mut solid: Option<Dir> = None;
    for d in Dir::HORIZONTAL {
        let (dx, _, dz) = d.step();
        let n = r.block(x + dx, y, z + dz);
        if n.block() == blk().chest {
            return s;
        }
        if blocks::is_solid_render(n) {
            if solid.is_some() {
                solid = None;
                break;
            }
            solid = Some(d);
        }
    }
    if let Some(d) = solid {
        return blocks::set(s, "facing", d.opposite().name());
    }
    let mut lock = Dir::from_name(s.get("facing").unwrap_or("north")).unwrap_or(Dir::North);
    let solid_at = |d: Dir| {
        let (dx, _, dz) = d.step();
        blocks::is_solid_render(r.block(x + dx, y, z + dz))
    };
    if solid_at(lock) {
        lock = lock.opposite();
    }
    if solid_at(lock) {
        lock = lock.clockwise();
    }
    if solid_at(lock) {
        lock = lock.opposite();
    }
    blocks::set(s, "facing", lock.name())
}

/// `Feature.safeSetBlock(level, pos, state, !FEATURES_CANNOT_REPLACE)`.
fn safe_set(r: &mut WorldGenRegion, x: i32, y: i32, z: i32, s: BlockState) {
    if !r.tags().is(r.block(x, y, z), T::FeaturesCannotReplace) {
        r.set_block(x, y, z, s, UPDATE_CLIENTS);
    }
}

/// vanilla `RandomizableContainer.setBlockEntityLootTable`.
pub fn set_loot_table(r: &mut WorldGenRegion, rnd: &mut dyn Rng, x: i32, y: i32, z: i32, table: &str) {
    let Some(be) = r.block_entity_mut(x, y, z) else { return };
    if !is_randomizable_container(be.id) {
        return;
    }
    be.loot_table = Some(table.to_string());
    be.loot_table_seed = rnd.next_long();
}

fn is_randomizable_container(id: Option<&str>) -> bool {
    matches!(
        id,
        Some(
            "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "minecraft:dispenser"
                | "minecraft:dropper"
                | "minecraft:hopper"
                | "minecraft:shulker_box"
                | "minecraft:decorated_pot"
        )
    )
}

impl FeatureImpl for MonsterRoom {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let b = blk();
        let xr = rnd.next_int_bound(2) + 2;
        let (min_x, max_x) = (-xr - 1, xr + 1);
        let zr = rnd.next_int_bound(2) + 2;
        let (min_z, max_z) = (-zr - 1, zr + 1);
        let mut holes = 0;
        for dx in min_x..=max_x {
            for dy in -1..=4 {
                for dz in min_z..=max_z {
                    let (x, y, z) = (o.0 + dx, o.1 + dy, o.2 + dz);
                    let solid = blocks::is_solid(r.block(x, y, z));
                    if (dy == -1 || dy == 4) && !solid {
                        return false;
                    }
                    if (dx == min_x || dx == max_x || dz == min_z || dz == max_z)
                        && dy == 0
                        && r.is_empty_block(x, y, z)
                        && r.is_empty_block(x, y + 1, z)
                    {
                        holes += 1;
                    }
                }
            }
        }
        if !(1..=5).contains(&holes) {
            return false;
        }
        let cave_air = b.cave_air.default_state();
        for dx in min_x..=max_x {
            let mut dy = 3;
            while dy >= -1 {
                for dz in min_z..=max_z {
                    let (x, y, z) = (o.0 + dx, o.1 + dy, o.2 + dz);
                    let wall = r.block(x, y, z);
                    if dx == min_x || dy == -1 || dz == min_z || dx == max_x || dy == 4 || dz == max_z {
                        if y >= r.min_y() && !blocks::is_solid(r.block(x, y - 1, z)) {
                            r.set_block(x, y, z, cave_air, UPDATE_CLIENTS);
                        } else if blocks::is_solid(wall) && wall.block() != b.chest {
                            if dy == -1 && rnd.next_int_bound(4) != 0 {
                                safe_set(r, x, y, z, b.mossy_cobblestone.default_state());
                            } else {
                                safe_set(r, x, y, z, b.cobblestone.default_state());
                            }
                        }
                    } else if wall.block() != b.chest && wall.block() != b.spawner {
                        safe_set(r, x, y, z, cave_air);
                    }
                }
                dy -= 1;
            }
        }
        for _ in 0..2 {
            for _ in 0..3 {
                let xc = o.0 + rnd.next_int_bound(xr * 2 + 1) - xr;
                let yc = o.1;
                let zc = o.2 + rnd.next_int_bound(zr * 2 + 1) - zr;
                if r.is_empty_block(xc, yc, zc) {
                    let walls = Dir::HORIZONTAL
                        .iter()
                        .filter(|d| {
                            let (dx, _, dz) = d.step();
                            blocks::is_solid(r.block(xc + dx, yc, zc + dz))
                        })
                        .count();
                    if walls == 1 {
                        let chest = reorient_chest(r, xc, yc, zc, b.chest.default_state());
                        safe_set(r, xc, yc, zc, chest);
                        set_loot_table(r, rnd, xc, yc, zc, "minecraft:chests/simple_dungeon");
                        break;
                    }
                }
            }
        }
        safe_set(r, o.0, o.1, o.2, b.spawner.default_state());
        const MOBS: [&str; 4] = ["minecraft:skeleton", "minecraft:zombie", "minecraft:zombie", "minecraft:spider"];
        if let Some(be) = r.block_entity_mut(o.0, o.1, o.2)
            && be.id == Some("minecraft:mob_spawner")
        {
            let mob = MOBS[rnd.next_int_bound(4) as usize];
            be.spawner_entity = Some(mob.to_string());
        }
        true
    }
}

// ---------------------------------------------------------------- geode

pub struct Geode {
    filling: Arc<Provider>,
    inner: Arc<Provider>,
    alternate_inner: Arc<Provider>,
    middle: Arc<Provider>,
    outer: Arc<Provider>,
    inner_placements: Vec<BlockState>,
    cannot_replace: BlockList,
    invalid: BlockList,
    filling_l: f64,
    inner_l: f64,
    middle_l: f64,
    outer_l: f64,
    generate_crack_chance: f64,
    base_crack_size: f64,
    crack_point_offset: i32,
    use_potential_placements_chance: f64,
    use_alternate_layer0_chance: f64,
    placements_require_layer0_alternate: bool,
    outer_wall_distance: IntProvider,
    distribution_points: IntProvider,
    point_offset: IntProvider,
    min_gen_offset: i32,
    max_gen_offset: i32,
    noise_multiplier: f64,
    invalid_blocks_threshold: i32,
    noise_def: crate::noise::NormalNoiseDef,
}

fn opt_f64(v: &Value, key: &str, default: f64, min: f64, max: f64) -> PResult<f64> {
    let d = match v.get(key) {
        Some(x) => x.as_f64().ok_or_else(|| DfError(format!("{key} must be a number")))?,
        None => default,
    };
    if !(min..=max).contains(&d) {
        return err(format!("{key} out of range"));
    }
    Ok(d)
}

impl Geode {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let b = get(v, "blocks")?;
        let layers = v.get("layers").cloned().unwrap_or(Value::Object(Default::default()));
        let crack = v.get("crack").cloned().unwrap_or(Value::Object(Default::default()));
        let placements = get(b, "inner_placements")?.as_array().ok_or_else(|| DfError("inner_placements must be a list".into()))?;
        if placements.is_empty() {
            return err("inner_placements must not be empty");
        }
        let opt_int = |v: &Value, key: &str, default: IntProvider, min: i32, max: i32| -> PResult<IntProvider> {
            match v.get(key) {
                Some(x) => IntProvider::parse_range(x, min, max),
                None => Ok(default),
            }
        };
        Ok(Geode {
            filling: l.provider(get(b, "filling_provider")?)?,
            inner: l.provider(get(b, "inner_layer_provider")?)?,
            alternate_inner: l.provider(get(b, "alternate_inner_layer_provider")?)?,
            middle: l.provider(get(b, "middle_layer_provider")?)?,
            outer: l.provider(get(b, "outer_layer_provider")?)?,
            inner_placements: placements.iter().map(|x| l.block_state(x)).collect::<PResult<Vec<_>>>()?,
            cannot_replace: l.block_list(get(b, "cannot_replace")?)?,
            invalid: l.block_list(get(b, "invalid_blocks")?)?,
            filling_l: opt_f64(&layers, "filling", 1.7, 0.01, 50.0)?,
            inner_l: opt_f64(&layers, "inner_layer", 2.2, 0.01, 50.0)?,
            middle_l: opt_f64(&layers, "middle_layer", 3.2, 0.01, 50.0)?,
            outer_l: opt_f64(&layers, "outer_layer", 4.2, 0.01, 50.0)?,
            generate_crack_chance: opt_f64(&crack, "generate_crack_chance", 1.0, 0.0, 1.0)?,
            base_crack_size: opt_f64(&crack, "base_crack_size", 2.0, 0.0, 5.0)?,
            crack_point_offset: opt_i32(&crack, "crack_point_offset", 2)?,
            use_potential_placements_chance: opt_f64(v, "use_potential_placements_chance", 0.35, 0.0, 1.0)?,
            use_alternate_layer0_chance: opt_f64(v, "use_alternate_layer0_chance", 0.0, 0.0, 1.0)?,
            placements_require_layer0_alternate: opt_bool(v, "placements_require_layer0_alternate", true)?,
            outer_wall_distance: opt_int(v, "outer_wall_distance", IntProvider::Uniform(4, 5), 1, 20)?,
            distribution_points: opt_int(v, "distribution_points", IntProvider::Uniform(3, 4), 1, 20)?,
            point_offset: opt_int(v, "point_offset", IntProvider::Uniform(1, 2), 0, 10)?,
            min_gen_offset: opt_i32(v, "min_gen_offset", -16)?,
            max_gen_offset: opt_i32(v, "max_gen_offset", 16)?,
            noise_multiplier: opt_f64(v, "noise_multiplier", 0.05, 0.0, 1.0)?,
            invalid_blocks_threshold: int_value(get(v, "invalid_blocks_threshold")?)?,
            noise_def: crate::noise::create_parity(-4, &[1.0]).map_err(DfError)?,
        })
    }
}

/// vanilla `BuddingAmethystBlock.canClusterGrowAtState`.
fn can_cluster_grow_at(s: BlockState) -> bool {
    s.is_air() || (s.block() == blk().water && blocks::fluid_amount(s) == 8)
}

impl FeatureImpl for Geode {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let mut points: Vec<((i32, i32, i32), i32)> = Vec::new();
        let num_points = self.distribution_points.sample(rnd);
        let noise: Noise = match self.noise_def.create(&mut RandomSource::Legacy(LegacyRandom::new(r.seed()))) {
            Ok(n) => n,
            Err(_) => return false,
        };
        let mut crack_points: Vec<(i32, i32, i32)> = Vec::new();
        let crack_adj = num_points as f64 / self.outer_wall_distance.max_inclusive() as f64;
        let inner_air = 1.0 / self.filling_l.sqrt();
        let innermost = 1.0 / (self.inner_l + crack_adj).sqrt();
        let inner_crust = 1.0 / (self.middle_l + crack_adj).sqrt();
        let outer_crust = 1.0 / (self.outer_l + crack_adj).sqrt();
        let crack_size = 1.0 / (self.base_crack_size + rnd.next_double() / 2.0 + if num_points > 3 { crack_adj } else { 0.0 }).sqrt();
        let should_crack = (rnd.next_float() as f64) < self.generate_crack_chance;
        let mut invalid = 0;
        for _ in 0..num_points {
            let x = self.outer_wall_distance.sample(rnd);
            let y = self.outer_wall_distance.sample(rnd);
            let z = self.outer_wall_distance.sample(rnd);
            let p = (o.0 + x, o.1 + y, o.2 + z);
            let s = r.block(p.0, p.1, p.2);
            if s.is_air() || self.invalid.contains(s.block()) {
                invalid += 1;
                if invalid > self.invalid_blocks_threshold {
                    return false;
                }
            }
            points.push((p, self.point_offset.sample(rnd)));
        }
        if should_crack {
            let idx = rnd.next_int_bound(4);
            let c = num_points * 2 + 1;
            let (cx, cz) = match idx {
                0 => (c, 0),
                1 => (0, c),
                2 => (c, c),
                _ => (0, 0),
            };
            for dy in [7, 5, 1] {
                crack_points.push((o.0 + cx, o.1 + dy, o.2 + cz));
            }
        }
        let mut potential: Vec<(i32, i32, i32)> = Vec::new();
        let dist_sqr = |a: (i32, i32, i32), b: (i32, i32, i32)| -> f64 {
            let dx = (a.0 - b.0) as f64;
            let dy = (a.1 - b.1) as f64;
            let dz = (a.2 - b.2) as f64;
            dx * dx + dy * dy + dz * dz
        };
        let (lo, hi) = (self.min_gen_offset, self.max_gen_offset);
        for pz in o.2 + lo..=o.2 + hi {
            for py in o.1 + lo..=o.1 + hi {
                for px in o.0 + lo..=o.0 + hi {
                    let p = (px, py, pz);
                    let noise_offset = noise.get(px as f64, py as f64, pz as f64) as f64 * self.noise_multiplier;
                    let mut shell = 0.0f64;
                    for (q, off) in &points {
                        shell += 1.0 / (dist_sqr(p, *q) + *off as f64).sqrt() + noise_offset;
                    }
                    if shell < outer_crust {
                        continue;
                    }
                    let can_replace = |r: &WorldGenRegion| !self.cannot_replace.contains(r.block(px, py, pz).block());
                    if shell >= inner_air {
                        let s = self.filling.get_state(r, rnd, px, py, pz);
                        if can_replace(r) {
                            r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                        }
                    } else {
                        let mut crack = 0.0f64;
                        for q in &crack_points {
                            crack += 1.0 / (dist_sqr(p, *q) + self.crack_point_offset as f64).sqrt() + noise_offset;
                        }
                        if should_crack && crack >= crack_size {
                            if can_replace(r) {
                                r.set_block(px, py, pz, BlockState::AIR, UPDATE_CLIENTS);
                            }
                            for d in Dir::ALL {
                                let (dx, dy, dz) = d.step();
                                let a = r.block(px + dx, py + dy, pz + dz);
                                let f = a.fluid();
                                if !f.is_empty() {
                                    let fluid: &'static str = f.kind;
                                    r.schedule_fluid_tick(px + dx, py + dy, pz + dz, fluid);
                                }
                            }
                        } else if shell >= innermost {
                            let alt = (rnd.next_float() as f64) < self.use_alternate_layer0_chance;
                            let s = if alt {
                                self.alternate_inner.get_state(r, rnd, px, py, pz)
                            } else {
                                self.inner.get_state(r, rnd, px, py, pz)
                            };
                            if can_replace(r) {
                                r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                            }
                            if (!self.placements_require_layer0_alternate || alt)
                                && (rnd.next_float() as f64) < self.use_potential_placements_chance
                            {
                                potential.push(p);
                            }
                        } else if shell >= inner_crust {
                            let s = self.middle.get_state(r, rnd, px, py, pz);
                            if can_replace(r) {
                                r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                            }
                        } else if shell >= outer_crust {
                            let s = self.outer.get_state(r, rnd, px, py, pz);
                            if can_replace(r) {
                                r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                            }
                        }
                    }
                }
            }
        }
        for c in potential {
            let mut s = self.inner_placements[rnd.next_int_bound(self.inner_placements.len() as i32) as usize];
            for d in Dir::ALL {
                if s.get("facing").is_some() {
                    s = blocks::set(s, "facing", d.name());
                }
                let (dx, dy, dz) = d.step();
                let (px, py, pz) = (c.0 + dx, c.1 + dy, c.2 + dz);
                let place = r.block(px, py, pz);
                if s.get("waterlogged").is_some() {
                    s = blocks::set_bool(s, "waterlogged", blocks::fluid_is_source(place));
                }
                if can_cluster_grow_at(place) {
                    if !self.cannot_replace.contains(place.block()) {
                        r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                    }
                    break;
                }
            }
        }
        true
    }
}
