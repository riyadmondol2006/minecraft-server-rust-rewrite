//! vanilla: `feature.stateproviders.BlockStateProvider` and all its types.

use std::sync::Arc;

use mc_data::BlockState;
use serde_json::Value;

use super::FeatureLoader;
use super::blocks::{self, Dir};
use super::predicate::{BlockList, BlockPredicate};
use crate::density::DfError;
use crate::density::parse::{PResult, float_value};
use crate::noise::{Noise, NormalNoiseDef};
use crate::random::{LegacyRandom, RandomSource, Rng};
use crate::region::WorldGenRegion;
use crate::valueprov::{IntProvider, Weighted, get, get_f32, type_name};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

pub struct NoiseBase {
    noise: Noise,
    scale: f32,
}

impl std::fmt::Debug for NoiseBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NoiseBase(scale={})", self.scale)
    }
}

impl NoiseBase {
    fn parse(v: &Value) -> PResult<NoiseBase> {
        let seed = get(v, "seed")?.as_i64().ok_or_else(|| DfError("seed must be a long".into()))?;
        let def: NormalNoiseDef = crate::density::parse::parse_noise(get(v, "noise")?)?;
        let scale = get_f32(v, "scale")?;
        let noise = def.create(&mut RandomSource::Legacy(LegacyRandom::new(seed))).map_err(DfError)?;
        Ok(NoiseBase { noise, scale })
    }
    /// vanilla `NoiseBasedStateProvider.getNoiseValue(pos, scale)`.
    fn value(&self, x: i32, y: i32, z: i32, scale: f64) -> f32 {
        self.noise.get(x as f64 * scale, y as f64 * scale, z as f64 * scale)
    }
}

/// vanilla `NoiseProvider.getRandomState(states, noiseValue)`.
fn pick_by_noise(states: &[BlockState], noise_value: f32) -> BlockState {
    let p = crate::valueprov::clamp_f((1.0f32 + noise_value) / 2.0f32, 0.0, 0.9999);
    states[((p * states.len() as f32) as i32).max(0) as usize % states.len().max(1)]
}

/// vanilla `BlockStateProvider`.
#[derive(Debug)]
pub enum Provider {
    Simple(BlockState),
    Weighted(Weighted<BlockState>),
    RandomBlock(BlockList),
    RandomizedInt {
        source: Arc<Provider>,
        property: String,
        values: IntProvider,
    },
    Rotated {
        state: Arc<Provider>,
        direction: Option<Dir>,
    },
    RuleBased {
        fallback: Option<Arc<Provider>>,
        rules: Vec<(BlockPredicate, Arc<Provider>)>,
    },
    CopyProperties(Arc<Provider>),
    Noise {
        base: NoiseBase,
        states: Vec<BlockState>,
    },
    DualNoise {
        base: NoiseBase,
        states: Vec<BlockState>,
        variety: (i32, i32),
        slow: Noise,
        slow_scale: f32,
    },
    NoiseThreshold {
        base: NoiseBase,
        threshold: f32,
        high_chance: f32,
        default_state: BlockState,
        low: Vec<BlockState>,
        high: Vec<BlockState>,
    },
}

