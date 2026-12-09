//! vanilla 26.3 material system (formerly surface rules): `MaterialRule`s, `MaterialCondition`s,
//! `MaterialRuleContext` and `MaterialSystem.buildSurface` (incl. ore veins, eroded badlands
//! pillars, frozen-ocean icebergs and clay bands).

use std::sync::Arc;

use mc_data::{Block, BlockState};
use serde_json::Value;

use crate::biome::{BiomeRegistry, TemperatureNoises};
use crate::density::parse::{Loader, PResult, field, int_value, normalize_id};
use crate::density::{DfArc, DfError, NodeId, NoiseRef, Program, SamplerContext};
use crate::generator::GeneratorCore;
use crate::hash::sha256;
use crate::mth;
use crate::proto::{Hm, ProtoChunk};
use crate::random::{PositionalRandomFactory, RandomSource};
use crate::settings::{NoiseGeneratorSettings, parse_block_state};
use crate::state::StateBuilder;
use crate::tags::resolve_tag;
use crate::terrain::NoiseChunk;
use crate::volume::DensityVolume;

/// vanilla: `VerticalAnchor`.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
    RelativeToSeaLevel(i32),
}

pub(crate) fn parse_anchor(v: &Value) -> PResult<Anchor> {
    let o = v.as_object().ok_or_else(|| DfError("vertical anchor must be an object".into()))?;
    if let Some(x) = o.get("absolute") {
        return Ok(Anchor::Absolute(int_value(x)?));
    }
    if let Some(x) = o.get("above_bottom") {
        return Ok(Anchor::AboveBottom(int_value(x)?));
    }
    if let Some(x) = o.get("below_top") {
        return Ok(Anchor::BelowTop(int_value(x)?));
    }
    if let Some(x) = o.get("relative_to_sea_level") {
        return Ok(Anchor::RelativeToSeaLevel(int_value(x)?));
    }
    Err(DfError("unknown vertical anchor".into()))
}

/// Parsed material condition (references are inlined: vanilla recompiles each occurrence).
#[derive(Clone, Debug)]
pub enum CondDef {
    Biome(Arc<Vec<u16>>),
    NoiseThreshold { noise: NoiseRef, noise_id: u32, min: f64, max: f64, is_3d: bool },
    VerticalGradient { random_name: String, true_at_and_below: Anchor, false_at_and_above: Anchor },
    YAbove { anchor: Anchor, mul: i32, add_stone_depth: bool },
    Water { offset: i32, mul: i32, add_stone_depth: bool },
    Temperature,
    Steep,
    Not(Box<CondDef>),
    Hole,
    AbovePreliminarySurface,
    StoneDepth { offset: i32, add_surface_depth: bool, secondary_depth_range: i32, ceiling: bool },
}

/// Parsed material rule.
#[derive(Clone, Debug)]
pub enum RuleDef {
    Block(BlockState),
    Bandlands,
    Sequence(Vec<RuleDef>),
    Condition(CondDef, Box<RuleDef>),
    OreVein {
        ore: BlockState,
        raw_ore: BlockState,
        filler: BlockState,
        raw_ore_chance: f32,
        density: DfArc,
        richness: DfArc,
        filler_gap: DfArc,
        nodes: [NodeId; 3],
    },
}

/// The root material rule of a noise settings entry.
pub struct MaterialRuleDef(pub RuleDef);

struct RuleParser<'l, 'a> {
    loader: &'l Loader<'a>,
}

impl RuleParser<'_, '_> {
    fn rule(&self, v: &Value, reg: &mut BiomeRegistry, depth: u32) -> PResult<RuleDef> {
        if depth > 256 {
            return Err(DfError("material rule nested too deeply".into()));
        }
        match v {
            Value::String(s) => {
                let r = self.loader.read_json("worldgen/material_rule", s)?;
                self.rule(&r, reg, depth + 1).map_err(|e| DfError(format!("material rule {s}: {}", e.0)))
            }
            Value::Object(_) => {
                let ty = normalize_id(field(v, "type")?.as_str().unwrap_or(""));
                Ok(match ty.as_str() {
                    "minecraft:block" => RuleDef::Block(parse_block_state(field(v, "result_state")?)?),
                    "minecraft:bandlands" => RuleDef::Bandlands,
                    "minecraft:sequence" => {
                        let l = field(v, "sequence")?.as_array().ok_or_else(|| DfError("sequence must be a list".into()))?;
                        if l.is_empty() {
                            return Err(DfError("Need at least 1 rule for a sequence".into()));
                        }
                        let mut out = Vec::with_capacity(l.len());
                        for e in l {
                            out.push(self.rule(e, reg, depth + 1)?);
                        }
                        RuleDef::Sequence(out)
                    }
                    "minecraft:condition" => RuleDef::Condition(
                        self.cond(field(v, "if_true")?, reg, depth + 1)?,
                        Box::new(self.rule(field(v, "then_run")?, reg, depth + 1)?),
                    ),
                    "minecraft:ore_vein" => RuleDef::OreVein {
                        ore: parse_block_state(field(v, "ore_block")?)?,
                        raw_ore: parse_block_state(field(v, "raw_ore_block")?)?,
                        filler: parse_block_state(field(v, "filler_block")?)?,
                        raw_ore_chance: crate::density::parse::float_value(field(v, "raw_ore_chance")?)?,
                        density: self.loader.parse_df(field(v, "density")?, 0)?,
                        richness: self.loader.parse_df(field(v, "richness")?, 0)?,
                        filler_gap: self.loader.parse_df(field(v, "filler_gap")?, 0)?,
                        nodes: [0; 3],
                    },
                    o => return Err(DfError(format!("unknown material rule type {o}"))),
                })
            }
            _ => Err(DfError("expected material rule".into())),
        }
    }

