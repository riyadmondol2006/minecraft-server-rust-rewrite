//! vanilla: `util.valueproviders` (`IntProvider`, `FloatProvider`), `heightproviders`
//! (`HeightProvider`), `VerticalAnchor`, `WorldGenerationContext` and `WeightedList` selection.

use serde_json::Value;

use crate::density::DfError;
use crate::density::parse::{PResult, float_value, int_value};
use crate::material::{Anchor, parse_anchor};
use crate::random::Rng;

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

pub(crate) fn get<'v>(v: &'v Value, key: &str) -> PResult<&'v Value> {
    v.get(key).ok_or_else(|| DfError(format!("missing field '{key}'")))
}

pub(crate) fn get_i32(v: &Value, key: &str) -> PResult<i32> {
    int_value(get(v, key)?).map_err(|e| DfError(format!("{key}: {}", e.0)))
}

pub(crate) fn get_f32(v: &Value, key: &str) -> PResult<f32> {
    float_value(get(v, key)?).map_err(|e| DfError(format!("{key}: {}", e.0)))
}

pub(crate) fn opt_i32(v: &Value, key: &str, default: i32) -> PResult<i32> {
    match v.get(key) {
        Some(x) => int_value(x).map_err(|e| DfError(format!("{key}: {}", e.0))),
        None => Ok(default),
    }
}

pub(crate) fn opt_bool(v: &Value, key: &str, default: bool) -> PResult<bool> {
    match v.get(key) {
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => err(format!("{key} must be a boolean")),
        None => Ok(default),
    }
}

pub(crate) fn type_name(v: &Value) -> PResult<String> {
    let t = v.get("type").and_then(|t| t.as_str()).ok_or_else(|| DfError("missing 'type'".into()))?;
    Ok(crate::density::parse::normalize_id(t))
}

/// vanilla: `WorldGenerationContext` (min gen Y, gen depth, sea level).
#[derive(Clone, Copy, Debug)]
pub struct GenContext {
    pub min_y: i32,
    pub height: i32,
    pub sea_level: i32,
}

impl GenContext {
    /// vanilla: `VerticalAnchor.resolveY`.
    pub fn resolve(&self, a: Anchor) -> i32 {
        match a {
            Anchor::Absolute(y) => y,
            Anchor::AboveBottom(o) => self.min_y.wrapping_add(o),
            Anchor::BelowTop(o) => (self.height - 1 + self.min_y).wrapping_sub(o),
            Anchor::RelativeToSeaLevel(o) => self.sea_level.wrapping_add(o),
        }
    }
}

/// vanilla: `DimensionType.MIN_Y..=MAX_Y` range check of `VerticalAnchor` codecs.
fn anchor(v: &Value) -> PResult<Anchor> {
    let a = parse_anchor(v)?;
    let n = match a {
        Anchor::Absolute(n) | Anchor::AboveBottom(n) | Anchor::BelowTop(n) | Anchor::RelativeToSeaLevel(n) => n,
    };
    if !(-2032..=2031).contains(&n) {
        return err(format!("vertical anchor value {n} out of range"));
    }
    Ok(a)
}

/// A non-empty weighted list (vanilla `WeightedList` with `getRandomOrThrow`).
#[derive(Clone, Debug)]
pub struct Weighted<T> {
    pub entries: Vec<(T, i32)>,
    pub total: i32,
}

impl<T> Weighted<T> {
    /// vanilla: `WeightedList` codec (`data` + `weight`, weight >= 0, total weight in int range).
    pub fn parse(v: &Value, mut item: impl FnMut(&Value) -> PResult<T>) -> PResult<Self> {
        let arr = v.as_array().ok_or_else(|| DfError("weighted list must be an array".into()))?;
        let mut entries = Vec::with_capacity(arr.len());
        let mut total: i64 = 0;
        for e in arr {
            let w = get_i32(e, "weight")?;
            if w < 0 {
                return err("weight must be non-negative");
            }
            total += w as i64;
            if total > i32::MAX as i64 {
                return err("sum of weights must be <= 2147483647");
            }
            entries.push((item(get(e, "data")?)?, w));
        }
        Ok(Weighted { entries, total: total as i32 })
    }
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
    /// vanilla: `WeightedList.getRandom`: `nextInt(totalWeight)` then a cumulative walk (the flat
    /// and compact selectors are equivalent). Empty lists draw nothing.
    pub fn pick<R: Rng + ?Sized>(&self, r: &mut R) -> Option<&T> {
        if self.total <= 0 {
            return None;
        }
        let mut i = r.next_int_bound(self.total);
        for (t, w) in &self.entries {
            i -= *w;
            if i < 0 {
                return Some(t);
            }
        }
        None
    }
}