impl Provider {
    /// `BlockStateProvider.DIRECT_CODEC` (a full block state object, or a typed provider).
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Provider> {
        if v.get("type").is_none() {
            return Ok(Provider::Simple(l.block_state(v)?));
        }
        let t = type_name(v)?;
        let states = |key: &str| -> PResult<Vec<BlockState>> {
            let a = get(v, key)?.as_array().ok_or_else(|| DfError(format!("{key} must be a list")))?;
            a.iter().map(|x| l.block_state(x)).collect()
        };
        Ok(match t.as_str() {
            "minecraft:simple" => Provider::Simple(l.block_state(get(v, "state")?)?),
            "minecraft:weighted" => {
                let w = Weighted::parse(get(v, "entries")?, |x| l.block_state(x))?;
                if w.is_empty() {
                    return err("Weighted list must contain at least one entry with non-zero weight");
                }
                Provider::Weighted(w)
            }
            "minecraft:random_block" => Provider::RandomBlock(l.block_list(get(v, "blocks")?)?),
            "minecraft:randomized_int" => Provider::RandomizedInt {
                source: l.provider(get(v, "source")?)?,
                property: get(v, "property")?.as_str().ok_or_else(|| DfError("property must be a string".into()))?.to_string(),
                values: IntProvider::parse(get(v, "values")?)?,
            },
            "minecraft:rotated" => Provider::Rotated {
                state: l.provider(get(v, "state")?)?,
                direction: match v.get("direction") {
                    Some(d) => Some(d.as_str().and_then(Dir::from_name).ok_or_else(|| DfError("bad direction".into()))?),
                    None => None,
                },
            },
            "minecraft:rule_based" => {
                let fallback = match v.get("fallback") {
                    Some(f) => Some(l.provider(f)?),
                    None => None,
                };
                let a = get(v, "rules")?.as_array().ok_or_else(|| DfError("rules must be a list".into()))?;
                let mut rules = Vec::with_capacity(a.len());
                for r in a {
                    rules.push((BlockPredicate::parse(l, get(r, "if_true")?)?, l.provider(get(r, "then")?)?));
                }
                Provider::RuleBased { fallback, rules }
            }
            "minecraft:copy_properties" => Provider::CopyProperties(l.provider(get(v, "source")?)?),
            "minecraft:noise" => {
                let s = states("states")?;
                if s.is_empty() {
                    return err("states must not be empty");
                }
                Provider::Noise { base: NoiseBase::parse(v)?, states: s }
            }
            "minecraft:dual_noise" => {
                let s = states("states")?;
                if s.is_empty() {
                    return err("states must not be empty");
                }
                let var = get(v, "variety")?;
                let variety = match var {
                    Value::Array(a) if a.len() == 2 => (crate::density::parse::int_value(&a[0])?, crate::density::parse::int_value(&a[1])?),
                    Value::Object(_) => {
                        (crate::valueprov::get_i32(var, "min_inclusive")?, crate::valueprov::get_i32(var, "max_inclusive")?)
                    }
                    _ => return err("bad variety"),
                };
                let slow_def = crate::density::parse::parse_noise(get(v, "slow_noise")?)?;
                let seed = get(v, "seed")?.as_i64().ok_or_else(|| DfError("seed must be a long".into()))?;
                let slow = slow_def.create(&mut RandomSource::Legacy(LegacyRandom::new(seed))).map_err(DfError)?;
                Provider::DualNoise {
                    base: NoiseBase::parse(v)?,
                    states: s,
                    variety,
                    slow,
                    slow_scale: float_value(get(v, "slow_scale")?)?,
                }
            }
            "minecraft:noise_threshold" => {
                let low = states("low_states")?;
                let high = states("high_states")?;
                if low.is_empty() || high.is_empty() {
                    return err("low_states/high_states must not be empty");
                }
                Provider::NoiseThreshold {
                    base: NoiseBase::parse(v)?,
                    threshold: get_f32(v, "threshold")?,
                    high_chance: get_f32(v, "high_chance")?,
                    default_state: l.block_state(get(v, "default_state")?)?,
                    low,
                    high,
                }
            }
            other => return err(format!("unknown block state provider {other}")),
        })
    }

    /// vanilla `getState(level, random, pos)`.
    pub fn get_state(&self, r: &WorldGenRegion, rnd: &mut dyn Rng, x: i32, y: i32, z: i32) -> BlockState {
        match self {
            Provider::RandomBlock(_) | Provider::RuleBased { .. } => {
                self.get_optional_state(r, rnd, x, y, z).unwrap_or_else(|| r.block(x, y, z))
            }
            _ => self.get_optional_state(r, rnd, x, y, z).unwrap_or(BlockState::AIR),
        }
    }