    fn biome_set(&self, v: &Value, reg: &mut BiomeRegistry) -> PResult<Vec<u16>> {
        let mut out = Vec::new();
        let mut add = |name: &str, reg: &mut BiomeRegistry| -> PResult<()> {
            if let Some(t) = name.strip_prefix('#') {
                for b in resolve_tag(self.loader, "worldgen/biome", t)? {
                    let i = reg.intern(&b);
                    if !out.contains(&i) {
                        out.push(i);
                    }
                }
            } else {
                let i = reg.intern(name);
                if !out.contains(&i) {
                    out.push(i);
                }
            }
            Ok(())
        };
        match v {
            Value::String(s) => add(s, reg)?,
            Value::Array(a) => {
                for e in a {
                    add(e.as_str().ok_or_else(|| DfError("biome id expected".into()))?, reg)?;
                }
            }
            _ => return Err(DfError("unsupported biome_is value".into())),
        }
        Ok(out)
    }

    fn cond(&self, v: &Value, reg: &mut BiomeRegistry, depth: u32) -> PResult<CondDef> {
        if depth > 256 {
            return Err(DfError("material condition nested too deeply".into()));
        }
        match v {
            Value::String(s) => {
                let c = self.loader.read_json("worldgen/material_condition", s)?;
                self.cond(&c, reg, depth + 1).map_err(|e| DfError(format!("material condition {s}: {}", e.0)))
            }
            Value::Object(_) => {
                let ty = normalize_id(field(v, "type")?.as_str().unwrap_or(""));
                let int = |k: &str| -> PResult<i32> { int_value(field(v, k)?) };
                let boolean =
                    |k: &str| -> PResult<bool> { field(v, k)?.as_bool().ok_or_else(|| DfError(format!("{k} must be a boolean"))) };
                Ok(match ty.as_str() {
                    "minecraft:biome" => CondDef::Biome(Arc::new(self.biome_set(field(v, "biome_is")?, reg)?)),
                    "minecraft:noise_threshold" => {
                        let key = normalize_id(field(v, "noise")?.as_str().ok_or_else(|| DfError("noise must be an id".into()))?);
                        let def = self.loader.noise(&key)?;
                        CondDef::NoiseThreshold {
                            noise: NoiseRef { key: key.into(), def },
                            noise_id: 0,
                            min: field(v, "min_threshold")?.as_f64().ok_or_else(|| DfError("min_threshold".into()))?,
                            max: field(v, "max_threshold")?.as_f64().ok_or_else(|| DfError("max_threshold".into()))?,
                            is_3d: v.get("is_3d").and_then(|b| b.as_bool()).unwrap_or(false),
                        }
                    }
                    "minecraft:vertical_gradient" => CondDef::VerticalGradient {
                        random_name: normalize_id(field(v, "random_name")?.as_str().unwrap_or("")),
                        true_at_and_below: parse_anchor(field(v, "true_at_and_below")?)?,
                        false_at_and_above: parse_anchor(field(v, "false_at_and_above")?)?,
                    },
                    "minecraft:y_above" => CondDef::YAbove {
                        anchor: parse_anchor(field(v, "anchor")?)?,
                        mul: int("surface_depth_multiplier")?,
                        add_stone_depth: boolean("add_stone_depth")?,
                    },
                    "minecraft:water" => CondDef::Water {
                        offset: int("offset")?,
                        mul: int("surface_depth_multiplier")?,
                        add_stone_depth: boolean("add_stone_depth")?,
                    },
                    "minecraft:temperature" => CondDef::Temperature,
                    "minecraft:steep" => CondDef::Steep,
                    "minecraft:not" => CondDef::Not(Box::new(self.cond(field(v, "invert")?, reg, depth + 1)?)),
                    "minecraft:hole" => CondDef::Hole,
                    "minecraft:above_preliminary_surface" => CondDef::AbovePreliminarySurface,
                    "minecraft:stone_depth" => CondDef::StoneDepth {
                        offset: int("offset")?,
                        add_surface_depth: boolean("add_surface_depth")?,
                        secondary_depth_range: int("secondary_depth_range")?,
                        ceiling: match field(v, "surface_type")?.as_str() {
                            Some("ceiling") => true,
                            Some("floor") => false,
                            _ => return Err(DfError("surface_type must be floor or ceiling".into())),
                        },
                    },
                    o => return Err(DfError(format!("unknown material condition type {o}"))),
                })
            }
            _ => Err(DfError("expected material condition".into())),
        }
    }
}

impl MaterialRuleDef {
    pub fn parse_root(loader: &Loader, v: &Value, reg: &mut BiomeRegistry) -> PResult<MaterialRuleDef> {
        Ok(MaterialRuleDef(RuleParser { loader }.rule(v, reg, 0)?))
    }
}

fn link_rule(r: &mut RuleDef, b: &mut StateBuilder) -> PResult<()> {
    match r {
        RuleDef::Block(_) | RuleDef::Bandlands => Ok(()),
        RuleDef::Sequence(v) => v.iter_mut().try_for_each(|x| link_rule(x, b)),
        RuleDef::Condition(c, x) => {
            link_cond(c, b)?;
            link_rule(x, b)
        }
        RuleDef::OreVein { density, richness, filler_gap, nodes, .. } => {
            *nodes = [b.sampler(density)?, b.sampler(richness)?, b.sampler(filler_gap)?];
            Ok(())
        }
    }
}

fn link_cond(c: &mut CondDef, b: &mut StateBuilder) -> PResult<()> {
    match c {
        CondDef::NoiseThreshold { noise, noise_id, .. } => {
            *noise_id = b.noise(noise)?;
            Ok(())
        }
        CondDef::Not(x) => link_cond(x, b),
        _ => Ok(()),
    }
}

/// vanilla: `MaterialSystem` (seed-dependent noises and clay bands).
pub struct MaterialSystem {
    rule: RuleDef,
    default_block: BlockState,
    sea_level: i32,
    clay_bands: [BlockState; 192],
    noises: SurfaceNoises,
    noise_random: PositionalRandomFactory,
    temperature: TemperatureNoises,
    zoom_seed: i64,
    b: SurfaceBlocks,
}

struct SurfaceNoises {
    clay_bands_offset: u32,
    surface: u32,
    surface_secondary: u32,
    badlands_pillar: u32,
    badlands_pillar_roof: u32,
    badlands_surface: u32,
    iceberg_pillar: u32,
    iceberg_pillar_roof: u32,
    iceberg_surface: u32,
}

#[derive(Clone, Copy)]
struct SurfaceBlocks {
    water: Block,
    packed_ice: BlockState,
    snow_block: BlockState,
    eroded_badlands: Option<u16>,
    frozen_ocean: Option<u16>,
    deep_frozen_ocean: Option<u16>,
}

