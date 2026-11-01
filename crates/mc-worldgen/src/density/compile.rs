//! vanilla: `DensityFunctionCompiler` + `DfRewriteRule` + each function's `compileSampler`,
//! `range()` and `domainAxes()`.

use std::collections::HashMap;
use std::sync::Arc;

use super::sampler::{ContextKey, Node, NodeId, Program};
use super::spline::{SplineDef, SplineProg};
use super::*;
use crate::interval::Interval;
use crate::mth::{cube_f, max_f};
use crate::noise::{blended_create_fbm, blended_fbm_range, Noise, SimplexNoise};
use crate::random::{LegacyRandom, PositionalRandomFactory, RandomSource};

/// vanilla: the `DensityFunction.CompileContext` implemented by `RandomState`.
pub struct CompileEnv {
    pub seed: i64,
    pub legacy_random: bool,
    pub random: PositionalRandomFactory,
}

#[derive(Clone, Copy)]
enum Rule {
    InlineCache,
    Slice(u8),
}

/// Compiles density functions for one `RandomState` (seed + settings).
pub struct Compiler {
    pub program: Program,
    env: CompileEnv,
    prepared: HashMap<DfArc, Prepared>,
    next_cache_id: u32,
    roots: HashMap<DfArc, NodeId>,
    noise_ids: HashMap<Arc<str>, u32>,
}

impl Compiler {
    pub fn new(env: CompileEnv) -> Self {
        Compiler {
            program: Program::default(),
            env,
            prepared: HashMap::new(),
            next_cache_id: 0,
            roots: HashMap::new(),
            noise_ids: HashMap::new(),
        }
    }

    pub fn env(&self) -> &CompileEnv {
        &self.env
    }

    /// vanilla: `RandomState.getOrCreateNoise(key)` -> index into `program.noises`.
    pub fn get_or_create_noise(&mut self, nr: &NoiseRef) -> Result<u32, DfError> {
        if let Some(&id) = self.noise_ids.get(&nr.key) {
            return Ok(id);
        }
        let mut r = self.env.random.from_hash_of(&nr.key);
        let noise = nr.def.create(&mut r)?;
        self.program.noises.push(noise);
        let id = (self.program.noises.len() - 1) as u32;
        self.noise_ids.insert(nr.key.clone(), id);
        Ok(id)
    }

    /// vanilla: `CompileContext.createNoiseSampler` (legacy nether biome noises are special).
    fn create_noise_sampler(&mut self, nr: &NoiseRef) -> Result<u32, DfError> {
        let legacy_offset = match &*nr.key {
            "minecraft:nether/temperature" => Some(0i64),
            "minecraft:nether/vegetation" => Some(1i64),
            _ => None,
        };
        if let Some(off) = legacy_offset {
            let mut r = RandomSource::Legacy(LegacyRandom::new(self.env.seed.wrapping_add(off)));
            let noise: Noise = nr.def.create_for_legacy_nether_biome(&mut r)?;
            self.program.noises.push(noise);
            return Ok((self.program.noises.len() - 1) as u32);
        }
        self.get_or_create_noise(nr)
    }

    /// vanilla: `DensityFunctionCompiler.getSampler`.
    pub fn sampler(&mut self, f: &DfArc) -> Result<NodeId, DfError> {
        if let Some(&n) = self.roots.get(f) {
            return Ok(n);
        }
        let opt = self.optimize(f)?;
        let n = self.compile(&opt)?;
        self.roots.insert(f.clone(), n);
        Ok(n)
    }

    /// The optimizer rule sequence: inline references + dedupe caches, then slice uniform axes.
    pub fn optimize(&mut self, f: &DfArc) -> Result<DfArc, DfError> {
        let a = self.apply(Rule::InlineCache, f)?;
        self.apply(Rule::Slice(ALL_AXES), &a)
    }

    fn apply(&mut self, rule: Rule, f: &DfArc) -> Result<DfArc, DfError> {
        match rule {
            Rule::InlineCache => {
                let f2 = match &**f {
                    Df::Ref(r) => r.value.clone(),
                    _ => f.clone(),
                };
                if let Df::Cache(input) = &*f2 {
                    return self.reuse_or_prepare(input);
                }
                self.rewrite_children(rule, &f2)
            }
            Rule::Slice(parent) => {
                if matches!(&**f, Df::Constant(_) | Df::Gradient { .. }) {
                    return Ok(f.clone());
                }
                let axes = self.domain_axes(f)?;
                if parent == axes {
                    self.rewrite_children(rule, f)
                } else {
                    let n = self.rewrite_children(Rule::Slice(axes), f)?;
                    Ok(remove_axes(n, parent & !axes))
                }
            }
        }
    }

