//! Context number providers (vanilla 26.3 `ContextIntProvider` / `ContextFloatProvider` and
//! their types in `providers.number.ints` / `floats`).
//!
//! `get_int_unsafe` mirrors vanilla's `ArithmeticException` paths with `Err(Arith)`; `get_int`
//! maps them to 0 like vanilla `getInt`. Float results that are not finite read as 0 through
//! `get_float` (vanilla `getFloat`).
//!
//! OWNERSHIP: agent C.

use std::sync::Arc;

use serde_json::Value;

use super::{Holder, LootContext, condition::Condition, next_float_between, next_int_between, parse_holder};
use crate::enchant::LevelBasedValue;
use crate::predicate::{PResult, Tags, obj};

/// vanilla `ArithmeticException`
#[derive(Debug, Clone, Copy)]
pub struct Arith;

type R<T> = Result<T, Arith>;

/// Weighted list (vanilla `WeightedList<Holder<T>>`, entries `{data, weight}`).
#[derive(Clone, Debug)]
pub struct Weighted<T> {
    pub items: Vec<(Holder<T>, i32)>,
    pub total: i32,
}

impl<T> Weighted<T> {
    fn parse(v: &Value, parse: impl Fn(&Value) -> PResult<Holder<T>>) -> PResult<Weighted<T>> {
        let a = v.as_array().ok_or("weighted list must be a list")?;
        let mut items = Vec::new();
        let mut total: i32 = 0;
        for e in a {
            let o = obj(e)?;
            let w = o.get("weight").and_then(|w| w.as_i64()).ok_or("weighted entry needs weight")?;
            if w < 0 {
                return Err("negative weight".into());
            }
            total = total.checked_add(w as i32).ok_or("total weight overflow")?;
            items.push((parse(o.get("data").ok_or("weighted entry needs data")?)?, w as i32));
        }
        if total == 0 {
            return Err("Weighted list must contain at least one entry with non-zero weight".into());
        }
        Ok(Weighted { items, total })
    }
    /// vanilla getRandomOrThrow (Flat/Compact selectors give the same element)
    fn pick(&self, rng: &mut dyn mc_worldgen::random::Rng) -> &Holder<T> {
        let mut sel = rng.next_int_bound(self.total);
        for (h, w) in &self.items {
            sel -= w;
            if sel < 0 {
                return h;
            }
        }
        &self.items[self.items.len() - 1].0
    }
}

/// Score holder of `score` providers (vanilla `ScoreboardNameProvider`).
#[derive(Clone, Debug)]
pub enum ScoreTarget {
    Fixed(String),
    Context(super::EntityTarget),
}

impl ScoreTarget {
    pub fn parse(v: &Value) -> PResult<ScoreTarget> {
        if let Value::String(_) = v {
            return Ok(ScoreTarget::Context(super::EntityTarget::parse(v)?));
        }
        let o = obj(v)?;
        match o.get("type").and_then(|t| t.as_str()).map(mc_registry::qualified).as_deref() {
            Some("minecraft:fixed") => Ok(ScoreTarget::Fixed(o.get("name").and_then(|n| n.as_str()).ok_or("fixed needs name")?.to_owned())),
            Some("minecraft:context") => {
                Ok(ScoreTarget::Context(super::EntityTarget::parse(o.get("target").ok_or("context needs target")?)?))
            }
            _ => Err("invalid score target".into()),
        }
    }
    /// vanilla `getScoreHolder(context).getScoreboardName()`
    pub fn holder(&self, ctx: &LootContext) -> Option<String> {
        match self {
            ScoreTarget::Fixed(n) => Some(n.clone()),
            ScoreTarget::Context(t) => ctx.params.entity(*t).map(|e| if e.player.is_some() { e.name.clone() } else { e.uuid.to_string() }),
        }
    }
}