fn state(name: &str) -> BlockState {
    BlockState::parse(name).unwrap_or_else(|| panic!("vanilla block {name} missing from mc-data"))
}

/// vanilla: `MaterialSystem.generateBands`.
fn generate_bands(random: &mut RandomSource) -> [BlockState; 192] {
    let terracotta = state("minecraft:terracotta");
    let orange = state("minecraft:orange_terracotta");
    let yellow = state("minecraft:yellow_terracotta");
    let brown = state("minecraft:brown_terracotta");
    let red = state("minecraft:red_terracotta");
    let white = state("minecraft:white_terracotta");
    let light_gray = state("minecraft:light_gray_terracotta");
    let mut bands = [terracotta; 192];
    let mut i = 0i32;
    while i < 192 {
        i += random.next_int_bound(5) + 1;
        if i < 192 {
            bands[i as usize] = orange;
        }
        i += 1;
    }
    make_bands(random, &mut bands, 1, yellow);
    make_bands(random, &mut bands, 2, brown);
    make_bands(random, &mut bands, 1, red);
    let white_count = random.next_int_between_inclusive(9, 15);
    let mut ix = 0;
    let mut start = 0i32;
    while ix < white_count && start < 192 {
        bands[start as usize] = white;
        if start - 1 > 0 && random.next_bool() {
            bands[(start - 1) as usize] = light_gray;
        }
        if start + 1 < 192 && random.next_bool() {
            bands[(start + 1) as usize] = light_gray;
        }
        ix += 1;
        start += random.next_int_bound(16) + 4;
    }
    bands
}

fn make_bands(random: &mut RandomSource, bands: &mut [BlockState; 192], base_width: i32, s: BlockState) {
    let count = random.next_int_between_inclusive(6, 15);
    for _ in 0..count {
        let width = base_width + random.next_int_bound(3);
        let start = random.next_int_bound(192);
        let mut p = 0;
        while start + p < 192 && p < width {
            bands[(start + p) as usize] = s;
            p += 1;
        }
    }
}

impl MaterialSystem {
    pub fn new(b: &mut StateBuilder, loader: &Loader, settings: &NoiseGeneratorSettings, rule: MaterialRuleDef) -> PResult<Self> {
        let mut rule = rule.0;
        link_rule(&mut rule, b)?;
        let mut noise = |key: &str| -> PResult<u32> {
            let def = loader.noise(key)?;
            b.noise(&NoiseRef { key: normalize_id(key).into(), def })
        };
        let noises = SurfaceNoises {
            clay_bands_offset: noise("minecraft:clay_bands_offset")?,
            surface: noise("minecraft:surface")?,
            surface_secondary: noise("minecraft:surface_secondary")?,
            badlands_pillar: noise("minecraft:badlands_pillar")?,
            badlands_pillar_roof: noise("minecraft:badlands_pillar_roof")?,
            badlands_surface: noise("minecraft:badlands_surface")?,
            iceberg_pillar: noise("minecraft:iceberg_pillar")?,
            iceberg_pillar_roof: noise("minecraft:iceberg_pillar_roof")?,
            iceberg_surface: noise("minecraft:iceberg_surface")?,
        };
        let clay_bands = generate_bands(&mut b.random.from_hash_of("minecraft:clay_bands"));
        let h = sha256(&b.seed.to_le_bytes());
        Ok(MaterialSystem {
            rule,
            default_block: settings.default_block,
            sea_level: settings.sea_level,
            clay_bands,
            noises,
            noise_random: b.random,
            temperature: TemperatureNoises::new(),
            zoom_seed: i64::from_le_bytes(h[0..8].try_into().unwrap()),
            b: SurfaceBlocks {
                water: Block::from_name("minecraft:water").expect("water"),
                packed_ice: state("minecraft:packed_ice"),
                snow_block: state("minecraft:snow_block"),
                eroded_badlands: None,
                frozen_ocean: None,
                deep_frozen_ocean: None,
            },
        })
    }

    fn surface_blocks(&self, reg: &BiomeRegistry) -> SurfaceBlocks {
        let mut b = self.b;
        b.eroded_badlands = reg.get("minecraft:eroded_badlands");
        b.frozen_ocean = reg.get("minecraft:frozen_ocean");
        b.deep_frozen_ocean = reg.get("minecraft:deep_frozen_ocean");
        b
    }

    /// vanilla: `MaterialSystem.getSurfaceDepth`.
    fn surface_depth(&self, prog: &Program, x: i32, z: i32) -> i32 {
        let n = prog.noises[self.noises.surface as usize].get(x as f64, 0.0, z as f64) as f64;
        (n * 2.75 + 3.0 + self.noise_random.at(x, 0, z).next_double() * 0.25) as i32
    }

    /// vanilla: `MaterialSystem.getBand`.
    fn band(&self, prog: &Program, x: i32, y: i32, z: i32) -> BlockState {
        let off = mth::round_f(prog.noises[self.noises.clay_bands_offset as usize].get(x as f64, 0.0, z as f64) * 4.0);
        self.clay_bands[(y.wrapping_add(off).wrapping_add(192)).rem_euclid(192) as usize]
    }