    fn reuse_or_prepare(&mut self, input: &DfArc) -> Result<DfArc, DfError> {
        if let Some(p) = self.prepared.get(input) {
            return Ok(Arc::new(Df::Prepared(p.clone())));
        }
        let id = self.next_cache_id;
        self.next_cache_id += 1;
        let opt = self.optimize(input)?;
        let inner = self.compile(&opt)?;
        let node = self.program.push(Node::Caching { id, input: inner });
        let range = self.range(&opt)?;
        let axes = self.domain_axes(&opt)?;
        let p = Prepared { id, range, axes, node };
        self.prepared.insert(input.clone(), p.clone());
        Ok(Arc::new(Df::Prepared(p)))
    }

    fn rewrite_children(&mut self, rule: Rule, f: &DfArc) -> Result<DfArc, DfError> {
        macro_rules! re {
            ($e:expr) => {
                self.apply(rule, $e)?
            };
        }
        let same = |a: &DfArc, b: &DfArc| Arc::ptr_eq(a, b);
        Ok(match &**f {
            Df::Constant(_)
            | Df::Gradient { .. }
            | Df::EndIslands
            | Df::DistanceToPoint { .. }
            | Df::Simple(_)
            | Df::OldBlendedNoise { .. }
            | Df::Prepared(_)
            | Df::ShiftA(_)
            | Df::ShiftB(_)
            | Df::Shift(_) => f.clone(),
            Df::Ref(r) => {
                let n = re!(&r.value);
                if same(&n, &r.value) { f.clone() } else { n }
            }
            Df::Noise { noise, xz_scale, y_scale, shift_x, shift_y, shift_z } => {
                let sx = re!(shift_x);
                let sy = re!(shift_y);
                let sz = re!(shift_z);
                if same(&sx, shift_x) && same(&sy, shift_y) && same(&sz, shift_z) {
                    f.clone()
                } else {
                    Arc::new(Df::Noise {
                        noise: noise.clone(),
                        xz_scale: *xz_scale,
                        y_scale: *y_scale,
                        shift_x: sx,
                        shift_y: sy,
                        shift_z: sz,
                    })
                }
            }
            Df::Unary(op, i) => {
                let n = re!(i);
                if same(&n, i) { f.clone() } else { Arc::new(Df::Unary(*op, n)) }
            }
            Df::Round(op, i, m) => {
                let ni = re!(i);
                let nm = re!(m);
                if same(&ni, i) && same(&nm, m) { f.clone() } else { Arc::new(Df::Round(*op, ni, nm)) }
            }
            Df::Binary(op, l, r) => {
                let nl = re!(l);
                let nr = re!(r);
                if same(&nl, l) && same(&nr, r) { f.clone() } else { Arc::new(Df::Binary(*op, nl, nr)) }
            }
            Df::Pow(b, e) => {
                let nb = re!(b);
                let ne = re!(e);
                if same(&nb, b) && same(&ne, e) { f.clone() } else { Arc::new(Df::Pow(nb, ne)) }
            }
            Df::Spline(def) => {
                let mut changed = false;
                let nd = def.map_coordinates(&mut |c: &DfArc| -> Result<DfArc, DfError> {
                    let n = self.apply(rule, c)?;
                    if !Arc::ptr_eq(&n, c) {
                        changed = true;
                    }
                    Ok(n)
                })?;
                if changed { Arc::new(Df::Spline(Arc::new(nd))) } else { f.clone() }
            }
            Df::Lerp(a, b, c) => {
                let na = re!(a);
                let nb = re!(b);
                let nc = re!(c);
                if same(&na, a) && same(&nb, b) && same(&nc, c) {
                    f.clone()
                } else {
                    Arc::new(Df::Lerp(na, nb, nc))
                }
            }
            Df::Clamp(i, lo, hi) => {
                let n = re!(i);
                if same(&n, i) { f.clone() } else { Arc::new(Df::Clamp(n, *lo, *hi)) }
            }
            Df::RangeChoice { input, min_inclusive, max_exclusive, in_range, out_of_range } => {
                let ni = re!(input);
                let na = re!(in_range);
                let nb = re!(out_of_range);
                if same(&ni, input) && same(&na, in_range) && same(&nb, out_of_range) {
                    f.clone()
                } else {
                    Arc::new(Df::RangeChoice {
                        input: ni,
                        min_inclusive: *min_inclusive,
                        max_exclusive: *max_exclusive,
                        in_range: na,
                        out_of_range: nb,
                    })
                }
            }
            Df::IntervalSelect { input, thresholds, functions } => {
                let ni = re!(input);
                let mut changed = false;
                let mut nf = Vec::with_capacity(functions.len());
                for g in functions {
                    let n = re!(g);
                    if !same(&n, g) {
                        changed = true;
                    }
                    nf.push(n);
                }
                if same(&ni, input) && !changed {
                    f.clone()
                } else {
                    Arc::new(Df::IntervalSelect { input: ni, thresholds: thresholds.clone(), functions: nf })
                }
            }
            Df::Cache(i) => {
                let n = re!(i);
                if same(&n, i) { f.clone() } else { Arc::new(Df::Cache(n)) }
            }
            Df::BlendDensity(i) => {
                let n = re!(i);
                if same(&n, i) { f.clone() } else { Arc::new(Df::BlendDensity(n)) }
            }
            Df::Interpolated { input, cell_xz, cell_y } => {
                let n = re!(input);
                if same(&n, input) {
                    f.clone()
                } else {
                    Arc::new(Df::Interpolated { input: n, cell_xz: *cell_xz, cell_y: *cell_y })
                }
            }
            Df::Slice { axis, coordinate, input } => {
                let n = re!(input);
                if same(&n, input) {
                    f.clone()
                } else {
                    Arc::new(Df::Slice { axis: *axis, coordinate: *coordinate, input: n })
                }
            }
            Df::FindTopSurface { density, upper_bound, lower_bound, cell_height } => {
                let nd = re!(density);
                let nu = re!(upper_bound);
                if same(&nd, density) && same(&nu, upper_bound) {
                    f.clone()
                } else {
                    Arc::new(Df::FindTopSurface {
                        density: nd,
                        upper_bound: nu,
                        lower_bound: *lower_bound,
                        cell_height: *cell_height,
                    })
                }
            }
        })
    }

