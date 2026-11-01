//! JSON decoding of structure registries through `ResourceSource`: `worldgen/structure`,
//! `worldgen/structure_set`, structure placements and height providers (vanilla codecs).

use serde_json::Value;

use super::rand::Rng;
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

pub(crate) fn get<'a>(v: &'a Value, k: &str) -> PResult<&'a Value> {
    v.get(k).ok_or_else(|| DfError(format!("missing field '{k}'")))
}
pub(crate) fn get_i32(v: &Value, k: &str) -> PResult<i32> {
    let x = get(v, k)?;
    as_i32(x).ok_or_else(|| DfError(format!("field '{k}' is not an int")))
}
pub(crate) fn as_i32(v: &Value) -> Option<i32> {
    if let Some(i) = v.as_i64() {
        return i32::try_from(i).ok();
    }
    // Mojang codecs accept integral floats for int fields.
    let f = v.as_f64()?;
    (f.fract() == 0.0 && f >= i32::MIN as f64 && f <= i32::MAX as f64).then_some(f as i32)
}
pub(crate) fn opt_i32(v: &Value, k: &str, d: i32) -> PResult<i32> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => as_i32(x).ok_or_else(|| DfError(format!("field '{k}' is not an int"))),
    }
}
pub(crate) fn get_f32(v: &Value, k: &str) -> PResult<f32> {
    get(v, k)?.as_f64().map(|f| f as f32).ok_or_else(|| DfError(format!("field '{k}' is not a number")))
}
pub(crate) fn opt_f32(v: &Value, k: &str, d: f32) -> PResult<f32> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x.as_f64().map(|f| f as f32).ok_or_else(|| DfError(format!("field '{k}' is not a number"))),
    }
}
pub(crate) fn get_str<'a>(v: &'a Value, k: &str) -> PResult<&'a str> {
    get(v, k)?.as_str().ok_or_else(|| DfError(format!("field '{k}' is not a string")))
}
pub(crate) fn get_bool(v: &Value, k: &str) -> PResult<bool> {
    get(v, k)?.as_bool().ok_or_else(|| DfError(format!("field '{k}' is not a boolean")))
}

/// vanilla: `GenerationStep.Decoration` (ordinal = step index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Decoration {
    RawGeneration,
    Lakes,
    LocalModifications,
    UndergroundStructures,
    SurfaceStructures,
    Strongholds,
    UndergroundOres,
    UndergroundDecoration,
    FluidSprings,
    VegetalDecoration,
    TopLayerModification,
}

impl Decoration {
    pub const COUNT: usize = 11;
    pub fn ordinal(self) -> usize {
        self as usize
    }
    pub fn parse(s: &str) -> PResult<Decoration> {
        Ok(match s {
            "raw_generation" => Decoration::RawGeneration,
            "lakes" => Decoration::Lakes,
            "local_modifications" => Decoration::LocalModifications,
            "underground_structures" => Decoration::UndergroundStructures,
            "surface_structures" => Decoration::SurfaceStructures,
            "strongholds" => Decoration::Strongholds,
            "underground_ores" => Decoration::UndergroundOres,
            "underground_decoration" => Decoration::UndergroundDecoration,
            "fluid_springs" => Decoration::FluidSprings,
            "vegetal_decoration" => Decoration::VegetalDecoration,
            "top_layer_modification" => Decoration::TopLayerModification,
            o => return err(format!("unknown generation step {o}")),
        })
    }
}

/// vanilla: `TerrainAdjustment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TerrainAdjustment {
    None,
    Bury,
    BeardThin,
    BeardBox,
    Encapsulate,
}

impl TerrainAdjustment {
    pub fn parse(s: &str) -> PResult<TerrainAdjustment> {
        Ok(match s {
            "none" => TerrainAdjustment::None,
            "bury" => TerrainAdjustment::Bury,
            "beard_thin" => TerrainAdjustment::BeardThin,
            "beard_box" => TerrainAdjustment::BeardBox,
            "encapsulate" => TerrainAdjustment::Encapsulate,
            o => return err(format!("unknown terrain adaptation {o}")),
        })
    }
}

/// vanilla: `VerticalAnchor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAnchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
    RelativeToSeaLevel(i32),
}

/// vanilla: `WorldGenerationContext` (min gen y, gen depth, sea level).
#[derive(Clone, Copy, Debug)]
pub struct GenContext {
    pub min_y: i32,
    pub height: i32,
    pub sea_level: i32,
}