    /// vanilla: `MaterialSystem.buildSurface`.
    pub fn build_surface<'r>(&self, core: &GeneratorCore, chunk: &mut ProtoChunk, nc: &mut NoiseChunk, region: &crate::proto::Region<'r>) {
        let prog = &*core.state.program;
        let motion = &core.terrain.motion;
        let reg = &core.biomes;
        let sb = self.surface_blocks(reg);
        let min_y = chunk.min_y;
        let max_y = chunk.max_y();
        let min_bx = chunk.pos.x * 16;
        let min_bz = chunk.pos.z * 16;
        let quart_biome = |qx: i32, qy: i32, qz: i32| -> u16 {
            let (cx, cz) = (qx >> 2, qz >> 2);
            match region(cx, cz) {
                Some(c) => c.noise_biome(qx, qy, qz),
                None => core.biome_source.biome_at(&core.state, qx, qy, qz),
            }
        };
        let biome_at = |x: i32, y: i32, z: i32| -> u16 { zoom_biome(self.zoom_seed, x, y, z, &quart_biome) };

        // possible biomes = biomes present in the 3x3 neighbourhood (vanilla collectPossibleBiomes).
        let mut possible = vec![false; reg.len()];
        for dz in -1..=1 {
            for dx in -1..=1 {
                if let Some(c) = region(chunk.pos.x + dx, chunk.pos.z + dz) {
                    for &b in &c.biomes {
                        possible[b as usize] = true;
                    }
                }
            }
        }

        let highest = chunk.highest_filled_section_index();
        let max_block_y = ((min_y >> 4) + highest) * 16 + 15;
        let full = nc.volume;
        let narrowed =
            DensityVolume::unit(full.size_x, (max_block_y - full.min_y + 1).max(1), full.size_z, full.min_x, full.min_y, full.min_z);
        let gen_ctx = GenContext {
            min_gen_y: min_y.max(core.settings.noise.min_y),
            gen_depth: chunk.height.min(core.settings.noise.height),
            sea_level: core.settings.sea_level,
        };
        let mut ctx = RuleCtx {
            sys: self,
            prog,
            sc: &mut nc.ctx,
            reg,
            biome_at: &biome_at,
            genctx: gen_ctx,
            expected: narrowed,
            prelim_volume: DensityVolume::unit(narrowed.size_x, 1, narrowed.size_z, narrowed.min_x, 0, narrowed.min_z),
            prelim_buffer: None,
            prelim_node: core.state.router.chunk_surface_level,
            last_xz: i64::MIN + 1,
            last_y: i64::MIN + 1,
            block_x: 0,
            block_z: 0,
            gradient_x: 0,
            gradient_z: 0,
            surface_depth: 0,
            last_secondary: i64::MIN,
            secondary: 0.0,
            last_min_surface: i64::MIN,
            min_surface: 0,
            biome: None,
            block_y: 0,
            water_height: 0,
            stone_below: 0,
            stone_above: 0,
            expected_index: None,
            noise2d: Vec::new(),
            noise3d: Vec::new(),
        };
        let mut rule = compile_rule(&self.rule, &mut ctx, Some(&possible));

        for x in 0..16 {
            for z in 0..16 {
                let bx = min_bx + x;
                let bz = min_bz + z;
                let starting_height = chunk.get_height(Hm::WorldSurfaceWg, x, z, motion) + 1;
                let surface_biome = biome_at(bx, starting_height, bz);
                if Some(surface_biome) == sb.eroded_badlands {
                    self.eroded_badlands_extension(prog, chunk, motion, bx, bz, starting_height);
                }
                let height = chunk.get_height(Hm::WorldSurfaceWg, x, z, motion) + 1;
                let gx = chunk.get_height(Hm::WorldSurfaceWg, (x + 1).min(15), z, motion)
                    - chunk.get_height(Hm::WorldSurfaceWg, (x - 1).max(0), z, motion);
                let gz = chunk.get_height(Hm::WorldSurfaceWg, x, (z + 1).min(15), motion)
                    - chunk.get_height(Hm::WorldSurfaceWg, x, (z - 1).max(0), motion);
                ctx.update_xz(bx, bz, gx, gz);
                let mut stone_above = 0;
                let mut water_height = i32::MIN;
                let mut next_ceiling = i32::MAX;
                let end_y = chunk.min_y;
                let mut y = height;
                while y >= end_y {
                    let old = chunk.get(x, y, z);
                    if old.is_air() {
                        stone_above = 0;
                        water_height = i32::MIN;
                    } else if crate::state::has_fluid(old) {
                        if water_height == i32::MIN {
                            water_height = y + 1;
                        }
                    } else {
                        if next_ceiling >= y {
                            next_ceiling = crate::aquifer::WAY_BELOW_MIN_Y;
                            let mut la = y - 1;
                            while la >= end_y - 1 {
                                let ns = chunk.get(x, la, z);
                                if ns.is_air() || crate::state::has_fluid(ns) {
                                    next_ceiling = la + 1;
                                    break;
                                }
                                la -= 1;
                            }
                        }
                        stone_above += 1;
                        let stone_below = y - next_ceiling + 1;
                        ctx.update_y(stone_above, stone_below, water_height, y);
                        if y >= min_y
                            && y <= max_y
                            && let Some(s) = rule.try_apply(&mut ctx, bx, y, bz)
                        {
                            chunk.set_block_state(x, y, z, s, motion);
                            // BlockColumn.setBlock: fluids are marked for post-processing.
                            if crate::state::has_fluid(s) {
                                chunk.mark_post_processing(x, y, z);
                            }
                        }
                    }
                    y -= 1;
                }
                if Some(surface_biome) == sb.frozen_ocean || Some(surface_biome) == sb.deep_frozen_ocean {
                    let min_surface = ctx.min_surface_level();
                    let climate = reg.climate(surface_biome);
                    self.frozen_ocean_extension(prog, chunk, motion, &sb, min_surface, climate, bx, bz, starting_height);
                }
            }
        }
    }

    /// vanilla: `MaterialSystem.topMaterial` (used by carvers to re-surface dirt under carved
    /// grass/mycelium). `biome_at` is the region biome manager re-sourced to the uncached biome
    /// resolver (`biomeManager.withDifferentSource(biomeResolver)`), densities come from the noise
    /// chunk's caching samplers and the gradient from the chunk's live `WORLD_SURFACE_WG`.
    #[allow(clippy::too_many_arguments)]
    pub fn top_material(
        &self,
        core: &GeneratorCore,
        chunk: &mut ProtoChunk,
        nc: &mut NoiseChunk,
        biome_at: &dyn Fn(i32, i32, i32) -> u16,
        x: i32,
        y: i32,
        z: i32,
        under_fluid: bool,
    ) -> Option<BlockState> {
        let prog = &*core.state.program;
        let motion = &core.terrain.motion;
        let expected = DensityVolume::unit(1, 1, 1, x, y, z);
        let gen_ctx = GenContext {
            min_gen_y: chunk.min_y.max(core.settings.noise.min_y),
            gen_depth: chunk.height.min(core.settings.noise.height),
            sea_level: core.settings.sea_level,
        };
        let mut ctx = RuleCtx {
            sys: self,
            prog,
            sc: &mut nc.ctx,
            reg: &core.biomes,
            biome_at,
            genctx: gen_ctx,
            expected,
            prelim_volume: DensityVolume::unit(1, 1, 1, x, 0, z),
            prelim_buffer: None,
            prelim_node: core.state.router.chunk_surface_level,
            last_xz: i64::MIN + 1,
            last_y: i64::MIN + 1,
            block_x: 0,
            block_z: 0,
            gradient_x: 0,
            gradient_z: 0,
            surface_depth: 0,
            last_secondary: i64::MIN,
            secondary: 0.0,
            last_min_surface: i64::MIN,
            min_surface: 0,
            biome: None,
            block_y: 0,
            water_height: 0,
            stone_below: 0,
            stone_above: 0,
            expected_index: None,
            noise2d: Vec::new(),
            noise3d: Vec::new(),
        };
        let mut rule = compile_rule(&self.rule, &mut ctx, None);
        let (lx, lz) = (x & 15, z & 15);
        let gx = chunk.get_height(Hm::WorldSurfaceWg, (lx + 1).min(15), lz, motion)
            - chunk.get_height(Hm::WorldSurfaceWg, (lx - 1).max(0), lz, motion);
        let gz = chunk.get_height(Hm::WorldSurfaceWg, lx, (lz + 1).min(15), motion)
            - chunk.get_height(Hm::WorldSurfaceWg, lx, (lz - 1).max(0), motion);
        ctx.update_xz(x, z, gx, gz);
        ctx.update_y(1, 1, if under_fluid { y + 1 } else { i32::MIN }, y);
        rule.try_apply(&mut ctx, x, y, z)
    }

    /// Zoom seed for the region `BiomeManager` (`BiomeManager.obfuscateSeed(seed)`).
    pub fn zoom_seed(&self) -> i64 {
        self.zoom_seed
    }

    /// vanilla: `MaterialSystem.erodedBadlandsExtension`.
    fn eroded_badlands_extension(
        &self,
        prog: &Program,
        chunk: &mut ProtoChunk,
        motion: &crate::proto::HmPreds,
        bx: i32,
        bz: i32,
        height: i32,
    ) {
        let n = &prog.noises;
        let pillar_buffer = mth::min_d(
            (n[self.noises.badlands_surface as usize].get(bx as f64, 0.0, bz as f64) as f64 * 8.25).abs(),
            (n[self.noises.badlands_pillar as usize].get(bx as f64 * 0.2, 0.0, bz as f64 * 0.2) * 15.0f32) as f64,
        );
        if pillar_buffer <= 0.0 {
            return;
        }
        let pillar_floor = (n[self.noises.badlands_pillar_roof as usize].get(bx as f64 * 0.75, 0.0, bz as f64 * 0.75) as f64 * 1.5).abs();
        let top = 64.0 + mth::min_d(pillar_buffer * pillar_buffer * 2.5, (pillar_floor * 50.0).ceil() + 24.0);
        let start_y = mth::floor(top);
        if height > start_y {
            return;
        }
        let (x, z) = (bx & 15, bz & 15);
        let mut y = start_y;
        while y >= chunk.min_y {
            let old = chunk.get(x, y, z);
            if old.block() == self.default_block.block() {
                break;
            }
            if old.block() == self.b.water {
                return;
            }
            y -= 1;
        }
        let mut y = start_y;
        while y >= chunk.min_y && chunk.get(x, y, z).is_air() {
            if !chunk.is_outside(y) {
                chunk.set_block_state(x, y, z, self.default_block, motion);
            }
            y -= 1;
        }
    }

    /// vanilla: `MaterialSystem.frozenOceanExtension`.
    #[allow(clippy::too_many_arguments)]
    fn frozen_ocean_extension(
        &self,
        prog: &Program,
        chunk: &mut ProtoChunk,
        motion: &crate::proto::HmPreds,
        sb: &SurfaceBlocks,
        min_surface: i32,
        climate: crate::biome::BiomeClimate,
        bx: i32,
        bz: i32,
        height: i32,
    ) {
        let n = &prog.noises;
        let iceberg = mth::min_d(
            (n[self.noises.iceberg_surface as usize].get(bx as f64, 0.0, bz as f64) as f64 * 8.25).abs(),
            (n[self.noises.iceberg_pillar as usize].get(bx as f64 * 1.28, 0.0, bz as f64 * 1.28) * 15.0f32) as f64,
        );
        if iceberg <= 1.8 {
            return;
        }
        let roof = (n[self.noises.iceberg_pillar_roof as usize].get(bx as f64 * 1.17, 0.0, bz as f64 * 1.17) as f64 * 1.5).abs();
        let mut top = mth::min_d(iceberg * iceberg * 1.2, (roof * 40.0).ceil() + 14.0);
        if self.temperature.should_melt_iceberg(climate, bx, self.sea_level, bz, self.sea_level) {
            top -= 2.0;
        }
        if top <= 2.0 {
            return;
        }
        let extension_bottom = self.sea_level as f64 - top - 7.0;
        top += self.sea_level as f64;
        let extension_top = top;
        let mut random = self.noise_random.at(bx, 0, bz);
        let max_snow_depth = 2 + random.next_int_bound(4);
        let min_snow_height = self.sea_level + 18 + random.next_int_bound(10);
        let mut snow_depth = 0;
        let (x, z) = (bx & 15, bz & 15);
        let mut y = height.max(top as i32 + 1);
        while y >= min_surface {
            let cur = chunk.get(x, y, z);
            let place = (cur.is_air() && y < extension_top as i32 && random.next_double() > 0.01)
                || (cur.block() == sb.water && y > extension_bottom as i32 && y < self.sea_level && random.next_double() > 0.15);
            if place && !chunk.is_outside(y) {
                if snow_depth <= max_snow_depth && y > min_snow_height {
                    chunk.set_block_state(x, y, z, sb.snow_block, motion);
                    snow_depth += 1;
                } else {
                    chunk.set_block_state(x, y, z, sb.packed_ice, motion);
                }
            } else if place {
                // vanilla BlockColumn.setBlock ignores out-of-range writes but still counts snow.
                if snow_depth <= max_snow_depth && y > min_snow_height {
                    snow_depth += 1;
                }
            }
            y -= 1;
        }
    }
}

