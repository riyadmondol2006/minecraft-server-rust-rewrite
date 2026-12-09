//! Biomes: registry of referenced biomes (with climate settings), biome sources
//! (`MultiNoiseBiomeSource`, `TheEndBiomeSource`, `FixedBiomeSource`) and chunk biome filling.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use crate::climate::{Param, ParamPoint, ParameterList, target};
use crate::density::parse::{Loader, PResult, field, float_value, normalize_id};
use crate::density::{DfError, SamplerContext};
use crate::mth;
use crate::noise::{Layer, Noise, NoiseStack, SimplexNoise, legacy_simplex};
use crate::proto::ProtoChunk;
use crate::random::{LegacyRandom, RandomSource};
use crate::state::NoiseState;
use crate::volume::DensityVolume;

/// vanilla: `Biome.ClimateSettings`.
#[derive(Clone, Copy, Debug)]
pub struct BiomeClimate {
    pub has_precipitation: bool,
    pub temperature: f32,
    pub frozen: bool,
}

/// All biomes referenced by the generator (biome source, material rules), in first-use order.
#[derive(Default)]
pub struct BiomeRegistry {
    names: Vec<String>,
    index: HashMap<String, u16>,
    climate: Vec<Option<BiomeClimate>>,
}

impl BiomeRegistry {
    pub fn intern(&mut self, name: &str) -> u16 {
        let id = normalize_id(name);
        if let Some(&i) = self.index.get(&id) {
            return i;
        }
        let i = self.names.len() as u16;
        self.names.push(id.clone());
        self.index.insert(id, i);
        self.climate.push(None);
        i
    }
    pub fn get(&self, name: &str) -> Option<u16> {
        self.index.get(&normalize_id(name)).copied()
    }
    pub fn name(&self, i: u16) -> &str {
        &self.names[i as usize]
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(|s| s.as_str())
    }
    pub fn len(&self) -> usize {
        self.names.len()
    }
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
    /// Load `worldgen/biome/<name>.json` climate settings for every interned biome.
    pub fn load_climate(&mut self, loader: &Loader) -> PResult<()> {
        for i in 0..self.names.len() {
            if self.climate[i].is_some() {
                continue;
            }
            let v = loader.read_json("worldgen/biome", &self.names[i])?;
            let frozen = match v.get("temperature_modifier").and_then(|m| m.as_str()) {
                None | Some("none") => false,
                Some("frozen") => true,
                Some(o) => return Err(DfError(format!("unknown temperature_modifier {o}"))),
            };
            self.climate[i] = Some(BiomeClimate {
                has_precipitation: field(&v, "has_precipitation")?.as_bool().unwrap_or(false),
                temperature: float_value(field(&v, "temperature")?)?,
                frozen,
            });
        }
        Ok(())
    }
    pub fn climate(&self, i: u16) -> BiomeClimate {
        self.climate[i as usize].expect("climate loaded")
    }
}

/// vanilla: `Biome` temperature helpers with their static noises.
pub struct TemperatureNoises {
    temperature: SimplexNoise,
    frozen: NoiseStack,
    biome_info: SimplexNoise,
}

impl Default for TemperatureNoises {
    fn default() -> Self {
        Self::new()
    }
}

impl TemperatureNoises {
    pub fn new() -> Self {
        let mut r = RandomSource::Legacy(LegacyRandom::new(3456));
        let l1 = SimplexNoise::new_discard_offset(&mut r, true);
        let l2 = SimplexNoise::new_discard_offset(&mut r, true);
        let l3 = SimplexNoise::new_discard_offset(&mut r, true);
        let frozen = NoiseStack::new(vec![
            Layer { noise: Noise::Simplex(Box::new(l1)), frequency: 1.0, amplitude: 0.14285715 },
            Layer { noise: Noise::Simplex(Box::new(l2)), frequency: 0.5, amplitude: 0.2857143 },
            Layer { noise: Noise::Simplex(Box::new(l3)), frequency: 0.25, amplitude: 0.5714286 },
        ])
        .expect("valid stack");
        TemperatureNoises { temperature: legacy_simplex(1234), frozen, biome_info: legacy_simplex(2345) }
    }

    /// vanilla: `Biome.getHeightAdjustedTemperature` (the per-thread cache only memoizes).
    pub fn temperature(&self, c: BiomeClimate, x: i32, y: i32, z: i32, sea_level: i32) -> f32 {
        let adjusted = if c.frozen {
            let large = (self.frozen.get2(x as f64 * 0.05, z as f64 * 0.05) * 7.0f32) as f64;
            let edge = self.biome_info.get2(x as f64 * 0.2, z as f64 * 0.2) as f64;
            let patches = large + edge;
            if patches < 0.3 && (self.biome_info.get2(x as f64 * 0.09, z as f64 * 0.09) as f64) < 0.8 { 0.2 } else { c.temperature }
        } else {
            c.temperature
        };
        let snow_level = sea_level + 17;
        if y > snow_level {
            let v = self.temperature.get2((x as f32 / 8.0) as f64, (z as f32 / 8.0) as f64) * 8.0;
            adjusted - (v + y as f32 - snow_level as f32) * 0.05 / 40.0
        } else {
            adjusted
        }
    }