    /// vanilla: `DensityFunction.domainAxes()`.
    pub fn domain_axes(&self, f: &DfArc) -> Result<u8, DfError> {
        Ok(match &**f {
            Df::Constant(_) => 0,
            Df::Ref(r) => self.domain_axes(&r.value)?,
            Df::Noise { xz_scale, y_scale, shift_x, shift_y, shift_z, .. } => {
                let mut axes = ALL_AXES;
                if y_scale.0 == 0.0 {
                    axes &= !AXIS_Y;
                }
                if xz_scale.0 == 0.0 {
                    axes &= !(AXIS_X | AXIS_Z);
                }
                axes | self.domain_axes(shift_x)? | self.domain_axes(shift_y)? | self.domain_axes(shift_z)?
            }
            Df::EndIslands | Df::ShiftA(_) | Df::ShiftB(_) => AXIS_X | AXIS_Z,
            Df::DistanceToPoint { .. } | Df::Shift(_) | Df::OldBlendedNoise { .. } => ALL_AXES,
            Df::Gradient { axis, .. } => axis.bits(),
            Df::Unary(_, i) | Df::Clamp(i, _, _) | Df::Cache(i) | Df::BlendDensity(i) => self.domain_axes(i)?,
            Df::Interpolated { input, .. } => self.domain_axes(input)?,
            Df::Round(_, a, b) | Df::Binary(_, a, b) | Df::Pow(a, b) => self.domain_axes(a)? | self.domain_axes(b)?,
            Df::Spline(def) => {
                let mut axes = 0u8;
                let mut err = None;
                def.for_each_coordinate(&mut |c| match self.domain_axes(c) {
                    Ok(a) => axes |= a,
                    Err(e) => err = Some(e),
                });
                if let Some(e) = err {
                    return Err(e);
                }
                axes
            }
            Df::Lerp(a, b, c) => self.domain_axes(a)? | self.domain_axes(b)? | self.domain_axes(c)?,
            Df::RangeChoice { input, in_range, out_of_range, .. } => {
                self.domain_axes(input)? | self.domain_axes(in_range)? | self.domain_axes(out_of_range)?
            }
            Df::IntervalSelect { input, functions, .. } => {
                let mut axes = self.domain_axes(input)?;
                for g in functions {
                    axes |= self.domain_axes(g)?;
                }
                axes
            }
            Df::Slice { axis, input, .. } => self.domain_axes(input)? & !axis.bits(),
            Df::FindTopSurface { density, upper_bound, .. } => {
                (self.domain_axes(density)? | self.domain_axes(upper_bound)?) & !AXIS_Y
            }
            Df::Simple(SimpleKind::BlendAlpha) | Df::Simple(SimpleKind::BlendOffset) => AXIS_X | AXIS_Z,
            Df::Simple(SimpleKind::Beardifier) => ALL_AXES,
            Df::Prepared(p) => p.axes,
        })
    }

