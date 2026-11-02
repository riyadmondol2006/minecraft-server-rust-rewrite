//! vanilla: `levelgen.placement` — placement modifiers, `PlacementContext` and the 26.3
//! `FeaturePlacer` (explicit depth-first stack).

use serde_json::Value;

use super::blocks::{self, Dir};
use super::predicate::BlockPredicate;
use super::{FeatureLoader, PlacedFeature};
use crate::density::DfError;
use crate::density::parse::{PResult, int_value};
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::WorldGenRegion;
use crate::valueprov::{HeightProvider, IntProvider, get, opt_bool, type_name};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

pub fn parse_heightmap(v: &Value) -> PResult<Hm> {
    let s = v.as_str().ok_or_else(|| DfError("heightmap must be a string".into()))?;
    Ok(match s {
        "WORLD_SURFACE_WG" => Hm::WorldSurfaceWg,
        "WORLD_SURFACE" => Hm::WorldSurface,
        "OCEAN_FLOOR_WG" => Hm::OceanFloorWg,
        "OCEAN_FLOOR" => Hm::OceanFloor,
        "MOTION_BLOCKING" => Hm::MotionBlocking,
        "MOTION_BLOCKING_NO_LEAVES" => Hm::MotionBlockingNoLeaves,
        o => return err(format!("unknown heightmap {o}")),
    })
}

#[derive(Debug)]
pub enum Placement {
    BlockPredicateFilter(BlockPredicate),
    Rarity(i32),
    RandomChance(f32),
    SurfaceRelativeThreshold { hm: Hm, min: i32, max: i32 },
    SurfaceWaterDepth(i32),
    Biome,
    Count(IntProvider),
    NoiseBasedCount { ratio: i32, factor: f64, offset: f64 },
    NoiseThresholdCount { level: f64, below: i32, above: i32 },
    CountOnEveryLayer(IntProvider),
    Cuboid { xz: IntProvider, y: IntProvider, edges: bool, interior: bool },
    EnvironmentScan { dir: Dir, target: BlockPredicate, allowed: BlockPredicate, max_steps: i32 },
    Heightmap(Hm),
    HeightRange(HeightProvider),
    InSquare,
    Offset(IntProvider, IntProvider, IntProvider),
    RandomlySelected(Vec<Vec<Placement>>),
    Fixed(Vec<(i32, i32, i32)>),
}

impl Placement {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Placement> {
        let t = type_name(v)?;
        Ok(match t.as_str() {
            "minecraft:block_predicate_filter" => Placement::BlockPredicateFilter(BlockPredicate::parse(l, get(v, "predicate")?)?),
            "minecraft:rarity_filter" => {
                let c = int_value(get(v, "chance")?)?;
                if c < 1 {
                    return err("rarity chance must be positive");
                }
                Placement::Rarity(c)
            }
            "minecraft:random_chance" => {
                let c = crate::valueprov::get_f32(v, "chance")?;
                if !(0.0..=1.0).contains(&c) {
                    return err("chance must be in [0, 1]");
                }
                Placement::RandomChance(c)
            }
            "minecraft:surface_relative_threshold_filter" => Placement::SurfaceRelativeThreshold {
                hm: parse_heightmap(get(v, "heightmap")?)?,
                min: crate::valueprov::opt_i32(v, "min_inclusive", i32::MIN)?,
                max: crate::valueprov::opt_i32(v, "max_inclusive", i32::MAX)?,
            },
            "minecraft:surface_water_depth_filter" => Placement::SurfaceWaterDepth(int_value(get(v, "max_water_depth")?)?),
            "minecraft:biome" => Placement::Biome,
            "minecraft:count" => Placement::Count(IntProvider::parse_range(get(v, "count")?, 0, 4096)?),
            "minecraft:noise_based_count" => Placement::NoiseBasedCount {
                ratio: int_value(get(v, "noise_to_count_ratio")?)?,
                factor: get(v, "noise_factor")?.as_f64().ok_or_else(|| DfError("noise_factor".into()))?,
                offset: v.get("noise_offset").and_then(|x| x.as_f64()).unwrap_or(0.0),
            },
            "minecraft:noise_threshold_count" => Placement::NoiseThresholdCount {
                level: get(v, "noise_level")?.as_f64().ok_or_else(|| DfError("noise_level".into()))?,
                below: int_value(get(v, "below_noise")?)?,
                above: int_value(get(v, "above_noise")?)?,
            },
            "minecraft:count_on_every_layer" => Placement::CountOnEveryLayer(IntProvider::parse_range(get(v, "count")?, 0, 256)?),
            "minecraft:cuboid" => Placement::Cuboid {
                xz: IntProvider::parse_range(get(v, "xz_size")?, 1, 16)?,
                y: IntProvider::parse_range(get(v, "y_size")?, 1, 16)?,
                edges: opt_bool(v, "include_edges", true)?,
                interior: opt_bool(v, "include_interior", true)?,
            },
            "minecraft:environment_scan" => {
                let dir = get(v, "direction_of_search")?
                    .as_str()
                    .and_then(Dir::from_name)
                    .ok_or_else(|| DfError("bad direction_of_search".into()))?;
                if dir.is_horizontal() {
                    return err("direction_of_search must be vertical");
                }
                let max_steps = int_value(get(v, "max_steps")?)?;
                if !(1..=32).contains(&max_steps) {
                    return err("max_steps out of range");
                }
                Placement::EnvironmentScan {
                    dir,
                    target: BlockPredicate::parse(l, get(v, "target_condition")?)?,
                    allowed: match v.get("allowed_search_condition") {
                        Some(p) => BlockPredicate::parse(l, p)?,
                        None => BlockPredicate::True,
                    },
                    max_steps,
                }
            }
            "minecraft:heightmap" => Placement::Heightmap(parse_heightmap(get(v, "heightmap")?)?),
            "minecraft:height_range" => Placement::HeightRange(HeightProvider::parse(get(v, "height")?)?),
            "minecraft:in_square" => Placement::InSquare,
            "minecraft:offset" => Placement::Offset(
                IntProvider::parse_range(get(v, "x")?, -16, 16)?,
                IntProvider::parse_range(get(v, "y")?, -16, 16)?,
                IntProvider::parse_range(get(v, "z")?, -16, 16)?,
            ),
            "minecraft:randomly_selected" => {
                let a = get(v, "placements")?.as_array().ok_or_else(|| DfError("placements must be a list".into()))?;
                if a.is_empty() {
                    return err("placements must not be empty");
                }
                // `ExtraCodecs.nonEmptyList(PlacementModifier.CODEC.listOf())` would be a list of
                // lists; vanilla data uses single modifiers, so accept both shapes.
                let mut out = Vec::with_capacity(a.len());
                for e in a {
                    match e {
                        Value::Array(inner) => out.push(inner.iter().map(|x| Placement::parse(l, x)).collect::<PResult<Vec<_>>>()?),
                        _ => out.push(vec![Placement::parse(l, e)?]),
                    }
                }
                Placement::RandomlySelected(out)
            }
            "minecraft:fixed_placement" => {
                let a = get(v, "positions")?.as_array().ok_or_else(|| DfError("positions must be a list".into()))?;
                let mut out = Vec::with_capacity(a.len());
                for p in a {
                    out.push(super::predicate::vec3i(p, 30_000_000)?);
                }
                Placement::Fixed(out)
            }
            other => return err(format!("unknown placement modifier {other}")),
        })
    }