    /// vanilla: `Biome.coldEnoughToSnow`.
    pub fn cold_enough_to_snow(&self, c: BiomeClimate, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
        self.temperature(c, x, y, z, sea_level) < 0.15
    }

    /// vanilla: `Biome.shouldMeltFrozenOceanIcebergSlightly`.
    pub fn should_melt_iceberg(&self, c: BiomeClimate, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
        self.temperature(c, x, y, z, sea_level) > 0.1
    }
}

/// vanilla biome sources used by noise generators.
pub enum BiomeSource {
    MultiNoise(Arc<ParameterList>),
    TheEnd { end: u16, highlands: u16, midlands: u16, islands: u16, barrens: u16 },
    Fixed(u16),
}

fn parse_param(v: &Value) -> PResult<Param> {
    let range = |f: f32| -> PResult<f32> {
        if (-2.0..=2.0).contains(&f) { Ok(f) } else { Err(DfError(format!("climate parameter {f} outside [-2, 2]"))) }
    };
    match v {
        Value::Number(_) => Ok(Param::point(range(float_value(v)?)?)),
        Value::Array(a) if a.len() == 2 => {
            let (lo, hi) = (range(float_value(&a[0])?)?, range(float_value(&a[1])?)?);
            if lo > hi {
                return Err(DfError(format!("min > max ({lo} > {hi})")));
            }
            Ok(Param::span(lo, hi))
        }
        Value::Object(o) => {
            let lo = range(float_value(o.get("min").ok_or_else(|| DfError("missing min".into()))?)?)?;
            let hi = range(float_value(o.get("max").ok_or_else(|| DfError("missing max".into()))?)?)?;
            if lo > hi {
                return Err(DfError(format!("min > max ({lo} > {hi})")));
            }
            Ok(Param::span(lo, hi))
        }
        _ => Err(DfError("bad climate parameter".into())),
    }
}

impl BiomeSource {
    pub fn parse(loader: &Loader, v: &Value, reg: &mut BiomeRegistry) -> PResult<BiomeSource> {
        let ty = normalize_id(field(v, "type")?.as_str().unwrap_or(""));
        match ty.as_str() {
            "minecraft:the_end" => Ok(BiomeSource::TheEnd {
                end: reg.intern("minecraft:the_end"),
                highlands: reg.intern("minecraft:end_highlands"),
                midlands: reg.intern("minecraft:end_midlands"),
                islands: reg.intern("minecraft:small_end_islands"),
                barrens: reg.intern("minecraft:end_barrens"),
            }),
            "minecraft:fixed" => {
                let b = field(v, "biome")?.as_str().ok_or_else(|| DfError("fixed biome must be an id".into()))?;
                Ok(BiomeSource::Fixed(reg.intern(b)))
            }
            "minecraft:multi_noise" => {
                let entries = if let Some(p) = v.get("preset") {
                    let name = p.as_str().ok_or_else(|| DfError("preset must be an id".into()))?;
                    let pl = loader.read_json("worldgen/multi_noise_biome_source_parameter_list", name)?;
                    let preset = normalize_id(field(&pl, "preset")?.as_str().unwrap_or(""));
                    match preset.as_str() {
                        "minecraft:overworld" => overworld_parameters(reg),
                        "minecraft:nether" => nether_parameters(reg),
                        o => return Err(DfError(format!("Unknown preset: {o}"))),
                    }
                } else {
                    let list = field(v, "biomes")?.as_array().ok_or_else(|| DfError("biomes must be a list".into()))?;
                    let mut out = Vec::with_capacity(list.len());
                    for e in list {
                        let b = field(e, "biome")?.as_str().ok_or_else(|| DfError("biome must be an id".into()))?;
                        let p = field(e, "parameters")?;
                        let point = ParamPoint {
                            temperature: parse_param(field(p, "temperature")?)?,
                            humidity: parse_param(field(p, "humidity")?)?,
                            continentalness: parse_param(field(p, "continentalness")?)?,
                            erosion: parse_param(field(p, "erosion")?)?,
                            depth: parse_param(field(p, "depth")?)?,
                            weirdness: parse_param(field(p, "weirdness")?)?,
                            offset: crate::climate::quantize(float_value(field(p, "offset")?)?),
                        };
                        out.push((point, reg.intern(b)));
                    }
                    out
                };
                Ok(BiomeSource::MultiNoise(Arc::new(ParameterList::new(entries).map_err(DfError)?)))
            }
            // Not a vanilla type: a `MultiNoiseBiomeSource` parameter list given losslessly as the
            // quantized longs of `Climate.ParameterPoint` (used when a live server exports its
            // runtime list; floats would not round-trip `quantizeCoord`).
            "mcrs:multi_noise_quantized" => {
                let list = field(v, "biomes")?.as_array().ok_or_else(|| DfError("biomes must be a list".into()))?;
                let mut out = Vec::with_capacity(list.len());
                for e in list {
                    let b = field(e, "biome")?.as_str().ok_or_else(|| DfError("biome must be an id".into()))?;
                    let p = field(e, "parameters")?.as_array().ok_or_else(|| DfError("parameters must be a list".into()))?;
                    if p.len() != 13 {
                        return Err(DfError("quantized parameters need 13 values".into()));
                    }
                    let mut q = [0i64; 13];
                    for (d, s) in q.iter_mut().zip(p) {
                        *d = s.as_i64().ok_or_else(|| DfError("quantized parameter must be an integer".into()))?;
                    }
                    let param = |i: usize| -> PResult<Param> {
                        if q[i] > q[i + 1] {
                            return Err(DfError(format!("min > max ({} > {})", q[i], q[i + 1])));
                        }
                        Ok(Param { min: q[i], max: q[i + 1] })
                    };
                    let point = ParamPoint {
                        temperature: param(0)?,
                        humidity: param(2)?,
                        continentalness: param(4)?,
                        erosion: param(6)?,
                        depth: param(8)?,
                        weirdness: param(10)?,
                        offset: q[12],
                    };
                    out.push((point, reg.intern(b)));
                }
                Ok(BiomeSource::MultiNoise(Arc::new(ParameterList::new(out).map_err(DfError)?)))
            }
            o => Err(DfError(format!("unimplemented: biome source {o}"))),
        }
    }