    /// vanilla `getOptionalState(level, random, pos)` (`None` only for `random_block` with an
    /// empty set and `rule_based` without a matching rule / fallback).
    pub fn get_optional_state(&self, r: &WorldGenRegion, rnd: &mut dyn Rng, x: i32, y: i32, z: i32) -> Option<BlockState> {
        Some(match self {
            Provider::Simple(s) => *s,
            Provider::Weighted(w) => *w.pick(rnd)?,
            Provider::RandomBlock(list) => {
                if list.list.is_empty() {
                    return None;
                }
                list.list[rnd.next_int_bound(list.list.len() as i32) as usize].default_state()
            }
            Provider::RandomizedInt { source, property, values } => {
                let s = source.get_state(r, rnd, x, y, z);
                match s.get(property) {
                    Some(_)
                        if s.block()
                            .properties()
                            .any(|p| p.name == property.as_str() && p.values.iter().all(|v| v.parse::<i32>().is_ok())) =>
                    {
                        let v = values.sample(rnd);
                        blocks::set_int(s, property, v)
                    }
                    _ => s,
                }
            }
            Provider::Rotated { state, direction } => {
                let d = match direction {
                    Some(d) => *d,
                    None => blocks::random_direction(rnd),
                };
                let s = state.get_state(r, rnd, x, y, z);
                let s = try_set(s, "axis", d.axis_name());
                let s = try_set(s, "facing", d.name());
                if d.is_horizontal() { try_set_horizontal_facing(s, d) } else { s }
            }
            Provider::RuleBased { fallback, rules } => {
                for (pred, then) in rules {
                    if pred.test(r, x, y, z)
                        && let Some(s) = then.get_optional_state(r, rnd, x, y, z)
                    {
                        return Some(s);
                    }
                }
                return fallback.as_ref()?.get_optional_state(r, rnd, x, y, z);
            }
            Provider::CopyProperties(source) => {
                let s = source.get_state(r, rnd, x, y, z);
                with_properties_of(s, r.block(x, y, z))
            }
            Provider::Noise { base, states } => pick_by_noise(states, base.value(x, y, z, base.scale as f64)),
            Provider::DualNoise { base, states, variety, slow, slow_scale } => {
                let slow_value = |x: i32, y: i32, z: i32| -> f32 {
                    slow.get((x as f32 * slow_scale) as f64, (y as f32 * slow_scale) as f64, (z as f32 * slow_scale) as f64)
                };
                let variety_noise = slow_value(x, y, z) as f64;
                let local = crate::mth::clamped_map_d(variety_noise, -1.0, 1.0, variety.0 as f64, (variety.1 + 1) as f64) as i32;
                let mut possible = Vec::with_capacity(local.max(0) as usize);
                for i in 0..local {
                    possible.push(pick_by_noise(
                        states,
                        slow_value(x.wrapping_add(i.wrapping_mul(54545)), y, z.wrapping_add(i.wrapping_mul(34234))),
                    ));
                }
                if possible.is_empty() {
                    return Some(BlockState::AIR);
                }
                pick_by_noise(&possible, base.value(x, y, z, base.scale as f64))
            }
            Provider::NoiseThreshold { base, threshold, high_chance, default_state, low, high } => {
                let local = base.value(x, y, z, base.scale as f64) as f64;
                if local < *threshold as f64 {
                    low[rnd.next_int_bound(low.len() as i32) as usize]
                } else if rnd.next_float() < *high_chance {
                    high[rnd.next_int_bound(high.len() as i32) as usize]
                } else {
                    *default_state
                }
            }
        })
    }
}

/// vanilla `StateHolder.trySetValue` (no-op when the property is absent).
pub fn try_set(s: BlockState, name: &str, value: &str) -> BlockState {
    s.with(name, value).unwrap_or(s)
}

/// `trySetValue(HORIZONTAL_FACING, d)` — the horizontal facing property is also named `facing`.
fn try_set_horizontal_facing(s: BlockState, d: Dir) -> BlockState {
    try_set(s, "facing", d.name())
}

/// vanilla `BlockState.withPropertiesOf(source)`: copy every property the target also has.
pub fn with_properties_of(target: BlockState, source: BlockState) -> BlockState {
    let mut s = target;
    for (k, v) in source.properties() {
        if let Some(n) = s.with(k, v) {
            s = n;
        }
    }
    s
}