/// vanilla: `BiomeManager.getBiome` (fiddled zoom).
pub fn zoom_biome(seed: i64, x: i32, y: i32, z: i32, quart: &dyn Fn(i32, i32, i32) -> u16) -> u16 {
    let ax = x - 2;
    let ay = y - 2;
    let az = z - 2;
    let px = ax >> 2;
    let py = ay >> 2;
    let pz = az >> 2;
    let fx = (ax & 3) as f64 / 4.0;
    let fy = (ay & 3) as f64 / 4.0;
    let fz = (az & 3) as f64 / 4.0;
    let mut min_i = 0;
    let mut min_d = f64::INFINITY;
    for i in 0..8 {
        let xe = i & 4 == 0;
        let ye = i & 2 == 0;
        let ze = i & 1 == 0;
        let cx = if xe { px } else { px + 1 };
        let cy = if ye { py } else { py + 1 };
        let cz = if ze { pz } else { pz + 1 };
        let dx = if xe { fx } else { fx - 1.0 };
        let dy = if ye { fy } else { fy - 1.0 };
        let dz = if ze { fz } else { fz - 1.0 };
        let d = fiddled_distance(seed, cx, cy, cz, dx, dy, dz);
        if min_d > d {
            min_i = i;
            min_d = d;
        }
    }
    let bx = if min_i & 4 == 0 { px } else { px + 1 };
    let by = if min_i & 2 == 0 { py } else { py + 1 };
    let bz = if min_i & 1 == 0 { pz } else { pz + 1 };
    quart(bx, by, bz)
}

