//! vanilla: `CubicSpline` (float) as used by `SplineFunction`.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::{DfArc, DfError, F32};
use crate::interval::Interval;
use crate::mth::{binary_search, lerp_f, max_f, min_f};

/// Spline definition with density-function coordinates. Location/derivative arrays compare by
/// identity, exactly like the Java record's `float[]` components.
#[derive(Clone, Debug)]
pub enum SplineDef {
    Constant(F32),
    Multipoint { coordinate: DfArc, locations: Arc<[f32]>, values: Vec<SplineDef>, derivatives: Arc<[f32]> },
}

impl PartialEq for SplineDef {
    fn eq(&self, o: &Self) -> bool {
        match (self, o) {
            (SplineDef::Constant(a), SplineDef::Constant(b)) => a == b,
            (
                SplineDef::Multipoint { coordinate: c1, locations: l1, values: v1, derivatives: d1 },
                SplineDef::Multipoint { coordinate: c2, locations: l2, values: v2, derivatives: d2 },
            ) => c1 == c2 && Arc::ptr_eq(l1, l2) && v1 == v2 && Arc::ptr_eq(d1, d2),
            _ => false,
        }
    }
}
impl Eq for SplineDef {}
impl Hash for SplineDef {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            SplineDef::Constant(v) => v.hash(h),
            SplineDef::Multipoint { coordinate, locations, values, .. } => {
                coordinate.hash(h);
                (Arc::as_ptr(locations) as *const f32 as usize).hash(h);
                values.hash(h);
            }
        }
    }
}

impl SplineDef {
    /// vanilla: `CubicSpline.mapCoordinates` (arrays are shared, not copied).
    pub fn map_coordinates<E>(&self, f: &mut impl FnMut(&DfArc) -> Result<DfArc, E>) -> Result<SplineDef, E> {
        Ok(match self {
            SplineDef::Constant(v) => SplineDef::Constant(*v),
            SplineDef::Multipoint { coordinate, locations, values, derivatives } => {
                let c = f(coordinate)?;
                let mut vs = Vec::with_capacity(values.len());
                for v in values {
                    vs.push(v.map_coordinates(f)?);
                }
                SplineDef::Multipoint { coordinate: c, locations: locations.clone(), values: vs, derivatives: derivatives.clone() }
            }
        })
    }

    pub fn for_each_coordinate(&self, f: &mut impl FnMut(&DfArc)) {
        if let SplineDef::Multipoint { coordinate, values, .. } = self {
            f(coordinate);
            for v in values {
                v.for_each_coordinate(f);
            }
        }
    }

    /// vanilla: `CubicSpline.Multipoint.range()` / `Constant.range()`.
    pub fn range(&self, coord_range: &mut impl FnMut(&DfArc) -> Result<Interval, DfError>) -> Result<Interval, DfError> {
        match self {
            SplineDef::Constant(v) => Ok(Interval::exact(v.0)?),
            SplineDef::Multipoint { coordinate, locations, values, derivatives } => {
                let last = locations.len() - 1;
                let mut min_value = f32::INFINITY;
                let mut max_value = f32::NEG_INFINITY;
                let input = coord_range(coordinate)?;
                if input.is_nai() {
                    return Ok(input);
                }
                if input.min < locations[0] {
                    let first = values[0].range(coord_range)?;
                    let e1 = linear_extend(input.min, locations, first.min, derivatives, 0);
                    let e2 = linear_extend(input.min, locations, first.max, derivatives, 0);
                    min_value = min_f(f32::INFINITY, min_f(e1, e2));
                    max_value = max_f(f32::NEG_INFINITY, max_f(e1, e2));
                }
                if input.max > locations[last] {
                    let lr = values[last].range(coord_range)?;
                    let e3 = linear_extend(input.max, locations, lr.min, derivatives, last);
                    let e4 = linear_extend(input.max, locations, lr.max, derivatives, last);
                    min_value = min_f(min_value, min_f(e3, e4));
                    max_value = max_f(max_value, max_f(e3, e4));
                }
                let mut vr = Vec::with_capacity(values.len());
                for v in values {
                    vr.push(v.range(coord_range)?);
                }
                for r in &vr {
                    min_value = min_f(min_value, r.min);
                    max_value = max_f(max_value, r.max);
                }
                for i in 0..last {
                    let x1 = locations[i];
                    let x2 = locations[i + 1];
                    let xd = x2 - x1;
                    let (min1, max1) = (vr[i].min, vr[i].max);
                    let (min2, max2) = (vr[i + 1].min, vr[i + 1].max);
                    let d1 = derivatives[i];
                    let d2 = derivatives[i + 1];
                    if d1 != 0.0 || d2 != 0.0 {
                        let p1 = d1 * xd;
                        let p2 = d2 * xd;
                        let min_lerp1 = min_f(min1, min2);
                        let max_lerp1 = max_f(max1, max2);
                        let min_a = p1 - max2 + min1;
                        let max_a = p1 - min2 + max1;
                        let min_b = -p2 + min2 - max1;
                        let max_b = -p2 + max2 - min1;
                        let min_lerp2 = min_f(min_a, min_b);
                        let max_lerp2 = max_f(max_a, max_b);
                        min_value = min_f(min_value, min_lerp1 + 0.25 * min_lerp2);
                        max_value = max_f(max_value, max_lerp1 + 0.25 * max_lerp2);
                    }
                }
                Ok(Interval::of(min_value, max_value)?)
            }
        }
    }
}

#[inline(always)]
fn linear_extend(input: f32, locations: &[f32], value: f32, derivatives: &[f32], index: usize) -> f32 {
    let d = derivatives[index];
    if d == 0.0 { value } else { value + d * (input - locations[index]) }
}

/// Compiled spline with coordinate indices into the sampler's coordinate table.
#[derive(Clone, Debug)]
pub enum SplineProg {
    Constant(f32),
    Multipoint { coord: u32, locations: Arc<[f32]>, values: Vec<SplineProg>, derivatives: Arc<[f32]> },
}

impl SplineProg {
    /// vanilla: `CubicSpline.Multipoint.sample` / `CubicSpline.sample`.
    #[inline]
    pub fn sample(&self, input: &mut impl FnMut(u32) -> f32) -> f32 {
        match self {
            SplineProg::Constant(v) => *v,
            SplineProg::Multipoint { coord, locations, values, derivatives } => {
                let x = input(*coord);
                let start = binary_search(0, locations.len() as i32, |i| x < locations[i as usize]) - 1;
                let last = locations.len() as i32 - 1;
                if start < 0 {
                    return linear_extend(x, locations, values[0].sample(input), derivatives, 0);
                }
                if start == last {
                    let l = last as usize;
                    return linear_extend(x, locations, values[l].sample(input), derivatives, l);
                }
                let s = start as usize;
                let x1 = locations[s];
                let x2 = locations[s + 1];
                let t = (x - x1) / (x2 - x1);
                let d1 = derivatives[s];
                let d2 = derivatives[s + 1];
                let y1 = values[s].sample(input);
                let y2 = values[s + 1].sample(input);
                let a = d1 * (x2 - x1) - (y2 - y1);
                let b = -d2 * (x2 - x1) + (y2 - y1);
                lerp_f(t, y1, y2) + t * (1.0 - t) * lerp_f(t, a, b)
            }
        }
    }
}