/// vanilla: `IntProvider`.
#[derive(Clone, Debug)]
pub enum IntProvider {
    Constant(i32),
    Uniform(i32, i32),
    BiasedToBottom(i32, i32),
    VeryBiasedToBottom(i32, i32),
    Clamped(Box<IntProvider>, i32, i32),
    WeightedList(Weighted<IntProvider>, i32, i32),
    ClampedNormal { mean: f32, deviation: f32, min: i32, max: i32 },
    Trapezoid { min: i32, max: i32, plateau: i32 },
}

impl IntProvider {
    /// `IntProviders.CODEC` (an int or a typed object).
    pub fn parse(v: &Value) -> PResult<IntProvider> {
        if v.is_number() {
            return Ok(IntProvider::Constant(int_value(v)?));
        }
        let t = type_name(v)?;
        let check = |a: i32, b: i32| -> PResult<()> {
            if b < a {
                return err(format!("Max must be at least min, min_inclusive: {a}, max_inclusive: {b}"));
            }
            Ok(())
        };
        Ok(match t.as_str() {
            "minecraft:constant" => IntProvider::Constant(get_i32(v, "value")?),
            "minecraft:uniform" => {
                let (a, b) = (get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?);
                check(a, b)?;
                IntProvider::Uniform(a, b)
            }
            "minecraft:biased_to_bottom" => {
                let (a, b) = (get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?);
                check(a, b)?;
                IntProvider::BiasedToBottom(a, b)
            }
            "minecraft:very_biased_to_bottom" => {
                let (a, b) = (get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?);
                check(a, b)?;
                IntProvider::VeryBiasedToBottom(a, b)
            }
            "minecraft:clamped" => {
                let (a, b) = (get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?);
                check(a, b)?;
                IntProvider::Clamped(Box::new(IntProvider::parse(get(v, "source")?)?), a, b)
            }
            "minecraft:weighted_list" => {
                let list = Weighted::parse(get(v, "distribution")?, IntProvider::parse)?;
                if list.is_empty() {
                    return err("Weighted list must contain at least one entry with non-zero weight");
                }
                let mut min = i32::MAX;
                let mut max = i32::MIN;
                for (p, _) in &list.entries {
                    min = min.min(p.min_inclusive());
                    max = max.max(p.max_inclusive());
                }
                IntProvider::WeightedList(list, min, max)
            }
            "minecraft:clamped_normal" => {
                let (min, max) = (get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?);
                if max < min {
                    return err("Max must be larger than min");
                }
                IntProvider::ClampedNormal { mean: get_f32(v, "mean")?, deviation: get_f32(v, "deviation")?, min, max }
            }
            "minecraft:trapezoid" => {
                let (min, max, plateau) = (get_i32(v, "min")?, get_i32(v, "max")?, get_i32(v, "plateau")?);
                if max < min {
                    return err("Max must be larger than min");
                }
                if plateau > max - min {
                    return err("Plateau can at most be the full span");
                }
                IntProvider::Trapezoid { min, max, plateau }
            }
            other => return err(format!("unknown int provider type {other}")),
        })
    }

    /// `IntProviders.codec(min, max)` validation.
    pub fn parse_range(v: &Value, min: i32, max: i32) -> PResult<IntProvider> {
        let p = Self::parse(v)?;
        if p.min_inclusive() < min {
            return err(format!("Value provider too low: {min} [{}-{}]", p.min_inclusive(), p.max_inclusive()));
        }
        if p.max_inclusive() > max {
            return err(format!("Value provider too high: {max} [{}-{}]", p.min_inclusive(), p.max_inclusive()));
        }
        Ok(p)
    }

    pub fn min_inclusive(&self) -> i32 {
        match self {
            IntProvider::Constant(c) => *c,
            IntProvider::Uniform(a, _) | IntProvider::BiasedToBottom(a, _) | IntProvider::VeryBiasedToBottom(a, _) => *a,
            IntProvider::Clamped(s, a, _) => (*a).max(s.min_inclusive()),
            IntProvider::WeightedList(_, a, _) => *a,
            IntProvider::ClampedNormal { min, .. } => *min,
            IntProvider::Trapezoid { min, .. } => *min,
        }
    }