    /// vanilla `PlacementModifier.modify(context, random, origin, output)`.
    pub fn modify(
        &self,
        ctx: &mut PlacementContext,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        o: (i32, i32, i32),
        out: &mut Vec<(i32, i32, i32)>,
    ) {
        let (x, y, z) = o;
        match self {
            Placement::BlockPredicateFilter(p) => {
                if p.test(r, x, y, z) {
                    out.push(o);
                }
            }
            Placement::Rarity(chance) => {
                if rnd.next_float() < 1.0f32 / *chance as f32 {
                    out.push(o);
                }
            }
            Placement::RandomChance(chance) => {
                if rnd.next_float() < *chance {
                    out.push(o);
                }
            }
            Placement::SurfaceRelativeThreshold { hm, min, max } => {
                let surface = r.height(*hm, x, z) as i64;
                if surface + *min as i64 <= y as i64 && y as i64 <= surface + *max as i64 {
                    out.push(o);
                }
            }
            Placement::SurfaceWaterDepth(max) => {
                let ocean = r.height(Hm::OceanFloor, x, z);
                let surface = r.height(Hm::WorldSurface, x, z);
                if surface - ocean <= *max {
                    out.push(o);
                }
            }
            Placement::Biome => {
                // vanilla BiomeFilter: the biome at the position must list the top feature.
                let Some(top) = ctx.top_feature else { return };
                let b = r.biome(x, y, z);
                if r.feature_data().biome_has_feature(b, top) {
                    out.push(o);
                }
            }
            Placement::Count(c) => {
                let n = c.sample(rnd);
                for _ in 0..n {
                    out.push(o);
                }
            }
            Placement::NoiseBasedCount { ratio, factor, offset } => {
                let noise = r.feature_data().biome_info_noise.get2(x as f64 / factor, z as f64 / factor) as f64;
                let n = ((noise + offset) * *ratio as f64).ceil() as i32;
                for _ in 0..n {
                    out.push(o);
                }
            }
            Placement::NoiseThresholdCount { level, below, above } => {
                let noise = r.feature_data().biome_info_noise.get2(x as f64 / 200.0, z as f64 / 200.0) as f64;
                let n = if noise < *level { *below } else { *above };
                for _ in 0..n {
                    out.push(o);
                }
            }
            Placement::CountOnEveryLayer(count) => {
                let mut layer = 0;
                loop {
                    let mut found = false;
                    let mut i = 0;
                    // vanilla re-samples the count provider on every loop test.
                    while i < count.sample(rnd) {
                        let px = rnd.next_int_bound(16) + x;
                        let pz = rnd.next_int_bound(16) + z;
                        let start = r.height(Hm::MotionBlocking, px, pz);
                        let py = find_on_ground_y(r, px, start, pz, layer);
                        if py != i32::MAX {
                            out.push((px, py, pz));
                            found = true;
                        }
                        i += 1;
                    }
                    layer += 1;
                    if !found {
                        break;
                    }
                }
            }
            Placement::Cuboid { xz, y: ys, edges, interior } => {
                let height = ys.sample(rnd);
                let width = xz.sample(rnd);
                let length = xz.sample(rnd);
                for dx in 0..=width {
                    for dy in 0..=height {
                        for dz in 0..=length {
                            let ex = dx == 0 || dx == width;
                            let ey = dy == 0 || dy == height;
                            let ez = dz == 0 || dz == length;
                            if (*edges || !ex || !ey) && (*edges || !ez || !ey) && (*edges || !ex || !ez) && (*interior || ex || ey || ez) {
                                out.push((x + dx, y + dy, z + dz));
                            }
                        }
                    }
                }
            }
            Placement::EnvironmentScan { dir, target, allowed, max_steps } => {
                let (mut px, mut py, mut pz) = o;
                if !allowed.test(r, px, py, pz) {
                    return;
                }
                let step = dir.step();
                for _ in 0..*max_steps {
                    if target.test(r, px, py, pz) {
                        out.push((px, py, pz));
                        return;
                    }
                    px += step.0;
                    py += step.1;
                    pz += step.2;
                    if r.is_outside_build_height(py) {
                        return;
                    }
                    if !allowed.test(r, px, py, pz) {
                        break;
                    }
                }
                if target.test(r, px, py, pz) {
                    out.push((px, py, pz));
                }
            }
            Placement::Heightmap(hm) => {
                let h = r.height(*hm, x, z);
                if h > r.min_y() {
                    out.push((x, h, z));
                }
            }
            Placement::HeightRange(h) => {
                let ctx2 = r.gen_context();
                out.push((x, h.sample(rnd, &ctx2), z));
            }
            Placement::InSquare => {
                let px = rnd.next_int_bound(16) + x;
                let pz = rnd.next_int_bound(16) + z;
                out.push((px, y, pz));
            }
            Placement::Offset(ox, oy, oz) => {
                let a = ox.sample(rnd);
                let b = oy.sample(rnd);
                let c = oz.sample(rnd);
                out.push((x + a, y + b, z + c));
            }
            Placement::RandomlySelected(list) => {
                let i = rnd.next_int_bound(list.len() as i32) as usize;
                // A single modifier (vanilla data); nested lists apply their modifiers in turn.
                let mut cur = vec![o];
                for m in &list[i] {
                    let mut next = Vec::new();
                    for p in cur {
                        m.modify(ctx, r, rnd, p, &mut next);
                    }
                    cur = next;
                }
                out.extend(cur);
            }
            Placement::Fixed(list) => {
                let (cx, cz) = (x >> 4, z >> 4);
                for p in list {
                    if p.0 >> 4 == cx && p.2 >> 4 == cz {
                        out.push(*p);
                    }
                }
            }
        }
    }
}