impl VerticalAnchor {
    pub fn parse(v: &Value) -> PResult<VerticalAnchor> {
        let o = v.as_object().ok_or_else(|| DfError("vertical anchor must be an object".into()))?;
        let pick = |k: &str| o.get(k).and_then(as_i32);
        if let Some(y) = pick("absolute") {
            return Ok(VerticalAnchor::Absolute(y));
        }
        if let Some(y) = pick("above_bottom") {
            return Ok(VerticalAnchor::AboveBottom(y));
        }
        if let Some(y) = pick("below_top") {
            return Ok(VerticalAnchor::BelowTop(y));
        }
        if let Some(y) = pick("relative_to_sea_level") {
            return Ok(VerticalAnchor::RelativeToSeaLevel(y));
        }
        err("unknown vertical anchor")
    }
    pub fn resolve(self, c: &GenContext) -> i32 {
        match self {
            VerticalAnchor::Absolute(y) => y,
            VerticalAnchor::AboveBottom(o) => c.min_y + o,
            VerticalAnchor::BelowTop(o) => c.height - 1 + c.min_y - o,
            VerticalAnchor::RelativeToSeaLevel(o) => c.sea_level + o,
        }
    }
}

/// vanilla: `HeightProvider`.
#[derive(Clone, Debug)]
pub enum HeightProvider {
    Constant(VerticalAnchor),
    Uniform(VerticalAnchor, VerticalAnchor),
    BiasedToBottom(VerticalAnchor, VerticalAnchor, i32),
    VeryBiasedToBottom(VerticalAnchor, VerticalAnchor, i32),
    Trapezoid(VerticalAnchor, VerticalAnchor, i32),
    WeightedList(Vec<(HeightProvider, i32)>),
}

impl HeightProvider {
    pub fn parse(v: &Value) -> PResult<HeightProvider> {
        let Some(ty) = v.get("type").and_then(|t| t.as_str()) else {
            return Ok(HeightProvider::Constant(VerticalAnchor::parse(v)?));
        };
        let range = || -> PResult<(VerticalAnchor, VerticalAnchor)> {
            Ok((VerticalAnchor::parse(get(v, "min_inclusive")?)?, VerticalAnchor::parse(get(v, "max_inclusive")?)?))
        };
        Ok(match normalize_id(ty).as_str() {
            "minecraft:constant" => HeightProvider::Constant(VerticalAnchor::parse(get(v, "value")?)?),
            "minecraft:uniform" => {
                let (a, b) = range()?;
                HeightProvider::Uniform(a, b)
            }
            "minecraft:biased_to_bottom" => {
                let (a, b) = range()?;
                HeightProvider::BiasedToBottom(a, b, opt_i32(v, "inner", 1)?)
            }
            "minecraft:very_biased_to_bottom" => {
                let (a, b) = range()?;
                HeightProvider::VeryBiasedToBottom(a, b, opt_i32(v, "inner", 1)?)
            }
            "minecraft:trapezoid" => {
                let (a, b) = range()?;
                HeightProvider::Trapezoid(a, b, opt_i32(v, "plateau", 0)?)
            }
            "minecraft:weighted_list" => {
                let list = get(v, "distribution")?.as_array().ok_or_else(|| DfError("distribution must be a list".into()))?;
                let mut out = Vec::new();
                for e in list {
                    out.push((HeightProvider::parse(get(e, "data")?)?, get_i32(e, "weight")?));
                }
                if out.iter().all(|(_, w)| *w <= 0) {
                    return err("weighted list must not be empty");
                }
                HeightProvider::WeightedList(out)
            }
            o => return err(format!("unknown height provider {o}")),
        })
    }

    pub fn sample(&self, r: &mut dyn Rng, c: &GenContext) -> i32 {
        use super::rand::{mth_next_int, random_between_inclusive};
        match self {
            HeightProvider::Constant(a) => a.resolve(c),
            HeightProvider::Uniform(a, b) => {
                let (min, max) = (a.resolve(c), b.resolve(c));
                if min > max { min } else { random_between_inclusive(r, min, max) }
            }
            HeightProvider::BiasedToBottom(a, b, inner) => {
                let (min, max) = (a.resolve(c), b.resolve(c));
                if max.wrapping_sub(min).wrapping_sub(*inner).wrapping_add(1) <= 0 {
                    return min;
                }
                let limit = r.next_int_bound(max - min - inner + 1);
                r.next_int_bound(limit + inner) + min
            }
            HeightProvider::VeryBiasedToBottom(a, b, inner) => {
                let (min, max) = (a.resolve(c), b.resolve(c));
                if max.wrapping_sub(min).wrapping_sub(*inner).wrapping_add(1) <= 0 {
                    return min;
                }
                let upper = mth_next_int(r, min + inner, max);
                let biased = mth_next_int(r, min, upper - 1);
                mth_next_int(r, min, biased - 1 + inner)
            }
            HeightProvider::Trapezoid(a, b, plateau) => {
                let (min, max) = (a.resolve(c), b.resolve(c));
                if min > max {
                    return min;
                }
                let range = max - min;
                if *plateau >= range {
                    return random_between_inclusive(r, min, max);
                }
                let start = (range - plateau) / 2;
                let end = range - start;
                min + random_between_inclusive(r, 0, end) + random_between_inclusive(r, 0, start)
            }
            HeightProvider::WeightedList(list) => {
                let total: i32 = list.iter().map(|(_, w)| *w).sum();
                let mut sel = r.next_int_bound(total);
                for (h, w) in list {
                    sel -= w;
                    if sel < 0 {
                        return h.sample(r, c);
                    }
                }
                unreachable!("weighted list selection exceeded total weight")
            }
        }
    }
}