    /// vanilla: `BiomeSource.possibleBiomes()` (distinct, in `collectPossibleBiomes` order).
    pub fn possible_biomes(&self) -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let mut push = |b: u16| {
            if !out.contains(&b) {
                out.push(b);
            }
        };
        match self {
            BiomeSource::MultiNoise(list) => list.entries.iter().for_each(|(_, b)| push(*b)),
            BiomeSource::TheEnd { end, highlands, midlands, islands, barrens } => {
                for b in [*end, *highlands, *midlands, *islands, *barrens] {
                    push(b);
                }
            }
            BiomeSource::Fixed(b) => push(*b),
        }
        out
    }

    /// vanilla: `TheEndBiomeSource.getNoiseBiome`.
    fn end_biome(&self, state: &NoiseState, ctx: &mut SamplerContext, qx: i32, qy: i32, qz: i32) -> u16 {
        let BiomeSource::TheEnd { end, highlands, midlands, islands, barrens } = *self else { unreachable!() };
        let bx = mth::quart_to_block(qx);
        let by = mth::quart_to_block(qy);
        let bz = mth::quart_to_block(qz);
        let cx = bx >> 4;
        let cz = bz >> 4;
        if (cx as i64) * (cx as i64) + (cz as i64) * (cz as i64) <= 4096 {
            return end;
        }
        let wx = ((bx >> 4) * 2 + 1) * 8;
        let wz = ((bz >> 4) * 2 + 1) * 8;
        let h = state.program.sample_value(ctx, state.router.erosion, wx, by, wz) as f64;
        if h > 0.25 {
            highlands
        } else if h >= -0.0625 {
            midlands
        } else if h < -0.21875 {
            islands
        } else {
            barrens
        }
    }

    /// vanilla: `ChunkGenerator.doCreateBiomes` (+ `createResolverForChunk`).
    pub fn fill_chunk(&self, state: &NoiseState, chunk: &mut ProtoChunk) {
        let mut ctx = SamplerContext::new_cached();
        let qmin_x = mth::quart_from_block(chunk.pos.x * 16);
        let qmin_z = mth::quart_from_block(chunk.pos.z * 16);
        let qmin_y = mth::quart_from_block(chunk.min_y);
        let qsize_y = mth::quart_from_block(chunk.height);
        let sections = chunk.height >> 4;
        match self {
            BiomeSource::MultiNoise(list) => {
                let vol = DensityVolume::new(4, qsize_y, 4, qmin_x << 2, qmin_y << 2, qmin_z << 2, 4, 4, 4);
                let r = &state.router;
                let p = &*state.program;
                let mut bufs: Vec<Vec<f32>> = Vec::with_capacity(6);
                for n in [r.temperature, r.vegetation, r.continents, r.erosion, r.depth, r.ridges] {
                    let mut b = vec![0f32; vol.size()];
                    p.sample_volume(&mut ctx, n, &mut b, &vol);
                    bufs.push(b);
                }
                for s in 0..sections {
                    for x in 0..4 {
                        for y in 0..4 {
                            for z in 0..4 {
                                let qy = s * 4 + y;
                                let i = vol.index_unchecked(x, qy, z);
                                let t = target(bufs[0][i], bufs[1][i], bufs[2][i], bufs[3][i], bufs[4][i], bufs[5][i]);
                                chunk.biomes[((qy * 4 + z) * 4 + x) as usize] = list.find(&t);
                            }
                        }
                    }
                }
            }
            BiomeSource::TheEnd { .. } => {
                for s in 0..sections {
                    for x in 0..4 {
                        for y in 0..4 {
                            for z in 0..4 {
                                let qy = s * 4 + y;
                                let b = self.end_biome(state, &mut ctx, qmin_x + x, qmin_y + qy, qmin_z + z);
                                chunk.biomes[((qy * 4 + z) * 4 + x) as usize] = b;
                            }
                        }
                    }
                }
            }
            BiomeSource::Fixed(b) => chunk.biomes.fill(*b),
        }
    }

    /// `fill_chunk` for a server that keeps its own R-tree state (the `mcrs-accel` mod). Vanilla
    /// looks quarts up in `fillBiomesFromNoise` order on one thread, each search seeded with the
    /// previous result (`RTree.lastResult`), so only the first lookup depends on the thread's
    /// history: it must have a unique nearest leaf (then every seed gives it), and the rest of the
    /// chain is replayed with vanilla's seeds. Returns `false` (chunk unspecified) otherwise.
    pub fn fill_chunk_seeded(&self, state: &NoiseState, chunk: &mut ProtoChunk) -> bool {
        let BiomeSource::MultiNoise(list) = self else {
            self.fill_chunk(state, chunk);
            return true;
        };
        let mut ctx = SamplerContext::new_cached();
        let qmin_x = mth::quart_from_block(chunk.pos.x * 16);
        let qmin_z = mth::quart_from_block(chunk.pos.z * 16);
        let qmin_y = mth::quart_from_block(chunk.min_y);
        let qsize_y = mth::quart_from_block(chunk.height);
        let sections = chunk.height >> 4;
        let vol = DensityVolume::new(4, qsize_y, 4, qmin_x << 2, qmin_y << 2, qmin_z << 2, 4, 4, 4);
        let r = &state.router;
        let p = &*state.program;
        let mut bufs: Vec<Vec<f32>> = Vec::with_capacity(6);
        for n in [r.temperature, r.vegetation, r.continents, r.erosion, r.depth, r.ridges] {
            let mut b = vec![0f32; vol.size()];
            p.sample_volume(&mut ctx, n, &mut b, &vol);
            bufs.push(b);
        }
        let mut seed: Option<u32> = None;
        for s in 0..sections {
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        let qy = s * 4 + y;
                        let i = vol.index_unchecked(x, qy, z);
                        let t = target(bufs[0][i], bufs[1][i], bufs[2][i], bufs[3][i], bufs[4][i], bufs[5][i]);
                        let leaf = match seed {
                            Some(_) => list.find_seeded(&t, seed).0,
                            None => match list.find_unique_leaf(&t) {
                                Some(l) => l,
                                None => return false,
                            },
                        };
                        seed = Some(leaf);
                        chunk.biomes[((qy * 4 + z) * 4 + x) as usize] = list.leaf_value(leaf);
                    }
                }
            }
        }
        true
    }

    /// vanilla: `createUncachedResolver(...).getNoiseBiome(qx, qy, qz)`.
    pub fn biome_at(&self, state: &NoiseState, qx: i32, qy: i32, qz: i32) -> u16 {
        let mut ctx = SamplerContext::new_uncached();
        match self {
            BiomeSource::MultiNoise(list) => {
                let (bx, by, bz) = (qx << 2, qy << 2, qz << 2);
                let r = &state.router;
                let p = &*state.program;
                let mut v = [0f32; 6];
                for (i, n) in [r.temperature, r.vegetation, r.continents, r.erosion, r.depth, r.ridges].into_iter().enumerate() {
                    v[i] = p.sample_value(&mut ctx, n, bx, by, bz);
                }
                list.find(&target(v[0], v[1], v[2], v[3], v[4], v[5]))
            }
            BiomeSource::TheEnd { .. } => self.end_biome(state, &mut ctx, qx, qy, qz),
            BiomeSource::Fixed(b) => *b,
        }
    }
}