/// vanilla `ContextIntProvider`
#[derive(Clone, Debug)]
pub enum IntProvider {
    Constant(i32),
    Abs(Holder<IntProvider>),
    Avg(Vec<Holder<IntProvider>>),
    Binomial { n: Holder<IntProvider>, p: Holder<FloatProvider> },
    Conditional { condition: Holder<Condition>, on_true: Holder<IntProvider>, on_false: Holder<IntProvider> },
    Sub(Holder<IntProvider>, Holder<IntProvider>),
    FromFloat(Holder<FloatProvider>),
    Max(Vec<Holder<IntProvider>>),
    Min(Vec<Holder<IntProvider>>),
    FloorMod(Holder<IntProvider>, Holder<IntProvider>),
    FloorDiv(Holder<IntProvider>, Holder<IntProvider>),
    Mod(Holder<IntProvider>, Holder<IntProvider>),
    Div(Holder<IntProvider>, Holder<IntProvider>),
    Negate(Holder<IntProvider>),
    Dispatcher { cases: Vec<(Holder<Condition>, Holder<IntProvider>)>, default: Holder<IntProvider> },
    Pow(Holder<IntProvider>, Holder<IntProvider>),
    Mul(Vec<Holder<IntProvider>>),
    Score { target: ScoreTarget, score: String, fallback: Holder<IntProvider> },
    Storage { storage: String, path: crate::command::nbt_path::NbtPath, fallback: Holder<IntProvider> },
    Add(Vec<Holder<IntProvider>>),
    Uniform(Holder<IntProvider>, Holder<IntProvider>),
    WeightedList(Weighted<IntProvider>),
    Unimplemented(String),
}

/// vanilla `ContextFloatProvider`
#[derive(Clone, Debug)]
pub enum FloatProvider {
    Constant(f32),
    Abs(Holder<FloatProvider>),
    Avg(Vec<Holder<FloatProvider>>),
    Ceil(Holder<FloatProvider>),
    Conditional { condition: Holder<Condition>, on_true: Holder<FloatProvider>, on_false: Holder<FloatProvider> },
    Cos(Holder<FloatProvider>),
    Sub(Holder<FloatProvider>, Holder<FloatProvider>),
    EnchantmentLevel(LevelBasedValue),
    Floor(Holder<FloatProvider>),
    FromInt(Holder<IntProvider>),
    Length(Vec<Holder<FloatProvider>>),
    Max(Vec<Holder<FloatProvider>>),
    Min(Vec<Holder<FloatProvider>>),
    Mod(Holder<FloatProvider>, Holder<FloatProvider>),
    Negate(Holder<FloatProvider>),
    Dispatcher { cases: Vec<(Holder<Condition>, Holder<FloatProvider>)>, default: Holder<FloatProvider> },
    Pow(Holder<FloatProvider>, Holder<FloatProvider>),
    Mul(Vec<Holder<FloatProvider>>),
    Div(Holder<FloatProvider>, Holder<FloatProvider>),
    Round(Holder<FloatProvider>),
    Sin(Holder<FloatProvider>),
    Sqrt(Holder<FloatProvider>),
    Storage { storage: String, path: crate::command::nbt_path::NbtPath, fallback: Holder<FloatProvider> },
    Add(Vec<Holder<FloatProvider>>),
    Truncate(Holder<FloatProvider>),
    Uniform(Holder<FloatProvider>, Holder<FloatProvider>),
    WeightedList(Weighted<FloatProvider>),
    Unimplemented(String),
}

fn field<'v>(o: &'v serde_json::Map<String, Value>, k: &str) -> PResult<&'v Value> {
    o.get(k).ok_or_else(|| format!("missing field {k}"))
}

fn list<T>(v: &Value, f: impl Fn(&Value) -> PResult<Holder<T>>) -> PResult<Vec<Holder<T>>> {
    match v {
        Value::Array(a) => a.iter().map(f).collect(),
        // compact holder set: one element
        _ => Ok(vec![f(v)?]),
    }
}

fn cond(v: &Value, tags: &Tags) -> PResult<Holder<Condition>> {
    parse_holder(v, |c| Condition::parse(c, tags))
}

impl IntProvider {
    pub fn parse_holder(v: &Value, tags: &Tags) -> PResult<Holder<IntProvider>> {
        parse_holder(v, |x| IntProvider::parse(x, tags))
    }