    /// vanilla: `DensityFunction.range()`.
    pub fn range(&self, f: &DfArc) -> Result<Interval, DfError> {
        Ok(match &**f {
            Df::Constant(v) => Interval::exact(v.0)?,
            Df::Ref(r) => self.range(&r.value)?,
            Df::Noise { noise, .. } => noise.def.range(),
            Df::EndIslands => Interval::of(-0.84375, 0.5625)?,
            Df::DistanceToPoint { .. } => Interval::of(0.0, f32::INFINITY)?,
            Df::Gradient { from_value, to_value, .. } => Interval::encapsulating_vals(from_value.0, to_value.0)?,
            Df::ShiftA(n) | Df::ShiftB(n) | Df::Shift(n) => Interval::mul(n.def.range(), Interval::exact(4.0)?)?,
            Df::Unary(op, i) => {
                let r = self.range(i)?;
                match op {
                    UnaryOp::Abs => Interval::abs(r)?,
                    UnaryOp::Square => Interval::square(r)?,
                    UnaryOp::Cube => Interval::map_monotonic(r, cube_f)?,
                    UnaryOp::Sqrt => Interval::pow(r, Interval::exact(0.5)?)?,
                    UnaryOp::HalfNegative => Interval::map_monotonic(r, |v| if v > 0.0 { v } else { v * 0.5 })?,
                    UnaryOp::QuarterNegative => Interval::map_monotonic(r, |v| if v > 0.0 { v } else { v * 0.25 })?,
                    UnaryOp::Reciprocal => Interval::reciprocal(r)?,
                    UnaryOp::Negate => Interval::sub(Interval::exact(0.0)?, r)?,
                    UnaryOp::Squeeze => Interval::map_monotonic(r, |v| {
                        let c = crate::mth::clamp_f(v, -1.0, 1.0);
                        c / 2.0 - cube_f(c) / 24.0
                    })?,
                    UnaryOp::Log => Interval::log(r)?,
                    UnaryOp::Sign => Interval::sign(r)?,
                }
            }
            Df::Round(op, i, m) => {
                let mr = self.range(m)?;
                let op = *op;
                let mapped = Interval::map_monotonic(Interval::div(self.range(i)?, mr)?, |v| round_value(v, op))?;
                Interval::mul(mapped, mr)?
            }
            Df::Binary(op, l, r) => {
                let a = self.range(l)?;
                let b = self.range(r)?;
                match op {
                    BinaryOp::Add => Interval::add(a, b)?,
                    BinaryOp::Sub => Interval::sub(a, b)?,
                    BinaryOp::Mul => Interval::mul(a, b)?,
                    BinaryOp::Div => Interval::div(a, b)?,
                    BinaryOp::Min => Interval::min(a, b)?,
                    BinaryOp::Max => Interval::max(a, b)?,
                }
            }
            Df::Pow(b, e) => Interval::pow(self.range(b)?, self.range(e)?)?,
            Df::Spline(def) => def.range(&mut |c| self.range(c))?,
            Df::Lerp(a, b, c) => Interval::lerp(self.range(a)?, self.range(b)?, self.range(c)?)?,
            Df::Clamp(i, lo, hi) => Interval::clamp(self.range(i)?, lo.0, hi.0)?,
            Df::RangeChoice { in_range, out_of_range, .. } => {
                Interval::encapsulating_list(&[self.range(in_range)?, self.range(out_of_range)?])?
            }
            Df::IntervalSelect { functions, .. } => {
                let mut rs = Vec::with_capacity(functions.len());
                for g in functions {
                    rs.push(self.range(g)?);
                }
                Interval::encapsulating_list(&rs)?
            }
            Df::Cache(i) | Df::BlendDensity(i) => self.range(i)?,
            Df::Interpolated { input, .. } | Df::Slice { input, .. } => self.range(input)?,
            Df::FindTopSurface { upper_bound, lower_bound, .. } => {
                let ub = self.range(upper_bound)?;
                Interval::of(*lower_bound as f32, max_f(*lower_bound as f32, ub.max))?
            }
            Df::OldBlendedNoise { y_scale, smear, .. } => {
                blended_fbm_range(-15, 684.412 * y_scale.0 * smear.0, LIMIT_FACTOR)?
            }
            Df::Simple(SimpleKind::BlendAlpha) => Interval::of(0.0, 1.0)?,
            Df::Simple(_) => Interval::INFINITE,
            Df::Prepared(p) => p.range,
        })
    }