    pub fn max_inclusive(&self) -> i32 {
        match self {
            IntProvider::Constant(c) => *c,
            IntProvider::Uniform(_, b) | IntProvider::BiasedToBottom(_, b) | IntProvider::VeryBiasedToBottom(_, b) => *b,
            IntProvider::Clamped(s, _, b) => (*b).min(s.max_inclusive()),
            IntProvider::WeightedList(_, _, b) => *b,
            IntProvider::ClampedNormal { max, .. } => *max,
            IntProvider::Trapezoid { max, .. } => *max,
        }
    }

    pub fn sample<R: Rng + ?Sized>(&self, r: &mut R) -> i32 {
        match self {
            IntProvider::Constant(c) => *c,
            IntProvider::Uniform(a, b) => r.next_int_between_inclusive(*a, *b),
            IntProvider::BiasedToBottom(a, b) => {
                let inner = r.next_int_bound(b.wrapping_sub(*a).wrapping_add(1)).wrapping_add(1);
                a.wrapping_add(r.next_int_bound(inner))
            }
            IntProvider::VeryBiasedToBottom(a, b) => {
                let i1 = r.next_int_bound(b.wrapping_sub(*a).wrapping_add(1)).wrapping_add(1);
                let i2 = r.next_int_bound(i1).wrapping_add(1);
                a.wrapping_add(r.next_int_bound(i2))
            }
            IntProvider::Clamped(s, a, b) => s.sample(r).max(*a).min(*b),
            IntProvider::WeightedList(list, _, _) => match list.pick(r) {
                Some(p) => p.sample(r),
                None => 0,
            },
            IntProvider::ClampedNormal { mean, deviation, min, max } => {
                java_f2i(clamp_f(normal(r, *mean, *deviation), *min as f32, *max as f32))
            }
            IntProvider::Trapezoid { min, max, plateau } => {
                if *plateau == 0 && *max == min.wrapping_neg() {
                    let a = r.next_int_bound(max.wrapping_add(1));
                    return a.wrapping_sub(r.next_int_bound(max.wrapping_add(1)));
                }
                let range = max - min;
                if *plateau == range {
                    return r.next_int_between_inclusive(*min, *max);
                }
                let plateau_start = (range - plateau) / 2;
                let plateau_end = range - plateau_start;
                let a = r.next_int_between_inclusive(0, plateau_end);
                min + a + r.next_int_between_inclusive(0, plateau_start)
            }
        }
    }
}

/// Java `(int)` of a float (truncation, NaN -> 0, saturating).
#[inline]
pub fn java_f2i(f: f32) -> i32 {
    f as i32
}

/// vanilla: `Mth.clamp(float, float, float)`.
#[inline]
pub fn clamp_f(v: f32, min: f32, max: f32) -> f32 {
    if v < min { min } else { crate::mth::min_f(v, max) }
}

/// vanilla: `Mth.normal`.
#[inline]
pub fn normal<R: Rng + ?Sized>(r: &mut R, mean: f32, deviation: f32) -> f32 {
    mean + (r.next_gaussian() as f32) * deviation
}

/// vanilla: `Mth.randomBetween(random, min, maxExclusive)`.
#[inline]
pub fn random_between<R: Rng + ?Sized>(r: &mut R, min: f32, max_exclusive: f32) -> f32 {
    r.next_float() * (max_exclusive - min) + min
}

/// vanilla: `Mth.nextInt(random, min, max)` (returns `min` when `min >= max`).
#[inline]
pub fn mth_next_int<R: Rng + ?Sized>(r: &mut R, min: i32, max: i32) -> i32 {
    if min >= max {
        return min;
    }
    r.next_int_bound(max.wrapping_sub(min).wrapping_add(1)).wrapping_add(min)
}

/// vanilla: `Mth.nextFloat(random, min, max)`.
#[inline]
pub fn mth_next_float<R: Rng + ?Sized>(r: &mut R, min: f32, max: f32) -> f32 {
    if min >= max {
        return min;
    }
    r.next_float() * (max - min) + min
}