    pub fn parse(v: &Value, tags: &Tags) -> PResult<IntProvider> {
        if let Value::Number(n) = v {
            return Ok(IntProvider::Constant(crate::predicate::num_i32(n)));
        }
        let o = obj(v)?;
        let ty = mc_registry::qualified(o.get("type").and_then(|t| t.as_str()).ok_or("int provider needs type")?);
        let h = |k: &str| -> PResult<Holder<IntProvider>> { IntProvider::parse_holder(field(o, k)?, tags) };
        let fh = |k: &str| -> PResult<Holder<FloatProvider>> { FloatProvider::parse_holder(field(o, k)?, tags) };
        let inputs = || list(field(o, "inputs")?, |x| IntProvider::parse_holder(x, tags));
        let zero = || Holder::Direct(Arc::new(IntProvider::Constant(0)));
        let opt = |k: &str| -> PResult<Holder<IntProvider>> {
            match o.get(k) {
                Some(x) => IntProvider::parse_holder(x, tags),
                None => Ok(zero()),
            }
        };
        Ok(match ty.as_str() {
            "minecraft:constant" => {
                IntProvider::Constant(field(o, "value")?.as_number().map(crate::predicate::num_i32).ok_or("value must be a number")?)
            }
            "minecraft:abs" => IntProvider::Abs(h("input")?),
            "minecraft:avg" => IntProvider::Avg(inputs()?),
            "minecraft:binomial" => IntProvider::Binomial { n: h("n")?, p: fh("p")? },
            "minecraft:conditional" => IntProvider::Conditional {
                condition: cond(field(o, "condition")?, tags)?,
                on_true: h("on_true")?,
                on_false: opt("on_false")?,
            },
            "minecraft:sub" => IntProvider::Sub(h("left")?, h("right")?),
            "minecraft:from_float" => IntProvider::FromFloat(fh("input")?),
            "minecraft:max" => IntProvider::Max(inputs()?),
            "minecraft:min" => IntProvider::Min(inputs()?),
            "minecraft:floor_mod" => IntProvider::FloorMod(h("left")?, h("right")?),
            "minecraft:floor_div" => IntProvider::FloorDiv(h("left")?, h("right")?),
            "minecraft:mod" => IntProvider::Mod(h("left")?, h("right")?),
            "minecraft:div" => IntProvider::Div(h("left")?, h("right")?),
            "minecraft:negate" => IntProvider::Negate(h("input")?),
            "minecraft:number_dispatcher" => {
                let mut cases = Vec::new();
                for c in field(o, "cases")?.as_array().ok_or("cases must be a list")? {
                    let co = obj(c)?;
                    cases.push((cond(field(co, "condition")?, tags)?, IntProvider::parse_holder(field(co, "value")?, tags)?));
                }
                IntProvider::Dispatcher { cases, default: opt("default")? }
            }
            "minecraft:pow" => IntProvider::Pow(h("base")?, h("exponent")?),
            "minecraft:mul" => IntProvider::Mul(inputs()?),
            "minecraft:score" => IntProvider::Score {
                target: ScoreTarget::parse(field(o, "target")?)?,
                score: field(o, "score")?.as_str().ok_or("score must be a string")?.to_owned(),
                fallback: opt("fallback")?,
            },
            "minecraft:storage" => IntProvider::Storage {
                storage: mc_registry::qualified(field(o, "storage")?.as_str().ok_or("storage must be an id")?),
                path: crate::command::nbt_path::NbtPath::parse(field(o, "path")?.as_str().ok_or("path must be a string")?)
                    .map_err(|e| e.to_string())?,
                fallback: opt("fallback")?,
            },
            "minecraft:add" => IntProvider::Add(inputs()?),
            "minecraft:uniform" => IntProvider::Uniform(h("min")?, h("max")?),
            "minecraft:weighted_list" => {
                IntProvider::WeightedList(Weighted::parse(field(o, "distribution")?, |x| IntProvider::parse_holder(x, tags))?)
            }
            "minecraft:environment_attribute" => IntProvider::Unimplemented(ty),
            other => return Err(format!("unknown int provider type {other}")),
        })
    }

    /// vanilla getInt (arithmetic errors → 0)
    pub fn get_int(&self, ctx: &mut LootContext) -> i32 {
        self.get_int_unsafe(ctx).unwrap_or(0)
    }