/// A resolved biome holder set (`HolderSet<Biome>`): biome resource names.
#[derive(Clone, Debug, Default)]
pub struct BiomeNames(pub Vec<String>);

impl BiomeNames {
    /// vanilla: `RegistryCodecs.holderSet(Registries.BIOME)`: `#tag`, a single id, or a list of ids.
    pub fn parse(loader: &Loader, v: &Value) -> PResult<BiomeNames> {
        match v {
            Value::String(s) => {
                if let Some(t) = s.strip_prefix('#') {
                    Ok(BiomeNames(crate::tags::resolve_tag(loader, "worldgen/biome", t)?))
                } else {
                    Ok(BiomeNames(vec![normalize_id(s)]))
                }
            }
            Value::Array(a) => {
                let mut out = Vec::new();
                for e in a {
                    let s = e.as_str().ok_or_else(|| DfError("biome list entries must be ids".into()))?;
                    let n = normalize_id(s);
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
                Ok(BiomeNames(out))
            }
            _ => err("bad biome holder set"),
        }
    }
}

/// vanilla: `AbstractSpreadingStructurePlacement.FrequencyReductionMethod`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrequencyReduction {
    Default,
    LegacyType1,
    LegacyType2,
    LegacyType3,
}

impl FrequencyReduction {
    /// vanilla: `FrequencyReducer.shouldGenerate`.
    pub fn should_generate(self, seed: i64, salt: i32, x: i32, z: i32, probability: f32) -> bool {
        use super::rand::WorldgenRandom;
        match self {
            FrequencyReduction::Default => {
                let mut r = WorldgenRandom::legacy(0);
                r.set_large_feature_with_salt(seed, salt, x, z);
                r.next_float() < probability
            }
            FrequencyReduction::LegacyType1 => {
                let cx = x >> 4;
                let cz = z >> 4;
                let mut r = WorldgenRandom::legacy(0);
                r.set_seed(((cx ^ (cz << 4)) as i64) ^ seed);
                r.next_int();
                r.next_int_bound((1.0f32 / probability) as i32) == 0
            }
            FrequencyReduction::LegacyType2 => {
                let mut r = WorldgenRandom::legacy(0);
                r.set_large_feature_with_salt(seed, x, z, 10387320);
                r.next_float() < probability
            }
            FrequencyReduction::LegacyType3 => {
                let mut r = WorldgenRandom::legacy(0);
                r.set_large_feature_seed(seed, x, z);
                r.next_double() < probability as f64
            }
        }
    }
}

/// vanilla: `RandomSpreadType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpreadType {
    Linear,
    Triangular,
}

impl SpreadType {
    pub fn evaluate(self, r: &mut dyn Rng, limit: i32) -> i32 {
        match self {
            SpreadType::Linear => r.next_int_bound(limit),
            SpreadType::Triangular => (r.next_int_bound(limit) + r.next_int_bound(limit)) / 2,
        }
    }
}

/// Fields shared by spreading placements (`AbstractSpreadingStructurePlacement`).
#[derive(Clone, Debug)]
pub struct Spreading {
    pub locate_offset: (i32, i32, i32),
    pub frequency_reduction: FrequencyReduction,
    pub frequency: f32,
    pub salt: i32,
    /// `exclusion_zone`: (other structure set name, chunk count).
    pub exclusion_zone: Option<(String, i32)>,
}

#[derive(Clone, Debug)]
pub enum PlacementKind {
    RandomSpread { spacing: i32, separation: i32, spread: SpreadType },
    ConcentricRings { distance: i32, spread: i32, count: i32, preferred_biomes: BiomeNames },
}

/// vanilla: `StructurePlacement`.
#[derive(Clone, Debug)]
pub enum PlacementDef {
    Spreading(Spreading, PlacementKind),
    /// vanilla 26.3: `DimensionOriginStructurePlacement`.
    DimensionOrigin,
}