fn fiddled_distance(seed: i64, x: i32, y: i32, z: i32, dx: f64, dy: f64, dz: f64) -> f64 {
    use mth::lcg_next as n;
    let mut r = n(seed, x as i64);
    r = n(r, y as i64);
    r = n(r, z as i64);
    r = n(r, x as i64);
    r = n(r, y as i64);
    r = n(r, z as i64);
    let fiddle = |r: i64| -> f64 { (mth::floor_mod_l(r >> 24, 1024) as f64 / 1024.0 - 0.5) * 0.9 };
    let fx = fiddle(r);
    let r2 = n(r, seed);
    let fy = fiddle(r2);
    let fz = fiddle(n(r2, seed));
    (dz + fz) * (dz + fz) + (dy + fy) * (dy + fy) + (dx + fx) * (dx + fx)
}

#[derive(Clone, Copy)]
struct GenContext {
    min_gen_y: i32,
    gen_depth: i32,
    sea_level: i32,
}

impl GenContext {
    fn resolve(&self, a: Anchor) -> i32 {
        match a {
            Anchor::Absolute(y) => y,
            Anchor::AboveBottom(o) => self.min_gen_y + o,
            Anchor::BelowTop(o) => self.gen_depth - 1 + self.min_gen_y - o,
            Anchor::RelativeToSeaLevel(o) => self.sea_level + o,
        }
    }
}

/// vanilla: `MaterialRuleContext`.
struct RuleCtx<'a> {
    sys: &'a MaterialSystem,
    prog: &'a Program,
    sc: &'a mut SamplerContext,
    reg: &'a BiomeRegistry,
    biome_at: &'a dyn Fn(i32, i32, i32) -> u16,
    genctx: GenContext,
    expected: DensityVolume,
    prelim_volume: DensityVolume,
    prelim_buffer: Option<Vec<f32>>,
    prelim_node: NodeId,
    last_xz: i64,
    last_y: i64,
    block_x: i32,
    block_z: i32,
    gradient_x: i32,
    gradient_z: i32,
    surface_depth: i32,
    last_secondary: i64,
    secondary: f64,
    last_min_surface: i64,
    min_surface: i32,
    biome: Option<u16>,
    block_y: i32,
    water_height: i32,
    stone_below: i32,
    stone_above: i32,
    /// `expected.index_of_block(block_x, block_y, block_z)`, computed once per block.
    expected_index: Option<usize>,
    /// (noise id, last update, value)
    noise2d: Vec<(u32, i64, f64)>,
    noise3d: Vec<(u32, i64, f64)>,
}

impl RuleCtx<'_> {
    fn update_xz(&mut self, x: i32, z: i32, gx: i32, gz: i32) {
        self.last_xz += 1;
        self.last_y += 1;
        self.block_x = x;
        self.block_z = z;
        self.gradient_x = gx;
        self.gradient_z = gz;
        self.surface_depth = self.sys.surface_depth(self.prog, x, z);
    }
    fn update_y(&mut self, stone_above: i32, stone_below: i32, water_height: i32, y: i32) {
        self.last_y += 1;
        self.biome = None;
        self.block_y = y;
        self.water_height = water_height;
        self.stone_below = stone_below;
        self.stone_above = stone_above;
        self.expected_index = self.expected.index_of_block(self.block_x, y, self.block_z);
    }
    fn surface_secondary(&mut self) -> f64 {
        if self.last_secondary != self.last_xz {
            self.last_secondary = self.last_xz;
            self.secondary =
                self.prog.noises[self.sys.noises.surface_secondary as usize].get(self.block_x as f64, 0.0, self.block_z as f64) as f64;
        }
        self.secondary
    }
    fn biome(&mut self) -> u16 {
        if self.biome.is_none() {
            self.biome = Some((self.biome_at)(self.block_x, self.block_y, self.block_z));
        }
        self.biome.unwrap()
    }
    fn min_surface_level(&mut self) -> i32 {
        if self.last_min_surface != self.last_xz {
            self.last_min_surface = self.last_xz;
            let level = match self.prelim_volume.index_of_block(self.block_x, 0, self.block_z) {
                Some(i) => {
                    if self.prelim_buffer.is_none() {
                        let mut b = vec![0f32; self.prelim_volume.size()];
                        self.prog.sample_volume(self.sc, self.prelim_node, &mut b, &self.prelim_volume);
                        self.prelim_buffer = Some(b);
                    }
                    self.prelim_buffer.as_ref().unwrap()[i]
                }
                None => self.prog.sample_value(self.sc, self.prelim_node, self.block_x, 0, self.block_z),
            };
            self.min_surface = mth::floor_f(level) + self.surface_depth - 8;
        }
        self.min_surface
    }
    fn noise(&mut self, id: u32, is_3d: bool) -> f64 {
        let (list, stamp) = if is_3d { (&mut self.noise3d, self.last_y) } else { (&mut self.noise2d, self.last_xz) };
        let pos = match list.iter().position(|e| e.0 == id) {
            Some(p) => p,
            None => {
                list.push((id, stamp - 1, 0.0));
                list.len() - 1
            }
        };
        if list[pos].1 != stamp {
            let n = &self.prog.noises[id as usize];
            let y = if is_3d { self.block_y as f64 } else { 0.0 };
            list[pos].2 = n.get(self.block_x as f64, y, self.block_z as f64) as f64;
            list[pos].1 = stamp;
        }
        list[pos].2
    }
}