    pub fn get_int_unsafe(&self, ctx: &mut LootContext) -> R<i32> {
        let ev = |h: &Holder<IntProvider>, ctx: &mut LootContext| -> R<i32> {
            match ctx.int_provider(h) {
                Some(p) => p.get_int_unsafe(ctx),
                None => {
                    tracing::warn!("unbound int provider {:?}", h);
                    Ok(0)
                }
            }
        };
        let evf = |h: &Holder<FloatProvider>, ctx: &mut LootContext| -> R<f32> {
            match ctx.float_provider(h) {
                Some(p) => p.get_float_unsafe(ctx),
                None => Ok(0.0),
            }
        };
        Ok(match self {
            IntProvider::Constant(v) => *v,
            IntProvider::Abs(i) => ev(i, ctx)?.checked_abs().ok_or(Arith)?,
            IntProvider::Avg(ins) => {
                let (mut sum, mut count) = (0i64, 0i64);
                for i in ins {
                    sum += ev(i, ctx)? as i64;
                    count += 1;
                }
                if count == 0 {
                    return Err(Arith);
                }
                long_to_int(sum / count)?
            }
            IntProvider::Binomial { n, p } => {
                let n = ev(n, ctx)?;
                let p = evf(p, ctx)?;
                if !p.is_finite() {
                    return Err(Arith);
                }
                let mut r = 0;
                for _ in 0..n {
                    if ctx.rng.next_float() < p {
                        r += 1;
                    }
                }
                r
            }
            IntProvider::Conditional { condition, on_true, on_false } => {
                let pick = if ctx.condition(condition).is_some_and(|c| c.test(ctx)) { on_true } else { on_false };
                ev(pick, ctx)?
            }
            IntProvider::Sub(a, b) => {
                let x = ev(a, ctx)?;
                x.checked_sub(ev(b, ctx)?).ok_or(Arith)?
            }
            IntProvider::FromFloat(f) => float_to_int(evf(f, ctx)?)?,
            IntProvider::Max(ins) => {
                let mut v = i32::MIN;
                for i in ins {
                    v = v.max(ev(i, ctx)?);
                }
                v
            }
            IntProvider::Min(ins) => {
                let mut v = i32::MAX;
                for i in ins {
                    v = v.min(ev(i, ctx)?);
                }
                v
            }
            IntProvider::FloorMod(a, b) => {
                let x = ev(a, ctx)?;
                let y = ev(b, ctx)?;
                if y == 0 {
                    return Err(Arith);
                }
                // vanilla Math.floorMod
                let m = x.wrapping_rem(y);
                if m != 0 && ((m ^ y) < 0) { m + y } else { m }
            }
            IntProvider::FloorDiv(a, b) => {
                let x = ev(a, ctx)?;
                let y = ev(b, ctx)?;
                java_floor_div_exact(x, y)?
            }
            IntProvider::Mod(a, b) => {
                let x = ev(a, ctx)?;
                let y = ev(b, ctx)?;
                if y == 0 {
                    return Err(Arith);
                }
                x.wrapping_rem(y)
            }
            IntProvider::Div(a, b) => {
                let x = ev(a, ctx)?;
                let y = ev(b, ctx)?;
                if y == 0 {
                    return Err(Arith);
                }
                x.wrapping_div(y)
            }
            IntProvider::Negate(i) => ev(i, ctx)?.checked_neg().ok_or(Arith)?,
            IntProvider::Dispatcher { cases, default } => {
                let mut chosen = default;
                for (c, v) in cases {
                    if ctx.condition(c).is_some_and(|c| c.test(ctx)) {
                        chosen = v;
                        break;
                    }
                }
                ev(chosen, ctx)?
            }
            IntProvider::Pow(b, e) => {
                let base = ev(b, ctx)?;
                let exp = ev(e, ctx)?;
                if base == 0 && exp == 0 {
                    return Err(Arith);
                }
                java_pow_exact(base, exp)?
            }
            IntProvider::Mul(ins) => {
                let mut v: i64 = 1;
                for i in ins {
                    v = v.wrapping_mul(ev(i, ctx)? as i64);
                }
                long_to_int(v)?
            }
            IntProvider::Score { target, score, fallback } => {
                let holder = target.holder(ctx);
                let v = holder.and_then(|h| if ctx.world.has_objective(score) { ctx.world.score(&h, score) } else { None });
                match v {
                    Some(v) => v,
                    None => ev(fallback, ctx)?,
                }
            }
            IntProvider::Storage { storage, path, fallback } => match stored_number(ctx, storage, path) {
                Some(n) => n.as_i32().unwrap_or(0),
                None => ev(fallback, ctx)?,
            },
            IntProvider::Add(ins) => {
                let mut v: i64 = 0;
                for i in ins {
                    v += ev(i, ctx)? as i64;
                }
                long_to_int(v)?
            }
            IntProvider::Uniform(a, b) => {
                let min = ev(a, ctx)?;
                let max = ev(b, ctx)?;
                next_int_between(ctx.rng, min, max)
            }
            IntProvider::WeightedList(w) => {
                let h = w.pick(ctx.rng).clone();
                ev(&h, ctx)?
            }
            IntProvider::Unimplemented(n) => {
                crate::predicate::warn_once(&format!("int provider {n}"));
                0
            }
        })
    }
}

