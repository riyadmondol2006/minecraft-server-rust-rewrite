//! vanilla: `net.minecraft.util.Interval` — float interval arithmetic used for density-function
//! range analysis (which drives compile-time choices such as min/max short-circuits).

use crate::mth::{max_f, min_f, signum_f};

#[derive(Clone, Copy, Debug)]
pub struct Interval {
    pub min: f32,
    pub max: f32,
    nai: bool,
}

#[derive(Debug, Clone)]
pub struct IntervalError(pub String);

impl std::fmt::Display for IntervalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub type IResult = Result<Interval, IntervalError>;

#[allow(clippy::should_implement_trait)] // vanilla names; these return Result, unlike std ops.
impl Interval {
    pub const NAI: Interval = Interval { min: f32::NAN, max: f32::NAN, nai: true };
    pub const INFINITE: Interval = Interval { min: f32::NEG_INFINITY, max: f32::INFINITY, nai: false };

    pub fn is_nai(&self) -> bool {
        self.nai
    }

    /// vanilla: `Interval.of` (errors where vanilla throws).
    pub fn of(min: f32, max: f32) -> IResult {
        if max < min {
            return Err(IntervalError(format!("max ({max}) < min ({min})")));
        }
        if min.is_nan() || max.is_nan() {
            return Err(IntervalError(format!("Bounds cannot include NaN [{min}; {max}]")));
        }
        Ok(Interval { min, max, nai: false })
    }
    pub fn of_symmetric(r: f32) -> IResult {
        Self::of(-r, r)
    }
    pub fn exact(v: f32) -> IResult {
        Self::of(v, v)
    }
    pub fn contains(&self, v: f32) -> bool {
        v >= self.min && v <= self.max
    }