/// vanilla: `FloatProvider`.
#[derive(Clone, Debug)]
pub enum FloatProvider {
    Constant(f32),
    Uniform(f32, f32),
    ClampedNormal { mean: f32, deviation: f32, min: f32, max: f32 },
    Trapezoid { min: f32, max: f32, plateau: f32 },
}

impl FloatProvider {
    /// `FloatProviders.CODEC` (a float or a typed object).
    pub fn parse(v: &Value) -> PResult<FloatProvider> {
        if v.is_number() {
            return Ok(FloatProvider::Constant(float_value(v)?));
        }
        let t = type_name(v)?;
        Ok(match t.as_str() {
            "minecraft:constant" => FloatProvider::Constant(get_f32(v, "value")?),
            "minecraft:uniform" => {
                let (a, b) = (get_f32(v, "min_inclusive")?, get_f32(v, "max_exclusive")?);
                if b <= a {
                    return err("Max must be larger than min");
                }
                FloatProvider::Uniform(a, b)
            }
            "minecraft:clamped_normal" => {
                let (min, max) = (get_f32(v, "min")?, get_f32(v, "max")?);
                if max < min {
                    return err("Max must be larger than min");
                }
                FloatProvider::ClampedNormal { mean: get_f32(v, "mean")?, deviation: get_f32(v, "deviation")?, min, max }
            }
            "minecraft:trapezoid" => {
                let (min, max, plateau) = (get_f32(v, "min")?, get_f32(v, "max")?, get_f32(v, "plateau")?);
                if max < min {
                    return err("Max must be larger than min");
                }
                if plateau > max - min {
                    return err("Plateau can at most be the full span");
                }
                FloatProvider::Trapezoid { min, max, plateau }
            }
            other => return err(format!("unknown float provider type {other}")),
        })
    }

    /// `FloatProviders.codec(min, max)` validation.
    pub fn parse_range(v: &Value, min: f32, max: f32) -> PResult<FloatProvider> {
        let p = Self::parse(v)?;
        if p.min() < min {
            return err(format!("Value provider too low: {min}"));
        }
        if p.max() > max {
            return err(format!("Value provider too high: {max}"));
        }
        Ok(p)
    }

    pub fn min(&self) -> f32 {
        match self {
            FloatProvider::Constant(c) => *c,
            FloatProvider::Uniform(a, _) => *a,
            FloatProvider::ClampedNormal { min, .. } | FloatProvider::Trapezoid { min, .. } => *min,
        }
    }

    pub fn max(&self) -> f32 {
        match self {
            FloatProvider::Constant(c) => *c,
            FloatProvider::Uniform(_, b) => *b,
            FloatProvider::ClampedNormal { max, .. } | FloatProvider::Trapezoid { max, .. } => *max,
        }
    }

    pub fn sample<R: Rng + ?Sized>(&self, r: &mut R) -> f32 {
        match self {
            FloatProvider::Constant(c) => *c,
            FloatProvider::Uniform(a, b) => random_between(r, *a, *b),
            FloatProvider::ClampedNormal { mean, deviation, min, max } => clamp_f(normal(r, *mean, *deviation), *min, *max),
            FloatProvider::Trapezoid { min, max, plateau } => {
                let range = max - min;
                let plateau_start = (range - plateau) / 2.0;
                let plateau_end = range - plateau_start;
                let a = r.next_float() * plateau_end;
                min + a + r.next_float() * plateau_start
            }
        }
    }
}

/// vanilla: `HeightProvider`.
#[derive(Clone, Debug)]
pub enum HeightProvider {
    Constant(Anchor),
    Uniform(Anchor, Anchor),
    BiasedToBottom(Anchor, Anchor, i32),
    VeryBiasedToBottom(Anchor, Anchor, i32),
    Trapezoid(Anchor, Anchor, i32),
    WeightedList(Weighted<HeightProvider>),
}