/// vanilla `StoredNumberAccess.getNumericTag`: exactly one numeric tag at the path.
fn stored_number(ctx: &LootContext, storage: &str, path: &crate::command::nbt_path::NbtPath) -> Option<mc_nbt::Tag> {
    let c = ctx.world.storage(storage).unwrap_or_default();
    let tags = path.get(&mc_nbt::Tag::Compound(c)).ok()?;
    if tags.len() != 1 {
        return None;
    }
    let t = tags.into_iter().next()?;
    matches!(
        t,
        mc_nbt::Tag::Byte(_)
            | mc_nbt::Tag::Short(_)
            | mc_nbt::Tag::Int(_)
            | mc_nbt::Tag::Long(_)
            | mc_nbt::Tag::Float(_)
            | mc_nbt::Tag::Double(_)
    )
    .then_some(t)
}

/// vanilla `ContextIntProvider.longToIntSafe`
fn long_to_int(v: i64) -> R<i32> {
    i32::try_from(v).map_err(|_| Arith)
}

/// vanilla `ContextIntProvider.floatToIntSafe`
fn float_to_int(v: f32) -> R<i32> {
    if !v.is_finite() {
        return Err(Arith);
    }
    // Java (long) cast saturates
    let l = if v >= i64::MAX as f32 {
        i64::MAX
    } else if v <= i64::MIN as f32 {
        i64::MIN
    } else {
        v as i64
    };
    long_to_int(l)
}

/// vanilla `Math.floorDivExact`
fn java_floor_div_exact(x: i32, y: i32) -> R<i32> {
    if y == 0 || (x == i32::MIN && y == -1) {
        return Err(Arith);
    }
    let q = x / y;
    if (x % y != 0) && ((x ^ y) < 0) { Ok(q - 1) } else { Ok(q) }
}

/// vanilla `Math.powExact(int, int)`
fn java_pow_exact(base: i32, exp: i32) -> R<i32> {
    if exp < 0 {
        return Err(Arith);
    }
    let mut r: i32 = 1;
    for _ in 0..exp {
        r = r.checked_mul(base).ok_or(Arith)?;
        if r == 0 || (r == 1 && base == 1) {
            break;
        }
    }
    Ok(r)
}

impl FloatProvider {
    pub fn parse_holder(v: &Value, tags: &Tags) -> PResult<Holder<FloatProvider>> {
        parse_holder(v, |x| FloatProvider::parse(x, tags))
    }