    /// vanilla: `DensityFunction.compileSampler` for an optimized tree.
    pub fn compile(&mut self, f: &DfArc) -> Result<NodeId, DfError> {
        Ok(match &**f {
            Df::Constant(v) => self.program.push(Node::Constant(v.0)),
            Df::Ref(r) => self.compile(&r.value.clone())?,
            Df::Noise { noise, xz_scale, y_scale, shift_x, shift_y, shift_z } => {
                let n = self.create_noise_sampler(noise)?;
                if shift_x.is_zero() && shift_y.is_zero() && shift_z.is_zero() {
                    self.program.push(Node::Noise { noise: n, xz: xz_scale.0, y: y_scale.0 })
                } else {
                    let sx = self.compile(shift_x)?;
                    let sz = self.compile(shift_z)?;
                    if shift_y.is_zero() {
                        self.program.push(Node::NoiseXz { sx, sz, noise: n, xz: xz_scale.0, y: y_scale.0 })
                    } else {
                        let sy = self.compile(shift_y)?;
                        self.program.push(Node::NoiseXyz { sx, sy, sz, noise: n, xz: xz_scale.0, y: y_scale.0 })
                    }
                }
            }
            Df::EndIslands => {
                let mut r = RandomSource::Legacy(LegacyRandom::new(self.env.seed));
                r.consume_count(17292);
                let s = SimplexNoise::new_discard_offset(&mut r, true);
                self.program.simplex.push(s);
                let id = (self.program.simplex.len() - 1) as u32;
                self.program.push(Node::EndIslands { simplex: id })
            }
            Df::DistanceToPoint { point, metric } => {
                self.program.push(Node::DistanceToPoint { x: point[0], y: point[1], z: point[2], metric: *metric })
            }
            Df::Gradient { axis, tiling, from, to, from_value, to_value } => {
                let range = to.wrapping_sub(*from);
                let factor = (to_value.0 - from_value.0) / range as f32;
                let n = match tiling {
                    Tiling::ClampToEdge => Node::GradientClamped {
                        axis: *axis,
                        from: *from,
                        min: (*from).min(*to),
                        max: (*from).max(*to),
                        from_value: from_value.0,
                        factor,
                    },
                    Tiling::Repeat => Node::GradientRepeat { axis: *axis, from: *from, range, from_value: from_value.0, factor },
                    Tiling::MirroredRepeat => {
                        Node::GradientMirrored { axis: *axis, from: *from, range, from_value: from_value.0, factor }
                    }
                };
                self.program.push(n)
            }
            Df::ShiftA(nr) => {
                let n = self.create_noise_sampler(nr)?;
                let inner = self.program.push(Node::Noise { noise: n, xz: 0.25, y: 0.0 });
                self.program.push(Node::ConstMul(inner, 4.0))
            }
            Df::Shift(nr) => {
                let n = self.create_noise_sampler(nr)?;
                let inner = self.program.push(Node::Noise { noise: n, xz: 0.25, y: 0.25 });
                self.program.push(Node::ConstMul(inner, 4.0))
            }
            Df::ShiftB(nr) => {
                let n = self.create_noise_sampler(nr)?;
                self.program.push(Node::ShiftB { noise: n })
            }
            Df::Unary(op, i) => {
                let c = self.compile(i)?;
                let n = match op {
                    UnaryOp::Abs => Node::Abs(c),
                    UnaryOp::Square => Node::Square(c),
                    UnaryOp::Cube => Node::Cube(c),
                    UnaryOp::Sqrt => Node::Sqrt(c),
                    UnaryOp::HalfNegative => Node::LeakyRelu(c, 0.5),
                    UnaryOp::QuarterNegative => Node::LeakyRelu(c, 0.25),
                    UnaryOp::Reciprocal => Node::Reciprocal(c),
                    UnaryOp::Negate => Node::Negate(c),
                    UnaryOp::Squeeze => Node::Squeeze(c),
                    UnaryOp::Log => Node::Log(c),
                    UnaryOp::Sign => Node::Sign(c),
                };
                self.program.push(n)
            }
            Df::Round(op, i, m) => {
                let ci = self.compile(i)?;
                if m.as_constant() == Some(1.0) {
                    self.program.push(Node::RoundInteger(*op, ci))
                } else {
                    let cm = self.compile(m)?;
                    self.program.push(Node::Round(*op, ci, cm))
                }
            }
            Df::Binary(op, l, r) => {
                let ls = self.compile(l)?;
                let rs = self.compile(r)?;
                let lc = l.as_constant();
                let rc = r.as_constant();
                let n = match op {
                    BinaryOp::Add => match (lc, rc) {
                        (Some(v), _) => Node::ConstAdd(rs, v),
                        (_, Some(v)) => Node::ConstAdd(ls, v),
                        _ => Node::Add(ls, rs),
                    },
                    BinaryOp::Sub => match (lc, rc) {
                        (Some(v), _) => Node::ConstSub(v, rs),
                        (_, Some(v)) => Node::ConstAdd(ls, -v),
                        _ => Node::Sub(ls, rs),
                    },
                    BinaryOp::Mul => match (lc, rc) {
                        (Some(v), _) => Node::ConstMul(rs, v),
                        (_, Some(v)) => Node::ConstMul(ls, v),
                        _ => Node::Mul(ls, rs),
                    },
                    BinaryOp::Div => match (lc, rc) {
                        (Some(v), _) => Node::ConstDiv(v, rs),
                        (_, Some(v)) => Node::ConstMul(ls, 1.0 / v),
                        _ => Node::Div(ls, rs),
                    },
                    BinaryOp::Min => {
                        let lr = self.range(l)?;
                        let rr = self.range(r)?;
                        if lr.max < rr.min {
                            return Ok(ls);
                        }
                        if rr.max < lr.min {
                            return Ok(rs);
                        }
                        match (lc, rc) {
                            (Some(v), _) => Node::ConstMin(rs, v),
                            (_, Some(v)) => Node::ConstMin(ls, v),
                            _ => Node::Min(ls, rs, rr.min),
                        }
                    }
                    BinaryOp::Max => {
                        let lr = self.range(l)?;
                        let rr = self.range(r)?;
                        if lr.min > rr.max {
                            return Ok(ls);
                        }
                        if rr.min > lr.max {
                            return Ok(rs);
                        }
                        match (lc, rc) {
                            (Some(v), _) => Node::ConstMax(rs, v),
                            (_, Some(v)) => Node::ConstMax(ls, v),
                            _ => Node::Max(ls, rs, rr.max),
                        }
                    }
                };
                self.program.push(n)
            }
            Df::Pow(b, e) => {
                let bs = self.compile(b)?;
                let es = self.compile(e)?;
                if let Some(bv) = b.as_constant() {
                    self.program.push(Node::PowConstBase(bv as f64, es))
                } else if let Some(ev) = e.as_constant() {
                    let abs = ev.abs();
                    let special = if abs == 0.5 {
                        self.program.push(Node::Sqrt(bs))
                    } else if abs == 1.0 {
                        bs
                    } else if abs == 2.0 {
                        self.program.push(Node::Square(bs))
                    } else if abs == 3.0 {
                        self.program.push(Node::Cube(bs))
                    } else {
                        return Ok(self.program.push(Node::PowConstExponent(bs, ev as f64)));
                    };
                    if ev >= 0.0 { special } else { self.program.push(Node::Reciprocal(special)) }
                } else {
                    self.program.push(Node::Pow(bs, es))
                }
            }
            Df::Spline(def) => {
                let mut coords: Vec<(DfArc, NodeId)> = Vec::new();
                let prog = self.compile_spline(def, &mut coords)?;
                let nodes = coords.into_iter().map(|(_, n)| n).collect();
                self.program.push(Node::Spline { prog: Box::new(prog), coords: nodes })
            }
            Df::Lerp(a, b, c) => {
                let sa = self.compile(a)?;
                let sb = self.compile(b)?;
                let sc = self.compile(c)?;
                if let Some(v) = b.as_constant() {
                    self.program.push(Node::LerpConstFirst(sa, v, sc))
                } else if let Some(v) = c.as_constant() {
                    self.program.push(Node::LerpConstSecond(sa, sb, v))
                } else {
                    self.program.push(Node::Lerp(sa, sb, sc))
                }
            }
            Df::Clamp(i, lo, hi) => {
                let c = self.compile(i)?;
                self.program.push(Node::Clamp(c, lo.0, hi.0))
            }
            Df::RangeChoice { input, min_inclusive, max_exclusive, in_range, out_of_range } => {
                let si = self.compile(input)?;
                if let (Some(a), Some(b)) = (in_range.as_constant(), out_of_range.as_constant()) {
                    self.program.push(Node::RangeChoiceConst {
                        input: si,
                        min: min_inclusive.0,
                        max: max_exclusive.0,
                        in_range: a,
                        out_range: b,
                    })
                } else {
                    let a = self.compile(in_range)?;
                    let b = self.compile(out_of_range)?;
                    self.program.push(Node::RangeChoice {
                        input: si,
                        min: min_inclusive.0,
                        max: max_exclusive.0,
                        in_range: a,
                        out_range: b,
                    })
                }
            }
            Df::IntervalSelect { input, thresholds, functions } => {
                let si = self.compile(input)?;
                if thresholds.len() == 1 {
                    let below = self.compile(&functions[0])?;
                    let above = self.compile(&functions[functions.len() - 1])?;
                    self.program.push(Node::IntervalSelectSingle { input: si, threshold: thresholds[0].0, below, above })
                } else {
                    let mut ss = Vec::with_capacity(functions.len());
                    for g in functions {
                        ss.push(self.compile(g)?);
                    }
                    self.program.push(Node::IntervalSelect {
                        input: si,
                        thresholds: thresholds.iter().map(|t| t.0).collect(),
                        samplers: ss,
                    })
                }
            }
            Df::Cache(_) => return Err(DfError("Cannot compile cache before it has been deduplicated".into())),
            Df::BlendDensity(i) => {
                let c = self.compile(i)?;
                self.program.push(Node::BlendDensity(c))
            }
            Df::Interpolated { input, cell_xz, cell_y } => {
                let c = self.compile(input)?;
                self.program.push(Node::Interpolated {
                    input: c,
                    cxz: *cell_xz,
                    cy: *cell_y,
                    inv_xz: 1.0 / *cell_xz as f32,
                    inv_y: 1.0 / *cell_y as f32,
                })
            }
            Df::Slice { axis, coordinate, input } => {
                if let Df::Slice { axis: ia, coordinate: ic, input: ii } = &**input {
                    let pair = matches!((axis, ia), (Axis::X, Axis::Z) | (Axis::Z, Axis::X));
                    if pair {
                        let (x, z) = if *axis == Axis::X { (*coordinate, *ic) } else { (*ic, *coordinate) };
                        let c = self.compile(ii)?;
                        return Ok(self.program.push(Node::SliceXz(c, x, z)));
                    }
                }
                let c = self.compile(input)?;
                let n = match axis {
                    Axis::X => Node::SliceX(c, *coordinate),
                    Axis::Y => Node::SliceY(c, *coordinate),
                    Axis::Z => Node::SliceZ(c, *coordinate),
                };
                self.program.push(n)
            }
            Df::FindTopSurface { density, upper_bound, lower_bound, cell_height } => {
                let d = self.compile(density)?;
                let u = self.compile(upper_bound)?;
                let s = self.program.push(Node::FindTopSurface { density: d, upper: u, lower: *lower_bound, cell_height: *cell_height });
                self.program.push(Node::SliceY(s, 0))
            }
            Df::OldBlendedNoise { xz_scale, y_scale, xz_factor, y_factor, smear } => {
                let mut r = if self.env.legacy_random {
                    RandomSource::Legacy(LegacyRandom::new(self.env.seed))
                } else {
                    self.env.random.from_hash_of("minecraft:terrain")
                };
                let xz_mult = 684.412 * xz_scale.0;
                let y_mult = 684.412 * y_scale.0;
                let limit_smear = y_mult * smear.0;
                let main_smear = limit_smear / y_factor.0;
                let min_n = blended_create_fbm(&mut r, -15, limit_smear, LIMIT_FACTOR)?;
                let max_n = blended_create_fbm(&mut r, -15, limit_smear, LIMIT_FACTOR)?;
                let main_n = blended_create_fbm(&mut r, -7, main_smear, 12.75)?;
                let push_noise = |prog: &mut Program, n| {
                    prog.noises.push(Noise::Stack(Box::new(n)));
                    (prog.noises.len() - 1) as u32
                };
                let i_min = push_noise(&mut self.program, min_n);
                let i_max = push_noise(&mut self.program, max_n);
                let i_main = push_noise(&mut self.program, main_n);
                let s_min = self.program.push(Node::Noise { noise: i_min, xz: xz_mult, y: y_mult });
                let s_max = self.program.push(Node::Noise { noise: i_max, xz: xz_mult, y: y_mult });
                let s_main = self.program.push(Node::Noise { noise: i_main, xz: xz_mult / xz_factor.0, y: y_mult / y_factor.0 });
                let add = self.program.push(Node::ConstAdd(s_main, 0.5));
                let choice = self.program.push(Node::Clamp(add, 0.0, 1.0));
                self.program.push(Node::Lerp(choice, s_min, s_max))
            }
            Df::Simple(k) => match k {
                SimpleKind::BlendAlpha => self.program.push(Node::ContextBound(ContextKey::BlendAlpha, 1.0)),
                SimpleKind::BlendOffset => self.program.push(Node::ContextBound(ContextKey::BlendOffset, 0.0)),
                SimpleKind::Beardifier => self.program.push(Node::ContextBound(ContextKey::Beardifier, 0.0)),
            },
            Df::Prepared(p) => p.node,
        })
    }