/// vanilla: `MultiNoiseBiomeSourceParameterList.Preset.NETHER`.
fn nether_parameters(reg: &mut BiomeRegistry) -> Vec<(ParamPoint, u16)> {
    let p = |t: f32, h: f32, o: f32| {
        ParamPoint::new(Param::point(t), Param::point(h), Param::point(0.0), Param::point(0.0), Param::point(0.0), Param::point(0.0), o)
    };
    vec![
        (p(0.0, 0.0, 0.0), reg.intern("minecraft:nether_wastes")),
        (p(0.0, -0.5, 0.0), reg.intern("minecraft:soul_sand_valley")),
        (p(0.4, 0.0, 0.0), reg.intern("minecraft:crimson_forest")),
        (p(0.0, 0.5, 0.375), reg.intern("minecraft:warped_forest")),
        (p(-0.5, 0.0, 0.175), reg.intern("minecraft:basalt_deltas")),
    ]
}

/// vanilla: `OverworldBiomeBuilder.addBiomes` (entry order is significant for the R-tree).
fn overworld_parameters(reg: &mut BiomeRegistry) -> Vec<(ParamPoint, u16)> {
    let mut b = OverworldBuilder::new();
    b.add_biomes();
    b.out.into_iter().map(|(p, name)| (p, reg.intern(name))).collect()
}

type B = Option<&'static str>;

