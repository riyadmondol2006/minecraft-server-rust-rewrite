//! vanilla: `NoiseGeneratorSettings`, `NoiseSettings`, `NoiseRouter`, `Aquifer.Config`,
//! `DimensionType` (height only) and world-preset dimension lookup.

use mc_data::{Block, BlockState};
use serde_json::Value;

use crate::density::parse::{field, int_value, normalize_id, Loader, PResult};
use crate::density::{DfArc, DfError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoiseSettings {
    pub min_y: i32,
    pub height: i32,
}

impl NoiseSettings {
    /// vanilla: `NoiseSettings.clampToHeightAccessor`.
    pub fn clamp_to(&self, dim_min_y: i32, dim_height: i32) -> NoiseSettings {
        let new_min = self.min_y.max(dim_min_y);
        let new_height = (self.min_y + self.height).min(dim_min_y + dim_height) - new_min;
        NoiseSettings { min_y: new_min, height: new_height }
    }
}

#[derive(Clone, Debug)]
pub struct NoiseRouterDef {
    pub temperature: DfArc,
    pub vegetation: DfArc,
    pub continents: DfArc,
    pub erosion: DfArc,
    pub depth: DfArc,
    pub ridges: DfArc,
    pub chunk_surface_level: DfArc,
    pub final_density: DfArc,
}

#[derive(Clone, Debug)]
pub struct AquiferConfig {
    pub barrier: DfArc,
    pub floodedness: DfArc,
    pub spread: DfArc,
    pub lava: DfArc,
    pub exclusion: DfArc,
    pub surface_level: DfArc,
}

#[derive(Clone, Debug)]
pub struct NoiseGeneratorSettings {
    pub noise: NoiseSettings,
    pub default_block: BlockState,
    pub default_fluid: BlockState,
    pub router: NoiseRouterDef,
    pub material_rule: Value,
    pub sea_level: i32,
    pub aquifers: Option<AquiferConfig>,
    pub legacy_random_source: bool,
    /// vanilla `spawn_target`: per `SpawnTargetPoint`, density function + climate parameter.
    pub spawn_target: Vec<Vec<(DfArc, crate::climate::Param)>>,
}

/// vanilla `Climate.Parameter.CODEC` (`ExtraCodecs.intervalCodec(floatRange(-2, 2), "min",
/// "max")`: a number, `[min, max]` or `{"min", "max"}`).
fn parse_climate_param(v: &Value) -> PResult<crate::climate::Param> {
    let num = |v: &Value| -> PResult<f32> {
        let f = v.as_f64().ok_or_else(|| DfError("climate parameter must be a number".into()))? as f32;
        if !(-2.0..=2.0).contains(&f) {
            return Err(DfError(format!("climate parameter {f} outside [-2, 2]")));
        }
        Ok(f)
    };
    let (min, max) = match v {
        Value::Array(a) if a.len() == 2 => (num(&a[0])?, num(&a[1])?),
        Value::Object(o) => (num(o.get("min").unwrap_or(&Value::Null))?, num(o.get("max").unwrap_or(&Value::Null))?),
        other => {
            let f = num(other)?;
            (f, f)
        }
    };
    if min > max {
        return Err(DfError(format!("Cannon construct interval, min > max ({min} > {max})")));
    }
    Ok(crate::climate::Param::span(min, max))
}

/// vanilla: `BlockState.CODEC` (block id, or `{"id": ..., "Properties": {...}}`).
pub fn parse_block_state(v: &Value) -> PResult<BlockState> {
    let (name, props) = match v {
        Value::String(s) => (s.as_str(), None),
        Value::Object(o) => {
            let id = o.get("id").or_else(|| o.get("Name")).and_then(|x| x.as_str());
            let id = id.ok_or_else(|| DfError("block state needs an id".into()))?;
            (id, o.get("Properties").and_then(|p| p.as_object()))
        }
        _ => return Err(DfError("expected block state".into())),
    };
    let id = normalize_id(name);
    let block = if id.starts_with("minecraft:") { Block::from_name(&id) } else { None };
    let block = block.ok_or_else(|| DfError(format!("unknown block {id}")))?;
    let mut state = block.default_state();
    if let Some(props) = props {
        for (k, val) in props {
            let s = val.as_str().ok_or_else(|| DfError(format!("property {k} must be a string")))?;
            state = state.with(k, s).ok_or_else(|| DfError(format!("invalid property {k}={s} for {id}")))?;
        }
    }
    Ok(state)
}

impl NoiseGeneratorSettings {
    /// Load `minecraft:worldgen/noise_settings/<name>`.
    pub fn load(loader: &Loader, name: &str) -> PResult<NoiseGeneratorSettings> {
        let v = loader.read_json("worldgen/noise_settings", name)?;
        Self::parse(loader, &v).map_err(|e| DfError(format!("noise settings {name}: {}", e.0)))
    }

    pub fn parse(loader: &Loader, v: &Value) -> PResult<NoiseGeneratorSettings> {
        let noise = field(v, "noise")?;
        let min_y = int_value(field(noise, "min_y")?)?;
        let height = int_value(field(noise, "height")?)?;
        if !(-2032..=2031).contains(&min_y) || !(0..=4064).contains(&height) {
            return Err(DfError("noise min_y/height out of range".into()));
        }
        if min_y + height > 2032 || height % 16 != 0 || min_y % 16 != 0 {
            return Err(DfError("invalid noise min_y/height".into()));
        }
        let r = field(v, "noise_router")?;
        let df = |k: &str| -> PResult<DfArc> { loader.parse_df(field(r, k)?, 0) };
        let router = NoiseRouterDef {
            temperature: df("temperature")?,
            vegetation: df("vegetation")?,
            continents: df("continents")?,
            erosion: df("erosion")?,
            depth: df("depth")?,
            ridges: df("ridges")?,
            chunk_surface_level: df("chunk_surface_level")?,
            final_density: df("final_density")?,
        };
        let aquifers = match v.get("aquifers") {
            None => None,
            Some(a) => {
                let df = |k: &str| -> PResult<DfArc> { loader.parse_df(field(a, k)?, 0) };
                Some(AquiferConfig {
                    barrier: df("barrier")?,
                    floodedness: df("fluid_level_floodedness")?,
                    spread: df("fluid_level_spread")?,
                    lava: df("lava")?,
                    exclusion: df("exclusion")?,
                    surface_level: df("surface_level")?,
                })
            }
        };
        Ok(NoiseGeneratorSettings {
            noise: NoiseSettings { min_y, height },
            default_block: parse_block_state(field(v, "default_block")?)?,
            default_fluid: parse_block_state(field(v, "default_fluid")?)?,
            router,
            material_rule: field(v, "material_rule")?.clone(),
            sea_level: int_value(field(v, "sea_level")?)?,
            aquifers,
            legacy_random_source: field(v, "legacy_random_source")?
                .as_bool()
                .ok_or_else(|| DfError("legacy_random_source must be a boolean".into()))?,
            spawn_target: match v.get("spawn_target") {
                None => Vec::new(),
                Some(Value::Array(points)) => {
                    let mut out = Vec::with_capacity(points.len());
                    for p in points {
                        let o = p.as_object().ok_or_else(|| DfError("spawn_target entries must be objects".into()))?;
                        let mut point = Vec::with_capacity(o.len());
                        for (k, pv) in o {
                            point.push((loader.parse_df(&Value::String(k.clone()), 0)?, parse_climate_param(pv)?));
                        }
                        out.push(point);
                    }
                    out
                }
                Some(_) => return Err(DfError("spawn_target must be a list".into())),
            },
        })
    }
}

/// The parts of a level stem the noise generator needs.
#[derive(Clone, Debug)]
pub struct DimensionDef {
    pub min_y: i32,
    pub height: i32,
    /// `dimension_type.has_skylight`.
    pub has_skylight: bool,
    /// `dimension_type.has_ceiling`.
    pub has_ceiling: bool,
    pub settings_name: String,
    pub biome_source: Value,
}

/// Resolve `dimension` (e.g. `minecraft:overworld`) through `worldgen/world_preset/<preset>`.
pub fn load_dimension(loader: &Loader, preset: &str, dimension: &str) -> PResult<DimensionDef> {
    let p = loader.read_json("worldgen/world_preset", preset)?;
    let dims = field(&p, "dimensions")?;
    let dim_id = normalize_id(dimension);
    let stem = dims
        .get(&dim_id)
        .or_else(|| dims.get(dimension))
        .ok_or_else(|| DfError(format!("world preset {preset} has no dimension {dim_id}")))?;
    let ty = field(stem, "type")?;
    let ty_v = match ty {
        Value::String(s) => loader.read_json("dimension_type", s)?,
        Value::Object(_) => ty.clone(),
        _ => return Err(DfError("bad dimension type".into())),
    };
    let min_y = int_value(field(&ty_v, "min_y")?)?;
    let height = int_value(field(&ty_v, "height")?)?;
    let has_skylight = ty_v.get("has_skylight").and_then(|v| v.as_bool()).unwrap_or(true);
    let has_ceiling = ty_v.get("has_ceiling").and_then(|v| v.as_bool()).unwrap_or(false);
    let generator = field(stem, "generator")?;
    let gtype = normalize_id(field(generator, "type")?.as_str().unwrap_or(""));
    if gtype != "minecraft:noise" {
        return Err(DfError(format!("unimplemented: generator type {gtype} (only minecraft:noise)")));
    }
    let settings_name = match field(generator, "settings")? {
        Value::String(s) => normalize_id(s),
        _ => return Err(DfError("unimplemented: inline noise settings in world preset".into())),
    };
    Ok(DimensionDef { min_y, height, has_skylight, has_ceiling, settings_name, biome_source: field(generator, "biome_source")?.clone() })
}