    pub fn parse(v: &Value, tags: &Tags) -> PResult<FloatProvider> {
        if let Value::Number(n) = v {
            return Ok(FloatProvider::Constant(n.as_f64().unwrap_or(0.0) as f32));
        }
        let o = obj(v)?;
        let ty = mc_registry::qualified(o.get("type").and_then(|t| t.as_str()).ok_or("float provider needs type")?);
        let h = |k: &str| -> PResult<Holder<FloatProvider>> { FloatProvider::parse_holder(field(o, k)?, tags) };
        let inputs = || list(field(o, "inputs")?, |x| FloatProvider::parse_holder(x, tags));
        let zero = || Holder::Direct(Arc::new(FloatProvider::Constant(0.0)));
        let opt = |k: &str| -> PResult<Holder<FloatProvider>> {
            match o.get(k) {
                Some(x) => FloatProvider::parse_holder(x, tags),
                None => Ok(zero()),
            }
        };
        Ok(match ty.as_str() {
            "minecraft:constant" => FloatProvider::Constant(field(o, "value")?.as_f64().ok_or("value must be a number")? as f32),
            "minecraft:abs" => FloatProvider::Abs(h("input")?),
            "minecraft:avg" => FloatProvider::Avg(inputs()?),
            "minecraft:ceil" => FloatProvider::Ceil(h("input")?),
            "minecraft:conditional" => FloatProvider::Conditional {
                condition: cond(field(o, "condition")?, tags)?,
                on_true: h("on_true")?,
                on_false: opt("on_false")?,
            },
            "minecraft:cos" => FloatProvider::Cos(h("input")?),
            "minecraft:sub" => FloatProvider::Sub(h("left")?, h("right")?),
            "minecraft:enchantment_level" => FloatProvider::EnchantmentLevel(LevelBasedValue::parse(field(o, "amount")?)?),
            "minecraft:floor" => FloatProvider::Floor(h("input")?),
            "minecraft:from_int" => FloatProvider::FromInt(IntProvider::parse_holder(field(o, "input")?, tags)?),
            "minecraft:length" => FloatProvider::Length(inputs()?),
            "minecraft:max" => FloatProvider::Max(inputs()?),
            "minecraft:min" => FloatProvider::Min(inputs()?),
            "minecraft:mod" => FloatProvider::Mod(h("left")?, h("right")?),
            "minecraft:negate" => FloatProvider::Negate(h("input")?),
            "minecraft:number_dispatcher" => {
                let mut cases = Vec::new();
                for c in field(o, "cases")?.as_array().ok_or("cases must be a list")? {
                    let co = obj(c)?;
                    cases.push((cond(field(co, "condition")?, tags)?, FloatProvider::parse_holder(field(co, "value")?, tags)?));
                }
                FloatProvider::Dispatcher { cases, default: opt("default")? }
            }
            "minecraft:pow" => FloatProvider::Pow(h("base")?, h("exponent")?),
            "minecraft:mul" => FloatProvider::Mul(inputs()?),
            "minecraft:div" => FloatProvider::Div(h("left")?, h("right")?),
            "minecraft:round" => FloatProvider::Round(h("input")?),
            "minecraft:sin" => FloatProvider::Sin(h("input")?),
            "minecraft:sqrt" => FloatProvider::Sqrt(h("input")?),
            "minecraft:storage" => FloatProvider::Storage {
                storage: mc_registry::qualified(field(o, "storage")?.as_str().ok_or("storage must be an id")?),
                path: crate::command::nbt_path::NbtPath::parse(field(o, "path")?.as_str().ok_or("path must be a string")?)
                    .map_err(|e| e.to_string())?,
                fallback: opt("fallback")?,
            },
            "minecraft:add" => FloatProvider::Add(inputs()?),
            "minecraft:truncate" => FloatProvider::Truncate(h("input")?),
            "minecraft:uniform" => FloatProvider::Uniform(h("min")?, h("max")?),
            "minecraft:weighted_list" => {
                FloatProvider::WeightedList(Weighted::parse(field(o, "distribution")?, |x| FloatProvider::parse_holder(x, tags))?)
            }
            "minecraft:environment_attribute" => FloatProvider::Unimplemented(ty),
            other => return Err(format!("unknown float provider type {other}")),
        })
    }

    /// vanilla getFloat (non-finite or arithmetic error → 0)
    pub fn get_float(&self, ctx: &mut LootContext) -> f32 {
        match self.get_float_unsafe(ctx) {
            Ok(v) if v.is_finite() => v,
            _ => 0.0,
        }
    }