impl HeightProvider {
    /// `HeightProvider.CODEC` (a vertical anchor or a typed object).
    pub fn parse(v: &Value) -> PResult<HeightProvider> {
        if v.get("type").is_none() {
            return Ok(HeightProvider::Constant(anchor(v)?));
        }
        let t = type_name(v)?;
        let inner = |v: &Value| -> PResult<i32> {
            let i = opt_i32(v, "inner", 1)?;
            if i < 1 {
                return err("inner must be >= 1");
            }
            Ok(i)
        };
        Ok(match t.as_str() {
            "minecraft:constant" => HeightProvider::Constant(anchor(get(v, "value")?)?),
            "minecraft:uniform" => HeightProvider::Uniform(anchor(get(v, "min_inclusive")?)?, anchor(get(v, "max_inclusive")?)?),
            "minecraft:biased_to_bottom" => {
                HeightProvider::BiasedToBottom(anchor(get(v, "min_inclusive")?)?, anchor(get(v, "max_inclusive")?)?, inner(v)?)
            }
            "minecraft:very_biased_to_bottom" => {
                HeightProvider::VeryBiasedToBottom(anchor(get(v, "min_inclusive")?)?, anchor(get(v, "max_inclusive")?)?, inner(v)?)
            }
            "minecraft:trapezoid" => {
                HeightProvider::Trapezoid(anchor(get(v, "min_inclusive")?)?, anchor(get(v, "max_inclusive")?)?, opt_i32(v, "plateau", 0)?)
            }
            "minecraft:weighted_list" => {
                let list = Weighted::parse(get(v, "distribution")?, HeightProvider::parse)?;
                if list.is_empty() {
                    return err("Weighted list must contain at least one entry with non-zero weight");
                }
                HeightProvider::WeightedList(list)
            }
            other => return err(format!("unknown height provider type {other}")),
        })
    }

    pub fn sample<R: Rng + ?Sized>(&self, r: &mut R, ctx: &GenContext) -> i32 {
        match self {
            HeightProvider::Constant(a) => ctx.resolve(*a),
            HeightProvider::Uniform(a, b) => {
                let (min, max) = (ctx.resolve(*a), ctx.resolve(*b));
                if min > max {
                    return min;
                }
                r.next_int_between_inclusive(min, max)
            }
            HeightProvider::BiasedToBottom(a, b, inner) => {
                let (min, max) = (ctx.resolve(*a), ctx.resolve(*b));
                if max - min - inner < 0 {
                    return min;
                }
                let limit = r.next_int_bound(max - min - inner + 1);
                r.next_int_bound(limit + inner) + min
            }
            HeightProvider::VeryBiasedToBottom(a, b, inner) => {
                let (min, max) = (ctx.resolve(*a), ctx.resolve(*b));
                if max - min - inner < 0 {
                    return min;
                }
                let upper = mth_next_int(r, min + inner, max);
                let biased = mth_next_int(r, min, upper - 1);
                mth_next_int(r, min, biased - 1 + inner)
            }
            HeightProvider::Trapezoid(a, b, plateau) => {
                let (min, max) = (ctx.resolve(*a), ctx.resolve(*b));
                if min > max {
                    return min;
                }
                let range = max - min;
                if *plateau >= range {
                    return r.next_int_between_inclusive(min, max);
                }
                let plateau_start = (range - plateau) / 2;
                let plateau_end = range - plateau_start;
                let x = r.next_int_between_inclusive(0, plateau_end);
                min + x + r.next_int_between_inclusive(0, plateau_start)
            }
            HeightProvider::WeightedList(list) => match list.pick(r) {
                Some(p) => p.sample(r, ctx),
                None => ctx.resolve(Anchor::Absolute(0)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::LegacyRandom;
    use serde_json::json;

    #[test]
    fn parses_vanilla_forms() {
        assert!(matches!(IntProvider::parse(&json!(5)).unwrap(), IntProvider::Constant(5)));
        let w =
            IntProvider::parse(&json!({"type":"minecraft:weighted_list","distribution":[{"data":0,"weight":19},{"data":1,"weight":1}]}))
                .unwrap();
        assert_eq!((w.min_inclusive(), w.max_inclusive()), (0, 1));
        assert!(IntProvider::parse(&json!({"type":"minecraft:uniform","min_inclusive":3,"max_inclusive":1})).is_err());
        let h = HeightProvider::parse(&json!({"above_bottom": 8})).unwrap();
        let ctx = GenContext { min_y: -64, height: 384, sea_level: 63 };
        assert_eq!(h.sample(&mut LegacyRandom::new(1), &ctx), -56);
        let h = HeightProvider::parse(&json!({"type":"minecraft:uniform","min_inclusive":{"absolute":0},"max_inclusive":{"below_top":1}}))
            .unwrap();
        let mut r = LegacyRandom::new(7);
        for _ in 0..100 {
            let y = h.sample(&mut r, &ctx);
            assert!((0..=318).contains(&y));
        }
    }
}