/// `MaterialRules.DensityGetter`.
enum Getter {
    Prefilled { buf: Vec<f32>, node: NodeId },
    Point(NodeId),
}

impl Getter {
    fn get(&self, ctx: &mut RuleCtx) -> f32 {
        match self {
            Getter::Prefilled { buf, node } => match ctx.expected_index {
                Some(i) => buf[i],
                None => ctx.prog.sample_value(ctx.sc, *node, ctx.block_x, ctx.block_y, ctx.block_z),
            },
            Getter::Point(node) => ctx.prog.sample_value(ctx.sc, *node, ctx.block_x, ctx.block_y, ctx.block_z),
        }
    }
}

fn densities_in_chunk(ctx: &mut RuleCtx, node: NodeId, prefill: bool) -> Getter {
    if prefill {
        let mut buf = vec![0f32; ctx.expected.size()];
        let vol = ctx.expected;
        ctx.prog.sample_volume_tiled(ctx.sc, node, &mut buf, &vol);
        Getter::Prefilled { buf, node }
    } else {
        Getter::Point(node)
    }
}

/// A compiled material rule as a flat pre-order program: `If` skips to the end of its subtree when
/// its condition fails (the next sibling of the enclosing sequence), `Seq` enters its children,
/// a block ends the evaluation. Same tests in the same order with the same short-circuits as
/// vanilla's nested `SequenceRule` / `TestRule` evaluation, without recursion.
struct Rule {
    ops: Vec<Op>,
    conds: Vec<Cond>,
    veins: Vec<OreVein>,
}

#[derive(Clone, Copy)]
enum Op {
    Block(BlockState),
    Bandlands,
    Seq,
    If { cond: u32, end: u32 },
    Vein(u32),
}

/// vanilla: `MaterialRules.OreVeinRule`.
struct OreVein {
    density: Getter,
    richness: Getter,
    gap: Getter,
    random: PositionalRandomFactory,
    ore: BlockState,
    raw_ore: BlockState,
    filler: BlockState,
    chance: f32,
}

enum LazyKind {
    Biome(Arc<Vec<u16>>),
    StoneDepth { offset: i32, add_surface_depth: bool, secondary_depth_range: i32, ceiling: bool },
    VerticalGradient { true_at: i32, false_at: i32, random: PositionalRandomFactory },
    YAbove { anchor: Anchor, mul: i32, add_stone_depth: bool },
    Water { offset: i32, mul: i32, add_stone_depth: bool },
    Steep,
    Hole,
}

enum Cond {
    Const(bool),
    Lazy { kind: LazyKind, per_y: bool, last: i64, result: bool },
    Noise { id: u32, is_3d: bool, min: f64, max: f64 },
    Temperature,
    Not(Box<Cond>),
    AbovePreliminarySurface,
}

fn compile_rule(r: &RuleDef, ctx: &mut RuleCtx, possible: Option<&[bool]>) -> Rule {
    let mut rule = Rule { ops: Vec::new(), conds: Vec::new(), veins: Vec::new() };
    flatten_rule(r, ctx, possible, &mut rule);
    rule
}

/// Pre-order compilation (conditions before their bodies, ore-vein densities prefilled in rule
/// order, like vanilla's recursive `apply`).
fn flatten_rule(r: &RuleDef, ctx: &mut RuleCtx, possible: Option<&[bool]>, out: &mut Rule) {
    match r {
        RuleDef::Block(s) => out.ops.push(Op::Block(*s)),
        RuleDef::Bandlands => out.ops.push(Op::Bandlands),
        RuleDef::Sequence(v) => {
            if v.len() != 1 {
                out.ops.push(Op::Seq);
            }
            for x in v {
                flatten_rule(x, ctx, possible, out);
            }
        }
        RuleDef::Condition(c, then) => {
            let cond = out.conds.len() as u32;
            out.conds.push(compile_cond(c, ctx, possible));
            let at = out.ops.len();
            out.ops.push(Op::If { cond, end: 0 });
            flatten_rule(then, ctx, possible, out);
            let end = out.ops.len() as u32;
            out.ops[at] = Op::If { cond, end };
        }
        RuleDef::OreVein { ore, raw_ore, filler, raw_ore_chance, nodes, .. } => {
            let density = densities_in_chunk(ctx, nodes[0], true);
            let richness = densities_in_chunk(ctx, nodes[1], true);
            let gap = densities_in_chunk(ctx, nodes[2], false);
            let random = ctx.sys.noise_random.from_hash_of("minecraft:ore").fork_positional();
            out.ops.push(Op::Vein(out.veins.len() as u32));
            out.veins.push(OreVein {
                density,
                richness,
                gap,
                random,
                ore: *ore,
                raw_ore: *raw_ore,
                filler: *filler,
                chance: *raw_ore_chance,
            });
        }
    }
}