    pub fn get_float_unsafe(&self, ctx: &mut LootContext) -> R<f32> {
        let ev = |h: &Holder<FloatProvider>, ctx: &mut LootContext| -> R<f32> {
            match ctx.float_provider(h) {
                Some(p) => p.get_float_unsafe(ctx),
                None => {
                    tracing::warn!("unbound float provider {:?}", h);
                    Ok(0.0)
                }
            }
        };
        Ok(match self {
            FloatProvider::Constant(v) => *v,
            FloatProvider::Abs(i) => ev(i, ctx)?.abs(),
            FloatProvider::Avg(ins) => {
                let (mut sum, mut count) = (0.0f32, 0i32);
                for i in ins {
                    sum += ev(i, ctx)?;
                    count += 1;
                }
                sum / count as f32
            }
            FloatProvider::Ceil(i) => super::java_d2i((ev(i, ctx)? as f64).ceil()) as f32,
            FloatProvider::Conditional { condition, on_true, on_false } => {
                let pick = if ctx.condition(condition).is_some_and(|c| c.test(ctx)) { on_true } else { on_false };
                ev(pick, ctx)?
            }
            FloatProvider::Cos(i) => crate::physics::mth_cos(ev(i, ctx)? as f64),
            FloatProvider::Sub(a, b) => {
                let x = ev(a, ctx)?;
                x - ev(b, ctx)?
            }
            FloatProvider::EnchantmentLevel(v) => v.calculate(ctx.params.enchantment_level.unwrap_or(0)),
            FloatProvider::Floor(i) => (ev(i, ctx)? as f64).floor() as f32,
            FloatProvider::FromInt(i) => match ctx.int_provider(i) {
                Some(p) => p.get_int_unsafe(ctx).map_err(|_| Arith)? as f32,
                None => 0.0,
            },
            FloatProvider::Length(ins) => {
                let mut s = 0.0f32;
                for i in ins {
                    let v = ev(i, ctx)?;
                    s += v * v;
                }
                s.sqrt()
            }
            FloatProvider::Max(ins) => {
                let mut v = -f32::MAX;
                for i in ins {
                    v = java_max_f(v, ev(i, ctx)?);
                }
                v
            }
            FloatProvider::Min(ins) => {
                let mut v = f32::MAX;
                for i in ins {
                    v = java_min_f(v, ev(i, ctx)?);
                }
                v
            }
            FloatProvider::Mod(a, b) => {
                let r = ev(b, ctx)?;
                if r == 0.0 {
                    return Ok(f32::NAN);
                }
                ev(a, ctx)? % r
            }
            FloatProvider::Negate(i) => -ev(i, ctx)?,
            FloatProvider::Dispatcher { cases, default } => {
                let mut chosen = default;
                for (c, v) in cases {
                    if ctx.condition(c).is_some_and(|c| c.test(ctx)) {
                        chosen = v;
                        break;
                    }
                }
                ev(chosen, ctx)?
            }
            FloatProvider::Pow(b, e) => {
                let base = ev(b, ctx)?;
                let exp = ev(e, ctx)?;
                if base == 0.0 && exp == 0.0 {
                    return Ok(f32::NAN);
                }
                (base as f64).powf(exp as f64) as f32
            }
            FloatProvider::Mul(ins) => {
                let mut v = 1.0f32;
                for i in ins {
                    v *= ev(i, ctx)?;
                }
                v
            }
            FloatProvider::Div(a, b) => {
                let x = ev(a, ctx)?;
                x / ev(b, ctx)?
            }
            FloatProvider::Round(i) => crate::enchant::java_round_f32(ev(i, ctx)?) as f32,
            FloatProvider::Sin(i) => crate::physics::mth_sin(ev(i, ctx)? as f64),
            FloatProvider::Sqrt(i) => ev(i, ctx)?.sqrt(),
            FloatProvider::Storage { storage, path, fallback } => match stored_number(ctx, storage, path) {
                Some(n) => n.as_f64().unwrap_or(0.0) as f32,
                None => ev(fallback, ctx)?,
            },
            FloatProvider::Add(ins) => {
                let mut v = 0.0f32;
                for i in ins {
                    v += ev(i, ctx)?;
                }
                v
            }
            FloatProvider::Truncate(i) => {
                let v = ev(i, ctx)?;
                if v > 0.0 { (v as f64).floor() as f32 } else { (v as f64).ceil() as f32 }
            }
            FloatProvider::Uniform(a, b) => {
                let min = ev(a, ctx)?;
                let max = ev(b, ctx)?;
                next_float_between(ctx.rng, min, max)
            }
            FloatProvider::WeightedList(w) => {
                let h = w.pick(ctx.rng).clone();
                ev(&h, ctx)?
            }
            FloatProvider::Unimplemented(n) => {
                crate::predicate::warn_once(&format!("float provider {n}"));
                0.0
            }
        })
    }
}

/// Java `Math.max(float, float)` (NaN propagates; -0.0 < 0.0)
fn java_max_f(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else if a >= b {
        a
    } else {
        b
    }
}

fn java_min_f(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { a } else { b }
    } else if a <= b {
        a
    } else {
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_math() {
        assert_eq!(java_floor_div_exact(-7, 2).unwrap(), -4);
        assert_eq!(java_floor_div_exact(7, -2).unwrap(), -4);
        assert!(java_floor_div_exact(i32::MIN, -1).is_err());
        assert_eq!(java_pow_exact(2, 10).unwrap(), 1024);
        assert!(java_pow_exact(2, 31).is_err());
        assert!(float_to_int(f32::NAN).is_err());
        assert!(float_to_int(3e9).is_err());
        assert_eq!(float_to_int(-2.7).unwrap(), -2);
    }
}