struct OverworldBuilder {
    full: Param,
    temperatures: [Param; 5],
    humidities: [Param; 5],
    erosions: [Param; 7],
    frozen: Param,
    unfrozen: Param,
    mushroom_c: Param,
    deep_ocean_c: Param,
    ocean_c: Param,
    coast_c: Param,
    inland_c: Param,
    near_inland_c: Param,
    mid_inland_c: Param,
    far_inland_c: Param,
    out: Vec<(ParamPoint, &'static str)>,
}

const OCEANS: [[&str; 5]; 2] = [
    ["deep_frozen_ocean", "deep_cold_ocean", "deep_ocean", "deep_lukewarm_ocean", "warm_ocean"],
    ["frozen_ocean", "cold_ocean", "ocean", "lukewarm_ocean", "warm_ocean"],
];
const MIDDLE: [[&str; 5]; 5] = [
    ["snowy_plains", "snowy_plains", "snowy_plains", "snowy_taiga", "taiga"],
    ["plains", "plains", "forest", "taiga", "old_growth_spruce_taiga"],
    ["flower_forest", "plains", "forest", "birch_forest", "dark_forest"],
    ["savanna", "savanna", "forest", "jungle", "jungle"],
    ["desert", "desert", "desert", "desert", "desert"],
];
const MIDDLE_VARIANT: [[B; 5]; 5] = [
    [Some("ice_spikes"), None, Some("snowy_taiga"), None, None],
    [Some("dappled_forest"), None, None, None, Some("old_growth_pine_taiga")],
    [Some("sunflower_plains"), None, None, Some("old_growth_birch_forest"), None],
    [None, None, Some("plains"), Some("sparse_jungle"), Some("bamboo_jungle")],
    [None, None, None, None, None],
];
const PLATEAU: [[&str; 5]; 5] = [
    ["snowy_plains", "snowy_plains", "snowy_plains", "snowy_taiga", "snowy_taiga"],
    ["meadow", "meadow", "forest", "taiga", "old_growth_spruce_taiga"],
    ["meadow", "meadow", "meadow", "meadow", "pale_garden"],
    ["savanna_plateau", "savanna_plateau", "forest", "forest", "jungle"],
    ["badlands", "badlands", "badlands", "wooded_badlands", "wooded_badlands"],
];
const PLATEAU_VARIANT: [[B; 5]; 5] = [
    [Some("ice_spikes"), None, None, None, None],
    [Some("cherry_grove"), None, Some("meadow"), Some("meadow"), Some("old_growth_pine_taiga")],
    [Some("cherry_grove"), Some("cherry_grove"), Some("forest"), Some("birch_forest"), None],
    [None, None, None, None, None],
    [Some("eroded_badlands"), Some("eroded_badlands"), None, None, None],
];
const SHATTERED: [[B; 5]; 5] = [
    [
        Some("windswept_gravelly_hills"),
        Some("windswept_gravelly_hills"),
        Some("windswept_hills"),
        Some("windswept_forest"),
        Some("windswept_forest"),
    ],
    [
        Some("windswept_gravelly_hills"),
        Some("windswept_gravelly_hills"),
        Some("windswept_hills"),
        Some("windswept_forest"),
        Some("windswept_forest"),
    ],
    [Some("windswept_hills"), Some("windswept_hills"), Some("windswept_hills"), Some("windswept_forest"), Some("windswept_forest")],
    [None, None, None, None, None],
    [None, None, None, None, None],
];

impl OverworldBuilder {
    fn new() -> Self {
        let s = Param::span;
        let temperatures = [s(-1.0, -0.45), s(-0.45, -0.15), s(-0.15, 0.2), s(0.2, 0.55), s(0.55, 1.0)];
        OverworldBuilder {
            full: s(-1.0, 1.0),
            temperatures,
            humidities: [s(-1.0, -0.35), s(-0.35, -0.1), s(-0.1, 0.1), s(0.1, 0.3), s(0.3, 1.0)],
            erosions: [s(-1.0, -0.78), s(-0.78, -0.375), s(-0.375, -0.2225), s(-0.2225, 0.05), s(0.05, 0.45), s(0.45, 0.55), s(0.55, 1.0)],
            frozen: temperatures[0],
            unfrozen: Param::span_p(temperatures[1], temperatures[4]),
            mushroom_c: s(-1.2, -1.05),
            deep_ocean_c: s(-1.05, -0.455),
            ocean_c: s(-0.455, -0.19),
            coast_c: s(-0.19, -0.11),
            inland_c: s(-0.11, 0.55),
            near_inland_c: s(-0.11, 0.03),
            mid_inland_c: s(0.03, 0.3),
            far_inland_c: s(0.3, 1.0),
            out: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn surface(&mut self, t: Param, h: Param, c: Param, e: Param, w: Param, offset: f32, b: &'static str) {
        self.out.push((ParamPoint::new(t, h, c, e, Param::point(0.0), w, offset), b));
        self.out.push((ParamPoint::new(t, h, c, e, Param::point(1.0), w, offset), b));
    }
    #[allow(clippy::too_many_arguments)]
    fn underground(&mut self, t: Param, h: Param, c: Param, e: Param, w: Param, offset: f32, b: &'static str) {
        self.out.push((ParamPoint::new(t, h, c, e, Param::span(0.2, 0.9), w, offset), b));
    }
    #[allow(clippy::too_many_arguments)]
    fn bottom(&mut self, t: Param, h: Param, c: Param, e: Param, w: Param, offset: f32, b: &'static str) {
        self.out.push((ParamPoint::new(t, h, c, e, Param::point(1.1), w, offset), b));
    }

    fn add_biomes(&mut self) {
        self.add_off_coast();
        self.add_inland();
        self.add_underground();
    }

    fn add_off_coast(&mut self) {
        let (f, mc) = (self.full, self.mushroom_c);
        self.surface(f, f, mc, f, f, 0.0, "mushroom_fields");
        let (d, o) = (self.deep_ocean_c, self.ocean_c);
        for (ti, t) in self.temperatures.into_iter().enumerate() {
            self.surface(t, f, d, f, f, 0.0, OCEANS[0][ti]);
            self.surface(t, f, o, f, f, 0.0, OCEANS[1][ti]);
        }
    }

    fn add_inland(&mut self) {
        let s = Param::span;
        self.add_mid_slice(s(-1.0, -0.93333334));
        self.add_high_slice(s(-0.93333334, -0.7666667));
        self.add_peaks(s(-0.7666667, -0.56666666));
        self.add_high_slice(s(-0.56666666, -0.4));
        self.add_mid_slice(s(-0.4, -0.26666668));
        self.add_low_slice(s(-0.26666668, -0.05));
        self.add_valleys(s(-0.05, 0.05));
        self.add_low_slice(s(0.05, 0.26666668));
        self.add_mid_slice(s(0.26666668, 0.4));
        self.add_high_slice(s(0.4, 0.56666666));
        self.add_peaks(s(0.56666666, 0.7666667));
        self.add_high_slice(s(0.7666667, 0.93333334));
        self.add_mid_slice(s(0.93333334, 1.0));
    }

    fn add_peaks(&mut self, w: Param) {
        let sp = Param::span_p;
        let e = self.erosions;
        let (coast, near, mid, far) = (self.coast_c, self.near_inland_c, self.mid_inland_c, self.far_inland_c);
        for ti in 0..5 {
            let t = self.temperatures[ti];
            for hi in 0..5 {
                let h = self.humidities[hi];
                let middle = self.pick_middle(ti, hi, w);
                let middle_bh = self.pick_middle_or_badlands_if_hot(ti, hi, w);
                let middle_bh_sc = self.pick_middle_or_badlands_if_hot_or_slope_if_cold(ti, hi, w);
                let plateau = self.pick_plateau(ti, hi, w);
                let shattered = self.pick_shattered(ti, hi, w);
                let shattered_ws = Self::maybe_windswept_savanna(ti, hi, w, shattered);
                let peak = self.pick_peak(ti, hi, w);
                self.surface(t, h, sp(coast, far), e[0], w, 0.0, peak);
                self.surface(t, h, sp(coast, near), e[1], w, 0.0, middle_bh_sc);
                self.surface(t, h, sp(mid, far), e[1], w, 0.0, peak);
                self.surface(t, h, sp(coast, near), sp(e[2], e[3]), w, 0.0, middle);
                self.surface(t, h, sp(mid, far), e[2], w, 0.0, plateau);
                self.surface(t, h, mid, e[3], w, 0.0, middle_bh);
                self.surface(t, h, far, e[3], w, 0.0, plateau);
                self.surface(t, h, sp(coast, far), e[4], w, 0.0, middle);
                self.surface(t, h, sp(coast, near), e[5], w, 0.0, shattered_ws);
                self.surface(t, h, sp(mid, far), e[5], w, 0.0, shattered);
                self.surface(t, h, sp(coast, far), e[6], w, 0.0, middle);
            }
        }
    }

    fn add_high_slice(&mut self, w: Param) {
        let sp = Param::span_p;
        let e = self.erosions;
        let (coast, near, mid, far) = (self.coast_c, self.near_inland_c, self.mid_inland_c, self.far_inland_c);
        for ti in 0..5 {
            let t = self.temperatures[ti];
            for hi in 0..5 {
                let h = self.humidities[hi];
                let middle = self.pick_middle(ti, hi, w);
                let middle_bh = self.pick_middle_or_badlands_if_hot(ti, hi, w);
                let middle_bh_sc = self.pick_middle_or_badlands_if_hot_or_slope_if_cold(ti, hi, w);
                let plateau = self.pick_plateau(ti, hi, w);
                let shattered = self.pick_shattered(ti, hi, w);
                let middle_ws = Self::maybe_windswept_savanna(ti, hi, w, middle);
                let slope = self.pick_slope(ti, hi, w);
                let peak = self.pick_peak(ti, hi, w);
                self.surface(t, h, coast, sp(e[0], e[1]), w, 0.0, middle);
                self.surface(t, h, near, e[0], w, 0.0, slope);
                self.surface(t, h, sp(mid, far), e[0], w, 0.0, peak);
                self.surface(t, h, near, e[1], w, 0.0, middle_bh_sc);
                self.surface(t, h, sp(mid, far), e[1], w, 0.0, slope);
                self.surface(t, h, sp(coast, near), sp(e[2], e[3]), w, 0.0, middle);
                self.surface(t, h, sp(mid, far), e[2], w, 0.0, plateau);
                self.surface(t, h, mid, e[3], w, 0.0, middle_bh);
                self.surface(t, h, far, e[3], w, 0.0, plateau);
                self.surface(t, h, sp(coast, far), e[4], w, 0.0, middle);
                self.surface(t, h, sp(coast, near), e[5], w, 0.0, middle_ws);
                self.surface(t, h, sp(mid, far), e[5], w, 0.0, shattered);
                self.surface(t, h, sp(coast, far), e[6], w, 0.0, middle);
            }
        }
    }

    fn add_mid_slice(&mut self, w: Param) {
        let sp = Param::span_p;
        let e = self.erosions;
        let f = self.full;
        let tt = self.temperatures;
        let (coast, near, mid, far) = (self.coast_c, self.near_inland_c, self.mid_inland_c, self.far_inland_c);
        self.surface(f, f, coast, sp(e[0], e[2]), w, 0.0, "stony_shore");
        self.surface(sp(tt[1], tt[2]), f, sp(near, far), e[6], w, 0.0, "swamp");
        self.surface(sp(tt[3], tt[4]), f, sp(near, far), e[6], w, 0.0, "mangrove_swamp");
        for ti in 0..5 {
            let t = self.temperatures[ti];
            for hi in 0..5 {
                let h = self.humidities[hi];
                let middle = self.pick_middle(ti, hi, w);
                let middle_bh = self.pick_middle_or_badlands_if_hot(ti, hi, w);
                let middle_bh_sc = self.pick_middle_or_badlands_if_hot_or_slope_if_cold(ti, hi, w);
                let shattered = self.pick_shattered(ti, hi, w);
                let plateau = self.pick_plateau(ti, hi, w);
                let beach = Self::pick_beach(ti, hi);
                let middle_ws = Self::maybe_windswept_savanna(ti, hi, w, middle);
                let shattered_coast = self.pick_shattered_coast(ti, hi, w);
                let slope = self.pick_slope(ti, hi, w);
                self.surface(t, h, sp(near, far), e[0], w, 0.0, slope);
                self.surface(t, h, sp(near, mid), e[1], w, 0.0, middle_bh_sc);
                self.surface(t, h, far, e[1], w, 0.0, if ti == 0 { slope } else { plateau });
                self.surface(t, h, near, e[2], w, 0.0, middle);
                self.surface(t, h, mid, e[2], w, 0.0, middle_bh);
                self.surface(t, h, far, e[2], w, 0.0, plateau);
                self.surface(t, h, sp(coast, near), e[3], w, 0.0, middle);
                self.surface(t, h, sp(mid, far), e[3], w, 0.0, middle_bh);
                if w.max < 0 {
                    self.surface(t, h, coast, e[4], w, 0.0, beach);
                    self.surface(t, h, sp(near, far), e[4], w, 0.0, middle);
                } else {
                    self.surface(t, h, sp(coast, far), e[4], w, 0.0, middle);
                }
                self.surface(t, h, coast, e[5], w, 0.0, shattered_coast);
                self.surface(t, h, near, e[5], w, 0.0, middle_ws);
                self.surface(t, h, sp(mid, far), e[5], w, 0.0, shattered);
                if w.max < 0 {
                    self.surface(t, h, coast, e[6], w, 0.0, beach);
                } else {
                    self.surface(t, h, coast, e[6], w, 0.0, middle);
                }
                if ti == 0 {
                    self.surface(t, h, sp(near, far), e[6], w, 0.0, middle);
                }
            }
        }
    }

    fn add_low_slice(&mut self, w: Param) {
        let sp = Param::span_p;
        let e = self.erosions;
        let f = self.full;
        let tt = self.temperatures;
        let (coast, near, mid, far) = (self.coast_c, self.near_inland_c, self.mid_inland_c, self.far_inland_c);
        self.surface(f, f, coast, sp(e[0], e[2]), w, 0.0, "stony_shore");
        self.surface(sp(tt[1], tt[2]), f, sp(near, far), e[6], w, 0.0, "swamp");
        self.surface(sp(tt[3], tt[4]), f, sp(near, far), e[6], w, 0.0, "mangrove_swamp");
        for ti in 0..5 {
            let t = self.temperatures[ti];
            for hi in 0..5 {
                let h = self.humidities[hi];
                let middle = self.pick_middle(ti, hi, w);
                let middle_bh = self.pick_middle_or_badlands_if_hot(ti, hi, w);
                let middle_bh_sc = self.pick_middle_or_badlands_if_hot_or_slope_if_cold(ti, hi, w);
                let beach = Self::pick_beach(ti, hi);
                let middle_ws = Self::maybe_windswept_savanna(ti, hi, w, middle);
                let shattered_coast = self.pick_shattered_coast(ti, hi, w);
                self.surface(t, h, near, sp(e[0], e[1]), w, 0.0, middle_bh);
                self.surface(t, h, sp(mid, far), sp(e[0], e[1]), w, 0.0, middle_bh_sc);
                self.surface(t, h, near, sp(e[2], e[3]), w, 0.0, middle);
                self.surface(t, h, sp(mid, far), sp(e[2], e[3]), w, 0.0, middle_bh);
                self.surface(t, h, coast, sp(e[3], e[4]), w, 0.0, beach);
                self.surface(t, h, sp(near, far), e[4], w, 0.0, middle);
                self.surface(t, h, coast, e[5], w, 0.0, shattered_coast);
                self.surface(t, h, near, e[5], w, 0.0, middle_ws);
                self.surface(t, h, sp(mid, far), e[5], w, 0.0, middle);
                self.surface(t, h, coast, e[6], w, 0.0, beach);
                if ti == 0 {
                    self.surface(t, h, sp(near, far), e[6], w, 0.0, middle);
                }
            }
        }
    }

    fn add_valleys(&mut self, w: Param) {
        let sp = Param::span_p;
        let e = self.erosions;
        let f = self.full;
        let tt = self.temperatures;
        let (fr, un) = (self.frozen, self.unfrozen);
        let (coast, inland, near, mid, far) = (self.coast_c, self.inland_c, self.near_inland_c, self.mid_inland_c, self.far_inland_c);
        self.surface(fr, f, coast, sp(e[0], e[1]), w, 0.0, if w.max < 0 { "stony_shore" } else { "frozen_river" });
        self.surface(un, f, coast, sp(e[0], e[1]), w, 0.0, if w.max < 0 { "stony_shore" } else { "river" });
        self.surface(fr, f, near, sp(e[0], e[1]), w, 0.0, "frozen_river");
        self.surface(un, f, near, sp(e[0], e[1]), w, 0.0, "river");
        self.surface(fr, f, sp(coast, far), sp(e[2], e[5]), w, 0.0, "frozen_river");
        self.surface(un, f, sp(coast, far), sp(e[2], e[5]), w, 0.0, "river");
        self.surface(fr, f, coast, e[6], w, 0.0, "frozen_river");
        self.surface(un, f, coast, e[6], w, 0.0, "river");
        self.surface(sp(tt[1], tt[2]), f, sp(inland, far), e[6], w, 0.0, "swamp");
        self.surface(sp(tt[3], tt[4]), f, sp(inland, far), e[6], w, 0.0, "mangrove_swamp");
        self.surface(fr, f, sp(inland, far), e[6], w, 0.0, "frozen_river");
        for ti in 0..5 {
            let t = self.temperatures[ti];
            for hi in 0..5 {
                let h = self.humidities[hi];
                let middle_bh = self.pick_middle_or_badlands_if_hot(ti, hi, w);
                self.surface(t, h, sp(mid, far), sp(e[0], e[1]), w, 0.0, middle_bh);
            }
        }
    }

    fn add_underground(&mut self) {
        let sp = Param::span_p;
        let s = Param::span;
        let f = self.full;
        let e = self.erosions;
        let (coast, inland) = (self.coast_c, self.inland_c);
        self.underground(f, f, s(0.8, 1.0), f, f, 0.0, "dripstone_caves");
        self.underground(f, s(0.7, 1.0), f, f, f, 0.0, "lush_caves");
        self.underground(f, f, sp(coast, inland), sp(e[5], e[6]), s(-1.1, -0.85), 0.0, "sulfur_caves");
        self.bottom(f, f, f, sp(e[0], e[1]), f, 0.0, "deep_dark");
    }

    fn pick_middle(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if w.max < 0 { MIDDLE[ti][hi] } else { MIDDLE_VARIANT[ti][hi].unwrap_or(MIDDLE[ti][hi]) }
    }
    fn pick_middle_or_badlands_if_hot(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if ti == 4 { Self::pick_badlands(hi, w) } else { self.pick_middle(ti, hi, w) }
    }
    fn pick_middle_or_badlands_if_hot_or_slope_if_cold(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if ti == 0 { self.pick_slope(ti, hi, w) } else { self.pick_middle_or_badlands_if_hot(ti, hi, w) }
    }
    fn maybe_windswept_savanna(ti: usize, hi: usize, w: Param, underlying: &'static str) -> &'static str {
        if ti > 1 && hi < 4 && w.max >= 0 { "windswept_savanna" } else { underlying }
    }
    fn pick_shattered_coast(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        let b = if w.max >= 0 { self.pick_middle(ti, hi, w) } else { Self::pick_beach(ti, hi) };
        Self::maybe_windswept_savanna(ti, hi, w, b)
    }
    fn pick_beach(ti: usize, _hi: usize) -> &'static str {
        if ti == 0 {
            "snowy_beach"
        } else if ti == 4 {
            "desert"
        } else {
            "beach"
        }
    }
    fn pick_badlands(hi: usize, w: Param) -> &'static str {
        if hi < 2 {
            if w.max < 0 { "badlands" } else { "eroded_badlands" }
        } else if hi < 3 {
            "badlands"
        } else {
            "wooded_badlands"
        }
    }
    fn pick_plateau(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if w.max >= 0
            && let Some(v) = PLATEAU_VARIANT[ti][hi]
        {
            return v;
        }
        PLATEAU[ti][hi]
    }
    fn pick_peak(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if ti <= 2 {
            if w.max < 0 { "jagged_peaks" } else { "frozen_peaks" }
        } else if ti == 3 {
            "stony_peaks"
        } else {
            Self::pick_badlands(hi, w)
        }
    }
    fn pick_slope(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        if ti >= 3 {
            self.pick_plateau(ti, hi, w)
        } else if hi <= 1 {
            "snowy_slopes"
        } else {
            "grove"
        }
    }
    fn pick_shattered(&self, ti: usize, hi: usize, w: Param) -> &'static str {
        SHATTERED[ti][hi].unwrap_or_else(|| self.pick_middle(ti, hi, w))
    }
}