    pub fn encapsulating_list(intervals: &[Interval]) -> IResult {
        if intervals.is_empty() {
            return Err(IntervalError("At least one interval required".into()));
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for i in intervals {
            if !i.is_nai() {
                min = min_f(i.min, min);
                max = max_f(i.max, max);
            }
        }
        if max < min {
            return Ok(Self::NAI);
        }
        Self::of(min, max)
    }
    pub fn encapsulating_vals(first: f32, second: f32) -> IResult {
        if first.is_nan() && second.is_nan() {
            return Ok(Self::NAI);
        }
        if first.is_nan() {
            return Self::exact(second);
        }
        if second.is_nan() {
            return Self::exact(first);
        }
        Self::of(min_f(first, second), max_f(first, second))
    }
    fn encapsulating_iv(first: Interval, second: f32) -> IResult {
        if second.is_nan() {
            return Ok(first);
        }
        if first.is_nai() {
            return Self::exact(second);
        }
        Self::of(min_f(first.min, second), max_f(first.max, second))
    }

    pub fn add(l: Interval, r: Interval) -> IResult {
        let min = l.min + r.min;
        let max = l.max + r.max;
        if min.is_nan() || max.is_nan() {
            return Ok(Self::NAI);
        }
        Self::of(min, max)
    }
    pub fn sub(l: Interval, r: Interval) -> IResult {
        let min = l.min - r.max;
        let max = l.max - r.min;
        if min.is_nan() || max.is_nan() {
            return Ok(Self::NAI);
        }
        Self::of(min, max)
    }
    fn mul_bound(l: f32, r: f32) -> f32 {
        if l == 0.0 || r == 0.0 { 0.0 } else { l * r }
    }
    pub fn mul(l: Interval, r: Interval) -> IResult {
        if l.is_nai() || r.is_nai() {
            return Ok(Self::NAI);
        }
        let a = Self::mul_bound(l.min, r.min);
        let b = Self::mul_bound(l.min, r.max);
        let c = Self::mul_bound(l.max, r.min);
        let d = Self::mul_bound(l.max, r.max);
        Self::of(min_f(min_f(a, b), min_f(c, d)), max_f(max_f(a, b), max_f(c, d)))
    }
    pub fn reciprocal(i: Interval) -> IResult {
        if i.is_nai() || (i.min == 0.0 && i.max == 0.0) {
            return Ok(Self::NAI);
        }
        if !i.contains(0.0) {
            return Self::of(1.0 / i.max, 1.0 / i.min);
        }
        if i.max == 0.0 {
            return Self::of(f32::NEG_INFINITY, 1.0 / i.min);
        }
        if i.min == 0.0 {
            return Self::of(1.0 / i.max, f32::INFINITY);
        }
        Ok(Self::INFINITE)
    }
    pub fn div(l: Interval, r: Interval) -> IResult {
        Self::mul(l, Self::reciprocal(r)?)
    }
    pub fn min(l: Interval, r: Interval) -> IResult {
        if l.is_nai() || r.is_nai() {
            return Ok(Self::NAI);
        }
        Self::of(min_f(l.min, r.min), min_f(l.max, r.max))
    }
    pub fn max(l: Interval, r: Interval) -> IResult {
        if l.is_nai() || r.is_nai() {
            return Ok(Self::NAI);
        }
        Self::of(max_f(l.min, r.min), max_f(l.max, r.max))
    }
    pub fn clamp(i: Interval, min: f32, max: f32) -> IResult {
        if min > max {
            return Err(IntervalError(format!("min ({min}) > max ({max})")));
        }
        if i.is_nai() {
            return Ok(Self::NAI);
        }
        if i.min >= max {
            return Self::of(max, max);
        }
        if i.max <= min {
            return Self::of(min, min);
        }
        Self::of(max_f(i.min, min), min_f(i.max, max))
    }
    pub fn abs(i: Interval) -> IResult {
        if i.is_nai() {
            return Ok(Self::NAI);
        }
        let max = max_f(i.min.abs(), i.max.abs());
        if i.contains(0.0) {
            return Self::of(0.0, max);
        }
        Self::of(min_f(i.min.abs(), i.max.abs()), max)
    }
    pub fn square(i: Interval) -> IResult {
        if i.is_nai() {
            return Ok(Self::NAI);
        }
        let max = max_f(i.min * i.min, i.max * i.max);
        if i.contains(0.0) {
            return Self::of(0.0, max);
        }
        Self::of(min_f(i.min * i.min, i.max * i.max), max)
    }
    pub fn pow(base: Interval, exponent: Interval) -> IResult {
        if base.is_nai() || exponent.is_nai() {
            return Ok(Self::NAI);
        }
        if base.min == base.max {
            return Self::pow_scalar(base.min, exponent);
        }
        let mut result =
            Self::encapsulating_list(&[Self::pow_scalar(base.min, exponent)?, Self::pow_scalar(base.max, exponent)?])?;
        if base.contains(0.0) {
            if base.max > 0.0 {
                result = Self::encapsulating_list(&[result, Self::pow_scalar(0.0, exponent)?])?;
            }
            if base.min < 0.0 {
                result = Self::encapsulating_list(&[result, Self::pow_scalar(-0.0, exponent)?])?;
            }
        }
        Ok(result)
    }
    fn pow_scalar(base: f32, e: Interval) -> IResult {
        if base.is_nan() || e.is_nai() {
            return Ok(Self::NAI);
        }
        if e.min == e.max {
            let v = (base as f64).powf(e.min as f64) as f32;
            return if v.is_nan() { Ok(Self::NAI) } else { Self::exact(v) };
        }
        if base == 0.0 {
            return Self::mul(Self::pow_zero_base(e)?, Self::exact(1.0f32.copysign(base))?);
        }
        if base == 1.0 {
            return Self::exact(1.0);
        }
        if base > 0.0 {
            if e.min.is_finite() && e.max.is_finite() {
                return Self::encapsulating_vals(
                    (base as f64).powf(e.min as f64) as f32,
                    (base as f64).powf(e.max as f64) as f32,
                );
            }
            return Self::pow_infinite_exponent(base, e);
        }
        Self::pow_negative_base(base, e)
    }
    fn pow_zero_base(e: Interval) -> IResult {
        if !e.contains(0.0) {
            if e.max < 0.0 {
                return Self::exact(f32::INFINITY);
            }
            return Self::exact(0.0);
        }
        if e.max == 0.0 {
            return Self::of(1.0, f32::INFINITY);
        }
        if e.min == 0.0 {
            return Self::of(0.0, 1.0);
        }
        Self::of(0.0, f32::INFINITY)
    }
    fn pow_infinite_exponent(base: f32, e: Interval) -> IResult {
        let p = |x: f32| (base as f64).powf(x as f64) as f32;
        if e.min.is_infinite() && e.max.is_infinite() {
            return Self::of(0.0, f32::INFINITY);
        }
        if e.min.is_infinite() {
            if base < 1.0 {
                return Self::of(p(e.max), f32::INFINITY);
            }
            return Self::of(0.0, p(e.max));
        }
        if base < 1.0 {
            return Self::of(0.0, p(e.min));
        }
        Self::of(p(e.min), f32::INFINITY)
    }
    fn pow_negative_base(base: f32, e: Interval) -> IResult {
        let p = |x: f32| (base as f64).powf(x as f64) as f32;
        let emin = (e.min as f64).ceil() as f32;
        let emax = (e.max as f64).floor() as f32;
        if emax < emin {
            return Ok(Self::NAI);
        }
        let to_min = p(emin);
        let to_max = p(emax);
        let mut result = Self::encapsulating_vals(to_min, to_max)?;
        if emin.is_infinite() {
            result = Self::encapsulating_iv(result, -to_min)?;
        } else if emin + 1.0 < emax {
            result = Self::encapsulating_iv(result, p(emin + 1.0))?;
        }
        if emax.is_infinite() {
            result = Self::encapsulating_iv(result, -to_max)?;
        } else if emax - 1.0 > emin {
            result = Self::encapsulating_iv(result, p(emax - 1.0))?;
        }
        Ok(result)
    }
    pub fn log(i: Interval) -> IResult {
        if i.max < 0.0 {
            return Ok(Self::NAI);
        }
        let clipped = Self::max(i, Self::exact(0.0)?)?;
        Self::map_monotonic(clipped, |x| (x as f64).ln() as f32)
    }
    pub fn map_monotonic(i: Interval, op: impl Fn(f32) -> f32) -> IResult {
        if i.is_nai() {
            return Ok(Self::NAI);
        }
        let a = op(i.min);
        let b = op(i.max);
        if a.is_nan() || b.is_nan() {
            return Err(IntervalError("Monotonic operator should not produce NaN".into()));
        }
        Self::of(min_f(a, b), max_f(a, b))
    }
    pub fn lerp(alpha: Interval, first: Interval, second: Interval) -> IResult {
        if alpha.is_nai() || first.is_nai() || second.is_nai() {
            return Ok(Self::NAI);
        }
        Self::encapsulating_list(&[
            Self::lerp_vals(alpha, first.min, second.min)?,
            Self::lerp_vals(alpha, first.max, second.min)?,
            Self::lerp_vals(alpha, first.min, second.max)?,
            Self::lerp_vals(alpha, first.max, second.max)?,
        ])
    }
    fn lerp_vals(alpha: Interval, first: f32, second: f32) -> IResult {
        if alpha.is_nai() || first.is_nan() || second.is_nan() {
            return Ok(Self::NAI);
        }
        if first.is_finite() && second.is_finite() {
            let b = |a: f32| first + Self::mul_bound(a, second - first);
            return Self::encapsulating_vals(b(alpha.min), b(alpha.max));
        }
        if first == second {
            return Self::exact(first);
        }
        let inf_bound = |a: f32| -> f32 {
            let fp = Self::mul_bound(1.0 - a, first);
            let sp = Self::mul_bound(a, second);
            if !fp.is_infinite() || !sp.is_infinite() {
                return fp + sp;
            }
            if a <= 0.0 {
                return if second > first { f32::NEG_INFINITY } else { f32::INFINITY };
            }
            if a >= 1.0 {
                return if second > first { f32::INFINITY } else { f32::NEG_INFINITY };
            }
            f32::NAN
        };
        let new_min = inf_bound(alpha.min);
        let new_max = inf_bound(alpha.max);
        if new_min.is_nan() || new_max.is_nan() {
            return Ok(Self::NAI);
        }
        Self::encapsulating_vals(new_min, new_max)
    }
    pub fn sign(i: Interval) -> IResult {
        if i.is_nai() {
            return Ok(Self::NAI);
        }
        if i.min == i.max {
            return Self::exact(signum_f(i.min));
        }
        if !i.contains(0.0) {
            return Self::exact(if i.min > 0.0 { 1.0 } else { -1.0 });
        }
        if i.min == 0.0 {
            return Self::of(0.0, 1.0);
        }
        if i.max == 0.0 {
            return Self::of(-1.0, 0.0);
        }
        Self::of(-1.0, 1.0)
    }
}