impl PlacementDef {
    pub fn parse(loader: &Loader, v: &Value) -> PResult<PlacementDef> {
        let ty = normalize_id(get_str(v, "type")?);
        if ty == "minecraft:dimension_origin" {
            return Ok(PlacementDef::DimensionOrigin);
        }
        let locate_offset = match v.get("locate_offset") {
            None => (0, 0, 0),
            Some(Value::Array(a)) if a.len() == 3 => {
                let c = |i: usize| as_i32(&a[i]).filter(|x| x.abs() <= 16).ok_or_else(|| DfError("bad locate_offset".into()));
                (c(0)?, c(1)?, c(2)?)
            }
            _ => return err("bad locate_offset"),
        };
        let frequency_reduction = match v.get("frequency_reduction_method").and_then(|x| x.as_str()) {
            None | Some("default") => FrequencyReduction::Default,
            Some("legacy_type_1") => FrequencyReduction::LegacyType1,
            Some("legacy_type_2") => FrequencyReduction::LegacyType2,
            Some("legacy_type_3") => FrequencyReduction::LegacyType3,
            Some(o) => return err(format!("unknown frequency reduction method {o}")),
        };
        let frequency = opt_f32(v, "frequency", 1.0)?;
        if !(0.0..=1.0).contains(&frequency) {
            return err("frequency outside [0, 1]");
        }
        let salt = get_i32(v, "salt")?;
        if salt < 0 {
            return err("salt must be non-negative");
        }
        let exclusion_zone = match v.get("exclusion_zone") {
            None => None,
            Some(z) => {
                let other =
                    get(z, "other_set")?.as_str().ok_or_else(|| DfError("inline exclusion_zone.other_set is unimplemented".into()))?;
                let count = get_i32(z, "chunk_count")?;
                if !(1..=16).contains(&count) {
                    return err("exclusion_zone.chunk_count outside [1, 16]");
                }
                Some((normalize_id(other), count))
            }
        };
        let sp = Spreading { locate_offset, frequency_reduction, frequency, salt, exclusion_zone };
        let kind = match ty.as_str() {
            "minecraft:random_spread" => {
                let spacing = get_i32(v, "spacing")?;
                let separation = get_i32(v, "separation")?;
                if !(0..=4096).contains(&spacing) || !(0..=4096).contains(&separation) {
                    return err("spacing/separation outside [0, 4096]");
                }
                if spacing <= separation {
                    return err("Spacing has to be larger than separation");
                }
                let spread = match v.get("spread_type").and_then(|x| x.as_str()) {
                    None | Some("linear") => SpreadType::Linear,
                    Some("triangular") => SpreadType::Triangular,
                    Some(o) => return err(format!("unknown spread type {o}")),
                };
                PlacementKind::RandomSpread { spacing, separation, spread }
            }
            "minecraft:concentric_rings" => {
                let distance = get_i32(v, "distance")?;
                let spread = get_i32(v, "spread")?;
                let count = get_i32(v, "count")?;
                if !(0..=1023).contains(&distance) || !(0..=1023).contains(&spread) || !(1..=4095).contains(&count) {
                    return err("concentric rings parameters out of range");
                }
                let preferred_biomes = BiomeNames::parse(loader, get(v, "preferred_biomes")?)?;
                PlacementKind::ConcentricRings { distance, spread, count, preferred_biomes }
            }
            o => return err(format!("unknown structure placement type {o}")),
        };
        Ok(PlacementDef::Spreading(sp, kind))
    }

    pub fn locate_offset(&self) -> (i32, i32, i32) {
        match self {
            PlacementDef::Spreading(s, _) => s.locate_offset,
            PlacementDef::DimensionOrigin => (0, 0, 0),
        }
    }
}

/// vanilla: `StructureSet`.
#[derive(Clone, Debug)]
pub struct StructureSetDef {
    pub name: String,
    /// (structure index into the registry, weight)
    pub structures: Vec<(usize, i32)>,
    pub placement: PlacementDef,
}

/// List all registry entry names in `data/*/<dir>/` sorted like a vanilla dynamic registry
/// (`TreeMap` over the file `Identifier`: path first, then namespace).
pub fn list_registry(loader: &Loader, dir: &str) -> Vec<String> {
    let src = loader.source();
    let mut out: Vec<(String, String)> = Vec::new();
    for path in src.list("data/") {
        let Some(rest) = path.strip_prefix("data/") else { continue };
        let Some((ns, rest)) = rest.split_once('/') else { continue };
        let Some(file) = rest.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) else { continue };
        if !file.ends_with(".json") {
            continue;
        }
        out.push((format!("{dir}/{file}"), ns.to_string()));
    }
    out.sort();
    out.dedup();
    out.into_iter()
        .map(|(p, ns)| {
            let id = p.strip_prefix(dir).unwrap_or(&p).trim_start_matches('/').trim_end_matches(".json").to_string();
            format!("{ns}:{id}")
        })
        .collect()
}