/// vanilla `CountOnEveryLayerPlacement.findOnGroundYPosition`.
fn find_on_ground_y(r: &WorldGenRegion, x: i32, y_start: i32, z: i32, layer: i32) -> i32 {
    let b = blocks::blk();
    let empty = |s: mc_data::BlockState| s.is_air() || s.block() == b.water || s.block() == b.lava;
    let mut current_layer = 0;
    let mut current = r.block(x, y_start, z);
    let mut y = y_start;
    while y > r.min_y() {
        let below = r.block(x, y - 1, z);
        if !empty(below) && empty(current) && below.block() != b.bedrock {
            if current_layer == layer {
                return y - 1 + 1;
            }
            current_layer += 1;
        }
        current = below;
        y -= 1;
    }
    i32::MAX
}

/// vanilla `PlacementContext` (the level is passed separately).
pub struct PlacementContext<'f> {
    pub top_feature: Option<&'f PlacedFeature>,
}

/// vanilla `FeaturePlacer.place`: depth-first application of the modifiers, features placed at
/// each final position in order.
pub fn place(r: &mut WorldGenRegion, pf: &PlacedFeature, rnd: &mut dyn Rng, origin: (i32, i32, i32), biome_check: bool) -> bool {
    let mut ctx = PlacementContext { top_feature: if biome_check { Some(pf) } else { None } };
    if pf.placement.is_empty() {
        return pf.feature.place(r, rnd, origin);
    }
    let mut placed_any = false;
    let mut stack: Vec<((i32, i32, i32), usize)> = vec![(origin, 0)];
    let mut modified: Vec<(i32, i32, i32)> = Vec::new();
    while let Some((pos, i)) = stack.pop() {
        pf.placement[i].modify(&mut ctx, r, rnd, pos, &mut modified);
        let next = i + 1;
        if next < pf.placement.len() {
            for p in modified.iter().rev() {
                stack.push((*p, next));
            }
        } else {
            for p in modified.iter() {
                placed_any |= pf.feature.place(r, rnd, *p);
            }
        }
        modified.clear();
    }
    placed_any
}