fn compile_cond(c: &CondDef, ctx: &mut RuleCtx, possible: Option<&[bool]>) -> Cond {
    let lazy_y = |kind| Cond::Lazy { kind, per_y: true, last: ctx.last_y - 1, result: false };
    match c {
        CondDef::Biome(set) => {
            // vanilla folds only when the possible-biome set is known (`topMaterial` passes null).
            if let Some(possible) = possible {
                let never = !set.iter().any(|&b| possible.get(b as usize).copied().unwrap_or(false));
                if never {
                    return Cond::Const(false);
                }
                let always = possible.iter().enumerate().all(|(i, &p)| !p || set.contains(&(i as u16)));
                if always {
                    return Cond::Const(true);
                }
            }
            lazy_y(LazyKind::Biome(set.clone()))
        }
        // The per-context noise sampler memoizes a pure value; it is created lazily on first use.
        CondDef::NoiseThreshold { noise_id, min, max, is_3d, .. } => Cond::Noise { id: *noise_id, is_3d: *is_3d, min: *min, max: *max },
        CondDef::VerticalGradient { random_name, true_at_and_below, false_at_and_above } => {
            let true_at = ctx.genctx.resolve(*true_at_and_below);
            let false_at = ctx.genctx.resolve(*false_at_and_above);
            let random = ctx.sys.noise_random.from_hash_of(random_name).fork_positional();
            lazy_y(LazyKind::VerticalGradient { true_at, false_at, random })
        }
        CondDef::YAbove { anchor, mul, add_stone_depth } => {
            lazy_y(LazyKind::YAbove { anchor: *anchor, mul: *mul, add_stone_depth: *add_stone_depth })
        }
        CondDef::Water { offset, mul, add_stone_depth } => {
            lazy_y(LazyKind::Water { offset: *offset, mul: *mul, add_stone_depth: *add_stone_depth })
        }
        CondDef::Temperature => Cond::Temperature,
        CondDef::Steep => Cond::Lazy { kind: LazyKind::Steep, per_y: false, last: ctx.last_xz - 1, result: false },
        CondDef::Hole => Cond::Lazy { kind: LazyKind::Hole, per_y: false, last: ctx.last_xz - 1, result: false },
        CondDef::Not(x) => Cond::Not(Box::new(compile_cond(x, ctx, possible))),
        CondDef::AbovePreliminarySurface => Cond::AbovePreliminarySurface,
        CondDef::StoneDepth { offset, add_surface_depth, secondary_depth_range, ceiling } => lazy_y(LazyKind::StoneDepth {
            offset: *offset,
            add_surface_depth: *add_surface_depth,
            secondary_depth_range: *secondary_depth_range,
            ceiling: *ceiling,
        }),
    }
}

impl Cond {
    fn test(&mut self, ctx: &mut RuleCtx) -> bool {
        match self {
            Cond::Const(b) => *b,
            Cond::Lazy { kind, per_y, last, result } => {
                let stamp = if *per_y { ctx.last_y } else { ctx.last_xz };
                if *last == stamp {
                    return *result;
                }
                *last = stamp;
                *result = compute_lazy(kind, ctx);
                *result
            }
            Cond::Noise { id, is_3d, min, max } => {
                let v = ctx.noise(*id, *is_3d);
                v >= *min && v <= *max
            }
            Cond::Temperature => {
                let b = ctx.biome();
                let c = ctx.reg.climate(b);
                ctx.sys.temperature.cold_enough_to_snow(c, ctx.block_x, ctx.block_y, ctx.block_z, ctx.sys.sea_level)
            }
            Cond::Not(x) => !x.test(ctx),
            Cond::AbovePreliminarySurface => {
                let y = ctx.block_y;
                y >= ctx.min_surface_level()
            }
        }
    }
}

fn compute_lazy(kind: &LazyKind, ctx: &mut RuleCtx) -> bool {
    match kind {
        LazyKind::Biome(set) => {
            let b = ctx.biome();
            set.contains(&b)
        }
        LazyKind::StoneDepth { offset, add_surface_depth, secondary_depth_range, ceiling } => {
            let stone = if *ceiling { ctx.stone_below } else { ctx.stone_above };
            let sd = if *add_surface_depth { ctx.surface_depth } else { 0 };
            let sec = if *secondary_depth_range == 0 {
                0
            } else {
                mth::map_d(ctx.surface_secondary(), -1.0, 1.0, 0.0, *secondary_depth_range as f64) as i32
            };
            stone <= 1 + offset + sd + sec
        }
        LazyKind::VerticalGradient { true_at, false_at, random } => {
            let y = ctx.block_y;
            if y <= *true_at {
                true
            } else if y >= *false_at {
                false
            } else {
                let p = mth::map_d(y as f64, *true_at as f64, *false_at as f64, 1.0, 0.0);
                let mut r = random.at(ctx.block_x, y, ctx.block_z);
                (r.next_float() as f64) < p
            }
        }
        LazyKind::YAbove { anchor, mul, add_stone_depth } => {
            ctx.block_y + if *add_stone_depth { ctx.stone_above } else { 0 } >= ctx.genctx.resolve(*anchor) + ctx.surface_depth * mul
        }
        LazyKind::Water { offset, mul, add_stone_depth } => {
            ctx.water_height == i32::MIN
                || ctx.block_y + if *add_stone_depth { ctx.stone_above } else { 0 } >= ctx.water_height + offset + ctx.surface_depth * mul
        }
        LazyKind::Steep => ctx.gradient_x <= -4 || ctx.gradient_z >= 4,
        LazyKind::Hole => ctx.surface_depth <= 0,
    }
}

impl Rule {
    fn try_apply(&mut self, ctx: &mut RuleCtx, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let mut pc = 0usize;
        let n = self.ops.len();
        while pc < n {
            match self.ops[pc] {
                Op::Block(s) => return Some(s),
                Op::Bandlands => return Some(ctx.sys.band(ctx.prog, x, y, z)),
                Op::Seq => pc += 1,
                Op::If { cond, end } => {
                    if self.conds[cond as usize].test(ctx) {
                        pc += 1;
                    } else {
                        pc = end as usize;
                    }
                }
                Op::Vein(v) => match self.veins[v as usize].apply(ctx, x, y, z) {
                    Some(s) => return Some(s),
                    None => pc += 1,
                },
            }
        }
        None
    }
}

impl OreVein {
    #[inline]
    fn apply(&self, ctx: &mut RuleCtx, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let d = self.density.get(ctx);
        if d <= 0.0 {
            return None;
        }
        let mut r = self.random.at(x, y, z);
        if r.next_float() > d {
            return None;
        }
        let rich = self.richness.get(ctx);
        if r.next_float() < rich && self.gap.get(ctx) < 0.0 {
            Some(if r.next_float() < self.chance { self.raw_ore } else { self.ore })
        } else {
            Some(self.filler)
        }
    }
}