    fn compile_spline(&mut self, def: &SplineDef, coords: &mut Vec<(DfArc, NodeId)>) -> Result<SplineProg, DfError> {
        Ok(match def {
            SplineDef::Constant(v) => SplineProg::Constant(v.0),
            SplineDef::Multipoint { coordinate, locations, values, derivatives } => {
                let idx = match coords.iter().position(|(d, _)| d == coordinate) {
                    Some(i) => i,
                    None => {
                        let n = self.compile(coordinate)?;
                        coords.push((coordinate.clone(), n));
                        coords.len() - 1
                    }
                };
                let mut vs = Vec::with_capacity(values.len());
                for v in values {
                    vs.push(self.compile_spline(v, coords)?);
                }
                SplineProg::Multipoint { coord: idx as u32, locations: locations.clone(), values: vs, derivatives: derivatives.clone() }
            }
        })
    }
}

/// `BlendedNoise.LIMIT_FACTOR` (a float literal widened to double).
const LIMIT_FACTOR: f64 = 0.99998474f32 as f64;

fn round_value(v: f32, op: RoundOp) -> f32 {
    match op {
        RoundOp::Floor => (v as f64).floor() as f32,
        RoundOp::Round => crate::mth::round_f(v) as f32,
        RoundOp::Ceil => (v as f64).ceil() as f32,
        RoundOp::Truncate => {
            if v > 0.0 { (v as f64).floor() as f32 } else { (v as f64).ceil() as f32 }
        }
    }
}

/// vanilla: `DfRewriteRule.SliceUniformAxes.removeAxes`.
fn remove_axes(f: DfArc, axes: u8) -> DfArc {
    let mut existing = 0u8;
    let mut cur = &f;
    while let Df::Slice { axis, input, .. } = &**cur {
        existing |= axis.bits();
        cur = input;
    }
    let filtered = axes & !existing;
    let mut f = f;
    if filtered & AXIS_X != 0 {
        f = Arc::new(Df::Slice { axis: Axis::X, coordinate: 0, input: f });
    }
    if filtered & AXIS_Z != 0 {
        f = Arc::new(Df::Slice { axis: Axis::Z, coordinate: 0, input: f });
    }
    if filtered & AXIS_Y != 0 {
        f = Arc::new(Df::Slice { axis: Axis::Y, coordinate: 0, input: f });
    }
    f
}
