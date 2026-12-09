//! Compiled density samplers (vanilla `DensitySampler` implementations), stored as an arena of
//! nodes. Every node implements both `sampleValue` (point) and `sampleVolume` (grid) exactly as
//! the corresponding vanilla sampler, including evaluation order and short-circuits, because
//! cache cells make results depend on which path filled them.
#![allow(clippy::needless_range_loop, clippy::manual_memcpy)]

use super::context::SamplerContext;
use super::spline::SplineProg;
use super::{Axis, Metric, RoundOp};
use crate::mth::{self, clamp_f, cube_f, lerp_f, lerp3_f, max_f, min_f, signum_f, sqrt_f, square_f};
use crate::noise::{Noise, SimplexNoise};
use crate::volume::DensityVolume;

pub type NodeId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextKey {
    BlendAlpha,
    BlendOffset,
    Beardifier,
}

#[derive(Clone, Debug)]
pub enum Node {
    Constant(f32),
    /// `NoiseFunction.Sampler`.
    Noise {
        noise: u32,
        xz: f64,
        y: f64,
    },
    /// `NoiseFunction.ShiftedXzSampler`.
    NoiseXz {
        sx: NodeId,
        sz: NodeId,
        noise: u32,
        xz: f64,
        y: f64,
    },
    /// `NoiseFunction.ShiftedXyzSampler`.
    NoiseXyz {
        sx: NodeId,
        sy: NodeId,
        sz: NodeId,
        noise: u32,
        xz: f64,
        y: f64,
    },
    /// `ShiftNoiseFunction.ShiftB` anonymous sampler.
    ShiftB {
        noise: u32,
    },
    EndIslands {
        simplex: u32,
    },
    DistanceToPoint {
        x: i32,
        y: i32,
        z: i32,
        metric: Metric,
    },
    GradientClamped {
        axis: Axis,
        from: i32,
        min: i32,
        max: i32,
        from_value: f32,
        factor: f32,
    },
    GradientRepeat {
        axis: Axis,
        from: i32,
        range: i32,
        from_value: f32,
        factor: f32,
    },
    GradientMirrored {
        axis: Axis,
        from: i32,
        range: i32,
        from_value: f32,
        factor: f32,
    },
    Abs(NodeId),
    Square(NodeId),
    Cube(NodeId),
    Sqrt(NodeId),
    LeakyRelu(NodeId, f32),
    Reciprocal(NodeId),
    Negate(NodeId),
    Squeeze(NodeId),
    Log(NodeId),
    Sign(NodeId),
    Add(NodeId, NodeId),
    ConstAdd(NodeId, f32),
    Sub(NodeId, NodeId),
    ConstSub(f32, NodeId),
    Mul(NodeId, NodeId),
    ConstMul(NodeId, f32),
    Div(NodeId, NodeId),
    ConstDiv(f32, NodeId),
    Min(NodeId, NodeId, f32),
    Max(NodeId, NodeId, f32),
    ConstMin(NodeId, f32),
    ConstMax(NodeId, f32),
    PowConstBase(f64, NodeId),
    PowConstExponent(NodeId, f64),
    Pow(NodeId, NodeId),
    RoundInteger(RoundOp, NodeId),
    Round(RoundOp, NodeId, NodeId),
    Spline {
        prog: Box<SplineProg>,
        coords: Vec<NodeId>,
    },
    Lerp(NodeId, NodeId, NodeId),
    LerpConstFirst(NodeId, f32, NodeId),
    LerpConstSecond(NodeId, NodeId, f32),
    Clamp(NodeId, f32, f32),
    RangeChoice {
        input: NodeId,
        min: f32,
        max: f32,
        in_range: NodeId,
        out_range: NodeId,
    },
    RangeChoiceConst {
        input: NodeId,
        min: f32,
        max: f32,
        in_range: f32,
        out_range: f32,
    },
    IntervalSelect {
        input: NodeId,
        thresholds: Vec<f32>,
        samplers: Vec<NodeId>,
    },
    IntervalSelectSingle {
        input: NodeId,
        threshold: f32,
        below: NodeId,
        above: NodeId,
    },
    Caching {
        id: u32,
        input: NodeId,
    },
    BlendDensity(NodeId),
    Interpolated {
        input: NodeId,
        cxz: i32,
        cy: i32,
        inv_xz: f32,
        inv_y: f32,
    },
    SliceX(NodeId, i32),
    SliceY(NodeId, i32),
    SliceZ(NodeId, i32),
    SliceXz(NodeId, i32, i32),
    FindTopSurface {
        density: NodeId,
        upper: NodeId,
        lower: i32,
        cell_height: i32,
    },
    /// `ContextBoundSampler` with a constant fallback.
    ContextBound(ContextKey, f32),
}

/// The compiled sampler graph of one `RandomState`, plus instantiated noises.
#[derive(Default)]
pub struct Program {
    pub nodes: Vec<Node>,
    pub noises: Vec<Noise>,
    pub simplex: Vec<SimplexNoise>,
}

#[inline(always)]
fn round_to_integer(input: f32, op: RoundOp) -> f32 {
    match op {
        RoundOp::Floor => (input as f64).floor() as f32,
        RoundOp::Round => mth::round_f(input) as f32,
        RoundOp::Ceil => (input as f64).ceil() as f32,
        RoundOp::Truncate => {
            if input > 0.0 {
                (input as f64).floor() as f32
            } else {
                (input as f64).ceil() as f32
            }
        }
    }
}

#[inline(always)]
fn squeeze(x: f32) -> f32 {
    let c = clamp_f(x, -1.0, 1.0);
    c / 2.0 - cube_f(c) / 24.0
}

#[inline(always)]
fn metric(m: Metric, dx: f32, dy: f32, dz: f32) -> f32 {
    match m {
        Metric::Euclidean => sqrt_f(dx * dx + dy * dy + dz * dz),
        Metric::EuclideanSquared => dx * dx + dy * dy + dz * dz,
        Metric::Manhattan => dx.abs() + dy.abs() + dz.abs(),
        Metric::Chebyshev => max_f(max_f(dx.abs(), dy.abs()), dz.abs()),
    }
}

/// vanilla: `EndIslandFunction.getHeightValue`.
fn end_island_height(noise: &SimplexNoise, section_x: i32, section_z: i32) -> f32 {
    let chunk_x = section_x / 2;
    let chunk_z = section_z / 2;
    let sub_x = section_x % 2;
    let sub_z = section_z % 2;
    let mut doffs = -100.0f32;
    for xo in -12..=12 {
        for zo in -12..=12 {
            let tx = chunk_x.wrapping_add(xo) as i64;
            let tz = chunk_z.wrapping_add(zo) as i64;
            if tx * tx + tz * tz > 4096 && noise.get2(tx as f64, tz as f64) < -0.9f32 {
                let size = ((tx as f32).abs() * 3439.0 + (tz as f32).abs() * 147.0) % 13.0 + 9.0;
                let xd = (sub_x - xo * 2) as f32;
                let zd = (sub_z - zo * 2) as f32;
                let nd = 100.0 - sqrt_f(xd * xd + zd * zd) * size;
                doffs = max_f(doffs, clamp_f(nd, -100.0, 80.0));
            }
        }
    }
    doffs
}

#[inline(always)]
fn gradient_compute(node: &Node, c: i32) -> f32 {
    match *node {
        Node::GradientClamped { from, min, max, from_value, factor, .. } => {
            let rel = mth::clamp_i(c, min, max).wrapping_sub(from);
            from_value + rel as f32 * factor
        }
        Node::GradientRepeat { from, range, from_value, factor, .. } => {
            let rel = c.wrapping_sub(from);
            from_value + mth::floor_mod(rel, range) as f32 * factor
        }
        Node::GradientMirrored { from, range, from_value, factor, .. } => {
            let rel = c.wrapping_sub(from);
            let tile = mth::floor_div(rel, range);
            let local = rel.wrapping_sub(tile.wrapping_mul(range));
            if tile & 1 == 0 { from_value + local as f32 * factor } else { from_value + range.wrapping_sub(local) as f32 * factor }
        }
        _ => unreachable!(),
    }
}

impl Program {
    pub fn push(&mut self, n: Node) -> NodeId {
        self.nodes.push(n);
        (self.nodes.len() - 1) as NodeId
    }

    /// vanilla: `DensitySampler.sampleValue`.
    pub fn sample_value(&self, ctx: &mut SamplerContext, id: NodeId, x: i32, y: i32, z: i32) -> f32 {
        let node = &self.nodes[id as usize];
        match *node {
            Node::Constant(v) => v,
            Node::Noise { noise, xz, y: ys } => self.noises[noise as usize].get(x as f64 * xz, y as f64 * ys, z as f64 * xz),
            Node::NoiseXz { sx, sz, noise, xz, y: ys } => {
                let nx = x as f64 * xz + self.sample_value(ctx, sx, x, y, z) as f64;
                let ny = y as f64 * ys;
                let nz = z as f64 * xz + self.sample_value(ctx, sz, x, y, z) as f64;
                self.noises[noise as usize].get(nx, ny, nz)
            }
            Node::NoiseXyz { sx, sy, sz, noise, xz, y: ys } => {
                let nx = x as f64 * xz + self.sample_value(ctx, sx, x, y, z) as f64;
                let ny = y as f64 * ys + self.sample_value(ctx, sy, x, y, z) as f64;
                let nz = z as f64 * xz + self.sample_value(ctx, sz, x, y, z) as f64;
                self.noises[noise as usize].get(nx, ny, nz)
            }
            Node::ShiftB { noise } => self.noises[noise as usize].get(z as f64 * 0.25, x as f64 * 0.25, 0.0) * 4.0,
            Node::EndIslands { simplex } => (end_island_height(&self.simplex[simplex as usize], x / 8, z / 8) - 8.0) / 128.0,
            Node::DistanceToPoint { x: px, y: py, z: pz, metric: m } => {
                metric(m, px.wrapping_sub(x) as f32, py.wrapping_sub(y) as f32, pz.wrapping_sub(z) as f32)
            }
            Node::GradientClamped { axis, .. } | Node::GradientRepeat { axis, .. } | Node::GradientMirrored { axis, .. } => {
                gradient_compute(node, axis.choose(x, y, z))
            }
            Node::Abs(i) => self.sample_value(ctx, i, x, y, z).abs(),
            Node::Square(i) => square_f(self.sample_value(ctx, i, x, y, z)),
            Node::Cube(i) => cube_f(self.sample_value(ctx, i, x, y, z)),
            Node::Sqrt(i) => sqrt_f(self.sample_value(ctx, i, x, y, z)),
            Node::LeakyRelu(i, f) => {
                let v = self.sample_value(ctx, i, x, y, z);
                if v > 0.0 { v } else { v * f }
            }
            Node::Reciprocal(i) => 1.0 / self.sample_value(ctx, i, x, y, z),
            Node::Negate(i) => -self.sample_value(ctx, i, x, y, z),
            Node::Squeeze(i) => squeeze(self.sample_value(ctx, i, x, y, z)),
            Node::Log(i) => (self.sample_value(ctx, i, x, y, z) as f64).ln() as f32,
            Node::Sign(i) => signum_f(self.sample_value(ctx, i, x, y, z)),
            Node::Add(a, b) => self.sample_value(ctx, a, x, y, z) + self.sample_value(ctx, b, x, y, z),
            Node::ConstAdd(a, c) => self.sample_value(ctx, a, x, y, z) + c,
            Node::Sub(a, b) => self.sample_value(ctx, a, x, y, z) - self.sample_value(ctx, b, x, y, z),
            Node::ConstSub(c, b) => c - self.sample_value(ctx, b, x, y, z),
            Node::Mul(a, b) => {
                let l = self.sample_value(ctx, a, x, y, z);
                if l == 0.0 { 0.0 } else { l * self.sample_value(ctx, b, x, y, z) }
            }
            Node::ConstMul(a, c) => self.sample_value(ctx, a, x, y, z) * c,
            Node::Div(a, b) => {
                let l = self.sample_value(ctx, a, x, y, z);
                if l == 0.0 { 0.0 } else { l / self.sample_value(ctx, b, x, y, z) }
            }
            Node::ConstDiv(c, b) => c / self.sample_value(ctx, b, x, y, z),
            Node::Min(a, b, rmin) => {
                let l = self.sample_value(ctx, a, x, y, z);
                if l <= rmin { l } else { min_f(l, self.sample_value(ctx, b, x, y, z)) }
            }
            Node::Max(a, b, rmax) => {
                let l = self.sample_value(ctx, a, x, y, z);
                if l >= rmax { l } else { max_f(l, self.sample_value(ctx, b, x, y, z)) }
            }
            Node::ConstMin(a, c) => min_f(self.sample_value(ctx, a, x, y, z), c),
            Node::ConstMax(a, c) => max_f(self.sample_value(ctx, a, x, y, z), c),
            Node::PowConstBase(b, e) => b.powf(self.sample_value(ctx, e, x, y, z) as f64) as f32,
            Node::PowConstExponent(b, e) => (self.sample_value(ctx, b, x, y, z) as f64).powf(e) as f32,
            Node::Pow(b, e) => {
                let bv = self.sample_value(ctx, b, x, y, z);
                let ev = self.sample_value(ctx, e, x, y, z);
                (bv as f64).powf(ev as f64) as f32
            }
            Node::RoundInteger(op, i) => round_to_integer(self.sample_value(ctx, i, x, y, z), op),
            Node::Round(op, i, m) => {
                let input = self.sample_value(ctx, i, x, y, z);
                let multiple = self.sample_value(ctx, m, x, y, z);
                if multiple == 0.0 { input } else { round_to_integer(input / multiple, op) * multiple }
            }
            Node::Spline { ref prog, ref coords } => {
                let mut cache = [f32::NAN; 32];
                let mut extra: Vec<f32> = Vec::new();
                if coords.len() > 32 {
                    extra = vec![f32::NAN; coords.len()];
                }
                prog.sample(&mut |c: u32| {
                    let slot = if coords.len() > 32 { &mut extra[c as usize] } else { &mut cache[c as usize] };
                    if !slot.is_nan() {
                        return *slot;
                    }
                    let v = self.sample_value(ctx, coords[c as usize], x, y, z);
                    *slot = v;
                    v
                })
            }
            Node::Lerp(a, f, s) => {
                let alpha = self.sample_value(ctx, a, x, y, z);
                if alpha == 0.0 {
                    return self.sample_value(ctx, f, x, y, z);
                }
                if alpha == 1.0 {
                    return self.sample_value(ctx, s, x, y, z);
                }
                let fv = self.sample_value(ctx, f, x, y, z);
                let sv = self.sample_value(ctx, s, x, y, z);
                lerp_f(alpha, fv, sv)
            }
            Node::LerpConstFirst(a, f, s) => {
                let alpha = self.sample_value(ctx, a, x, y, z);
                if alpha == 0.0 {
                    return f;
                }
                if alpha == 1.0 {
                    return self.sample_value(ctx, s, x, y, z);
                }
                lerp_f(alpha, f, self.sample_value(ctx, s, x, y, z))
            }
            Node::LerpConstSecond(a, f, s) => {
                let alpha = self.sample_value(ctx, a, x, y, z);
                if alpha == 0.0 {
                    return self.sample_value(ctx, f, x, y, z);
                }
                if alpha == 1.0 {
                    return s;
                }
                lerp_f(alpha, self.sample_value(ctx, f, x, y, z), s)
            }
            Node::Clamp(i, lo, hi) => clamp_f(self.sample_value(ctx, i, x, y, z), lo, hi),
            Node::RangeChoice { input, min, max, in_range, out_range } => {
                let v = self.sample_value(ctx, input, x, y, z);
                if v >= min && v < max { self.sample_value(ctx, in_range, x, y, z) } else { self.sample_value(ctx, out_range, x, y, z) }
            }
            Node::RangeChoiceConst { input, min, max, in_range, out_range } => {
                let v = self.sample_value(ctx, input, x, y, z);
                if v < min || v >= max { out_range } else { in_range }
            }
            Node::IntervalSelect { input, ref thresholds, ref samplers } => {
                let v = self.sample_value(ctx, input, x, y, z);
                let idx = select_index(thresholds, samplers.len(), v);
                self.sample_value(ctx, samplers[idx], x, y, z)
            }
            Node::IntervalSelectSingle { input, threshold, below, above } => {
                let v = self.sample_value(ctx, input, x, y, z);
                if v < threshold { self.sample_value(ctx, below, x, y, z) } else { self.sample_value(ctx, above, x, y, z) }
            }
            Node::Caching { id: cid, input } => {
                if !ctx.caches_enabled() {
                    return self.sample_value(ctx, input, x, y, z);
                }
                match ctx.cached_point(cid, x, y, z) {
                    Ok(v) => v,
                    Err(key) => {
                        let v = self.sample_value(ctx, input, x, y, z);
                        ctx.store_point(cid, key, v);
                        v
                    }
                }
            }
            Node::BlendDensity(i) => self.sample_value(ctx, i, x, y, z),
            Node::Interpolated { input, cxz, cy, .. } => {
                let xi = mth::floor_mod(x, cxz);
                let yi = mth::floor_mod(y, cy);
                let zi = mth::floor_mod(z, cxz);
                if xi == 0 && yi == 0 && zi == 0 {
                    return self.sample_value(ctx, input, x, y, z);
                }
                let vol = DensityVolume::new(2, 2, 2, x - xi, y - yi, z - zi, cxz, cy, cxz);
                let mut b = ctx.acquire(8);
                self.sample_volume(ctx, input, &mut b, &vol);
                let r = lerp3_f(
                    xi as f32 / cxz as f32,
                    yi as f32 / cy as f32,
                    zi as f32 / cxz as f32,
                    b[vol.index_unchecked(0, 0, 0)],
                    b[vol.index_unchecked(1, 0, 0)],
                    b[vol.index_unchecked(0, 1, 0)],
                    b[vol.index_unchecked(1, 1, 0)],
                    b[vol.index_unchecked(0, 0, 1)],
                    b[vol.index_unchecked(1, 0, 1)],
                    b[vol.index_unchecked(0, 1, 1)],
                    b[vol.index_unchecked(1, 1, 1)],
                );
                ctx.release(b);
                r
            }
            Node::SliceX(i, c) => self.sample_value(ctx, i, c, y, z),
            Node::SliceY(i, c) => self.sample_value(ctx, i, x, c, z),
            Node::SliceZ(i, c) => self.sample_value(ctx, i, x, y, c),
            Node::SliceXz(i, cx, cz) => self.sample_value(ctx, i, cx, y, cz),
            Node::FindTopSurface { density, upper, lower, cell_height } => {
                let ub = self.sample_value(ctx, upper, x, y, z);
                self.find_surface(ctx, density, lower, cell_height, x, z, ub) as f32
            }
            Node::ContextBound(key, fallback) => match (key, &ctx.beardifier) {
                (ContextKey::Beardifier, Some(b)) => b.sample_value(x, y, z),
                _ => fallback,
            },
        }
    }

    /// vanilla: `FindTopSurfaceFunction.Sampler.findSurfaceFrom`.
    #[allow(clippy::too_many_arguments)]
    fn find_surface(&self, ctx: &mut SamplerContext, density: NodeId, lower: i32, cell: i32, x: i32, z: i32, upper: f32) -> i32 {
        let top = mth::floor_f(upper / cell as f32).wrapping_mul(cell);
        if top <= lower {
            return lower;
        }
        let mut probe = top;
        loop {
            if probe < lower {
                return lower;
            }
            if self.sample_value(ctx, density, x, probe, z) <= 0.0 {
                probe = probe.wrapping_sub(cell);
            } else {
                return probe;
            }
        }
    }

    /// vanilla: `DensitySampler.sampleVolume`. `out.len()` must equal `vol.size()`.
    pub fn sample_volume(&self, ctx: &mut SamplerContext, id: NodeId, out: &mut [f32], vol: &DensityVolume) {
        let node = &self.nodes[id as usize];
        match *node {
            Node::Constant(v) => out.fill(v),
            Node::Noise { noise, xz, y } => {
                out.fill(0.0);
                self.noises[noise as usize].add_to_volume(out, vol, xz, y, 1.0);
            }
            Node::NoiseXz { sx, sz, noise, xz, y: ys } => {
                self.sample_volume(ctx, sx, out, vol);
                let mut zb = ctx.acquire(vol.size());
                self.sample_volume(ctx, sz, &mut zb, vol);
                let n = &self.noises[noise as usize];
                let mut i = 0usize;
                for iz in 0..vol.size_z {
                    let bz = vol.block_z(iz) as f64 * xz;
                    for ix in 0..vol.size_x {
                        let bx = vol.block_x(ix) as f64 * xz;
                        for iy in 0..vol.size_y {
                            let nx = bx + out[i] as f64;
                            let ny = vol.block_y(iy) as f64 * ys;
                            let nz = bz + zb[i] as f64;
                            out[i] = n.get(nx, ny, nz);
                            i += 1;
                        }
                    }
                }
                ctx.release(zb);
            }
            Node::NoiseXyz { sx, sy, sz, noise, xz, y: ys } => {
                self.sample_volume(ctx, sx, out, vol);
                let mut yb = ctx.acquire(vol.size());
                self.sample_volume(ctx, sy, &mut yb, vol);
                let mut zb = ctx.acquire(vol.size());
                self.sample_volume(ctx, sz, &mut zb, vol);
                let n = &self.noises[noise as usize];
                let mut i = 0usize;
                for iz in 0..vol.size_z {
                    let bz = vol.block_z(iz) as f64 * xz;
                    for ix in 0..vol.size_x {
                        let bx = vol.block_x(ix) as f64 * xz;
                        for iy in 0..vol.size_y {
                            let nx = bx + out[i] as f64;
                            let ny = vol.block_y(iy) as f64 * ys + yb[i] as f64;
                            let nz = bz + zb[i] as f64;
                            out[i] = n.get(nx, ny, nz);
                            i += 1;
                        }
                    }
                }
                ctx.release(zb);
                ctx.release(yb);
            }
            Node::ShiftB { noise } => {
                let tv = DensityVolume::new(vol.size_z, vol.size_x, 1, vol.min_z, vol.min_x, 0, vol.step_z, vol.step_x, 1);
                let mut tb = ctx.acquire(tv.size());
                tb.fill(0.0);
                self.noises[noise as usize].add_to_volume(&mut tb, &tv, 0.25, 0.25, 4.0);
                for iz in 0..vol.size_z {
                    for ix in 0..vol.size_x {
                        let v = tb[tv.index_unchecked(iz, ix, 0)];
                        let start = vol.index_unchecked(ix, 0, iz);
                        out[start..start + vol.size_y as usize].fill(v);
                    }
                }
                ctx.release(tb);
            }
            Node::EndIslands { .. } => {
                for iz in 0..vol.size_z {
                    let bz = vol.block_z(iz);
                    for ix in 0..vol.size_x {
                        let bx = vol.block_x(ix);
                        let v = self.sample_value(ctx, id, bx, 0, bz);
                        let start = vol.index_unchecked(ix, 0, iz);
                        out[start..start + vol.size_y as usize].fill(v);
                    }
                }
            }
            Node::DistanceToPoint { .. } => self.naive_volume(ctx, id, out, vol),
            Node::GradientClamped { axis, .. } | Node::GradientRepeat { axis, .. } | Node::GradientMirrored { axis, .. } => match axis {
                Axis::X => {
                    for ix in 0..vol.size_x {
                        let v = gradient_compute(node, vol.block_x(ix));
                        for iz in 0..vol.size_z {
                            let s = vol.index_unchecked(ix, 0, iz);
                            out[s..s + vol.size_y as usize].fill(v);
                        }
                    }
                }
                Axis::Y => {
                    // same values as vanilla's per-row loop, written column by column
                    let ny = vol.size_y as usize;
                    for iy in 0..ny {
                        out[iy] = gradient_compute(node, vol.block_y(iy as i32));
                    }
                    let (first, rest) = out.split_at_mut(ny);
                    for col in rest.chunks_exact_mut(ny) {
                        col.copy_from_slice(first);
                    }
                }
                Axis::Z => {
                    for iz in 0..vol.size_z {
                        let v = gradient_compute(node, vol.block_z(iz));
                        let s = vol.index_unchecked(0, 0, iz);
                        out[s..s + (vol.size_x * vol.size_y) as usize].fill(v);
                    }
                }
            },
            Node::Abs(i) => self.map_unary(ctx, i, out, vol, |v| v.abs()),
            Node::Square(i) => self.map_unary(ctx, i, out, vol, square_f),
            Node::Cube(i) => self.map_unary(ctx, i, out, vol, cube_f),
            Node::Sqrt(i) => self.map_unary(ctx, i, out, vol, sqrt_f),
            Node::LeakyRelu(i, f) => self.map_unary(ctx, i, out, vol, |v| if v > 0.0 { v } else { v * f }),
            Node::Reciprocal(i) => self.map_unary(ctx, i, out, vol, |v| 1.0 / v),
            Node::Negate(i) => self.map_unary(ctx, i, out, vol, |v| -v),
            Node::Squeeze(i) => self.map_unary(ctx, i, out, vol, squeeze),
            Node::Log(i) => self.map_unary(ctx, i, out, vol, |v| (v as f64).ln() as f32),
            Node::Sign(i) => self.map_unary(ctx, i, out, vol, signum_f),
            Node::Add(a, b) => self.map_binary(ctx, a, b, out, vol, |l, r| l + r),
            Node::ConstAdd(a, c) => self.map_unary(ctx, a, out, vol, |v| v + c),
            Node::Sub(a, b) => self.map_binary(ctx, a, b, out, vol, |l, r| l + -r),
            Node::ConstSub(c, b) => self.map_unary(ctx, b, out, vol, |v| c - v),
            Node::Mul(a, b) => self.map_binary(ctx, a, b, out, vol, |l, r| l * r),
            Node::ConstMul(a, c) => self.map_unary(ctx, a, out, vol, |v| v * c),
            Node::Div(a, b) => self.map_binary(ctx, a, b, out, vol, |l, r| l / r),
            Node::ConstDiv(c, b) => self.map_unary(ctx, b, out, vol, |v| c / v),
            Node::Min(a, b, _) => self.map_binary(ctx, a, b, out, vol, |l, r| if r < l { r } else { l }),
            Node::Max(a, b, _) => self.map_binary(ctx, a, b, out, vol, |l, r| if r > l { r } else { l }),
            Node::ConstMin(a, c) => self.map_unary(ctx, a, out, vol, |v| if c < v { c } else { v }),
            Node::ConstMax(a, c) => self.map_unary(ctx, a, out, vol, |v| if c > v { c } else { v }),
            Node::PowConstBase(b, e) => self.map_unary(ctx, e, out, vol, |v| b.powf(v as f64) as f32),
            Node::PowConstExponent(b, e) => self.map_unary(ctx, b, out, vol, |v| (v as f64).powf(e) as f32),
            Node::Pow(b, e) => self.map_binary(ctx, b, e, out, vol, |l, r| (l as f64).powf(r as f64) as f32),
            Node::RoundInteger(op, i) => self.map_unary(ctx, i, out, vol, |v| round_to_integer(v, op)),
            Node::Round(op, i, m) => self.map_binary(ctx, i, m, out, vol, |input, multiple| {
                if multiple == 0.0 { input } else { round_to_integer(input / multiple, op) * multiple }
            }),
            Node::Spline { ref prog, ref coords } => {
                let mut bufs: Vec<Option<Vec<f32>>> = (0..coords.len()).map(|_| None).collect();
                for i in 0..out.len() {
                    out[i] = prog.sample(&mut |c: u32| {
                        let c = c as usize;
                        if bufs[c].is_none() {
                            let mut b = ctx.acquire(vol.size());
                            self.sample_volume(ctx, coords[c], &mut b, vol);
                            bufs[c] = Some(b);
                        }
                        bufs[c].as_ref().unwrap()[i]
                    });
                }
                for b in bufs.into_iter().flatten() {
                    ctx.release(b);
                }
            }
            Node::Lerp(a, f, s) => {
                self.sample_volume(ctx, a, out, vol);
                let mut fb = ctx.acquire(vol.size());
                self.sample_volume(ctx, f, &mut fb, vol);
                let mut sb = ctx.acquire(vol.size());
                self.sample_volume(ctx, s, &mut sb, vol);
                for i in 0..out.len() {
                    let alpha = out[i];
                    out[i] = if alpha == 0.0 {
                        fb[i]
                    } else if alpha == 1.0 {
                        sb[i]
                    } else {
                        lerp_f(alpha, fb[i], sb[i])
                    };
                }
                ctx.release(sb);
                ctx.release(fb);
            }
            Node::LerpConstFirst(a, f, s) => {
                self.sample_volume(ctx, a, out, vol);
                let mut sb = ctx.acquire(vol.size());
                self.sample_volume(ctx, s, &mut sb, vol);
                for i in 0..out.len() {
                    let alpha = out[i];
                    out[i] = if alpha == 0.0 {
                        f
                    } else if alpha == 1.0 {
                        sb[i]
                    } else {
                        lerp_f(alpha, f, sb[i])
                    };
                }
                ctx.release(sb);
            }
            Node::LerpConstSecond(a, f, s) => {
                self.sample_volume(ctx, a, out, vol);
                let mut fb = ctx.acquire(vol.size());
                self.sample_volume(ctx, f, &mut fb, vol);
                for i in 0..out.len() {
                    let alpha = out[i];
                    out[i] = if alpha == 0.0 {
                        fb[i]
                    } else if alpha == 1.0 {
                        s
                    } else {
                        lerp_f(alpha, fb[i], s)
                    };
                }
                ctx.release(fb);
            }
            Node::Clamp(i, lo, hi) => self.map_unary(ctx, i, out, vol, |v| clamp_f(v, lo, hi)),
            Node::RangeChoice { input, min, max, in_range, out_range } => {
                self.sample_volume(ctx, in_range, out, vol);
                let mut ib = ctx.acquire(vol.size());
                self.sample_volume(ctx, input, &mut ib, vol);
                let mut ob = ctx.acquire(vol.size());
                self.sample_volume(ctx, out_range, &mut ob, vol);
                for i in 0..out.len() {
                    let v = ib[i];
                    if v < min || v >= max {
                        out[i] = ob[i];
                    }
                }
                ctx.release(ob);
                ctx.release(ib);
            }
            Node::RangeChoiceConst { input, min, max, in_range, out_range } => {
                self.map_unary(ctx, input, out, vol, |v| if v < min || v >= max { out_range } else { in_range })
            }
            Node::IntervalSelect { input, ref thresholds, ref samplers } => {
                self.sample_volume(ctx, input, out, vol);
                let mut bufs = Vec::with_capacity(samplers.len());
                for &s in samplers {
                    let mut b = ctx.acquire(vol.size());
                    self.sample_volume(ctx, s, &mut b, vol);
                    bufs.push(b);
                }
                for i in 0..out.len() {
                    let idx = select_index(thresholds, samplers.len(), out[i]);
                    out[i] = bufs[idx][i];
                }
                for b in bufs {
                    ctx.release(b);
                }
            }
            Node::IntervalSelectSingle { input, threshold, below, above } => {
                self.sample_volume(ctx, input, out, vol);
                let mut bb = ctx.acquire(vol.size());
                self.sample_volume(ctx, below, &mut bb, vol);
                let mut ab = ctx.acquire(vol.size());
                self.sample_volume(ctx, above, &mut ab, vol);
                for i in 0..out.len() {
                    out[i] = if out[i] < threshold { bb[i] } else { ab[i] };
                }
                ctx.release(ab);
                ctx.release(bb);
            }
            Node::Caching { id: cid, input } => {
                if !ctx.caches_enabled() {
                    self.sample_volume(ctx, input, out, vol);
                    return;
                }
                if ctx.tile.is_some() && self.tile_cached(ctx, id, input, out, vol) {
                    return;
                }
                let cell = ctx.cell(cid);
                if cell.volume != Some(*vol) {
                    let old = std::mem::take(&mut cell.buffer);
                    cell.volume = None;
                    ctx.release(old);
                    let mut b = ctx.acquire(vol.size());
                    self.sample_volume(ctx, input, &mut b, vol);
                    let cell = ctx.cell(cid);
                    cell.buffer = b;
                    cell.volume = Some(*vol);
                }
                out.copy_from_slice(&ctx.cell(cid).buffer);
            }
            Node::BlendDensity(i) => self.sample_volume(ctx, i, out, vol),
            Node::Interpolated { input, cxz, cy, inv_xz, inv_y } => {
                if ctx.tile.is_some() && self.tile_interpolated(ctx, id, out, vol) {
                    return;
                }
                if (vol.step_x == cxz || vol.size_x == 1)
                    && (vol.step_y == cy || vol.size_y == 1)
                    && (vol.step_z == cxz || vol.size_z == 1)
                    && mth::floor_mod(vol.min_x, cxz) == 0
                    && mth::floor_mod(vol.min_y, cy) == 0
                    && mth::floor_mod(vol.min_z, cxz) == 0
                {
                    self.sample_volume(ctx, input, out, vol);
                } else if vol.step_x != 1 || vol.step_y != 1 || vol.step_z != 1 {
                    let bv = DensityVolume::unit(
                        vol.size_x * vol.step_x,
                        vol.size_y * vol.step_y,
                        vol.size_z * vol.step_z,
                        vol.min_x,
                        vol.min_y,
                        vol.min_z,
                    );
                    let mut bb = ctx.acquire(bv.size());
                    self.interp_block_step(ctx, input, cxz, cy, inv_xz, inv_y, &mut bb, &bv);
                    for iz in 0..vol.size_z {
                        for ix in 0..vol.size_x {
                            for iy in 0..vol.size_y {
                                out[vol.index_unchecked(ix, iy, iz)] =
                                    bb[bv.index_unchecked(ix * vol.step_x, iy * vol.step_y, iz * vol.step_z)];
                            }
                        }
                    }
                    ctx.release(bb);
                } else {
                    self.interp_block_step(ctx, input, cxz, cy, inv_xz, inv_y, out, vol);
                }
            }
            Node::SliceX(i, c) => {
                if vol.size_x == 1 && vol.min_x == c {
                    self.sample_volume(ctx, i, out, vol);
                    return;
                }
                let iv = DensityVolume::new(1, vol.size_y, vol.size_z, c, vol.min_y, vol.min_z, vol.step_x, vol.step_y, vol.step_z);
                let mut ib = ctx.acquire(iv.size());
                self.sample_volume(ctx, i, &mut ib, &iv);
                let mut idx = 0usize;
                for iz in 0..vol.size_z {
                    for _ix in 0..vol.size_x {
                        for iy in 0..vol.size_y {
                            out[idx] = ib[iv.index_unchecked(0, iy, iz)];
                            idx += 1;
                        }
                    }
                }
                ctx.release(ib);
            }
            Node::SliceY(i, c) => {
                if vol.size_y == 1 && vol.min_y == c {
                    self.sample_volume(ctx, i, out, vol);
                    return;
                }
                let iv = DensityVolume::new(vol.size_x, 1, vol.size_z, vol.min_x, c, vol.min_z, vol.step_x, vol.step_y, vol.step_z);
                let mut ib = ctx.acquire(iv.size());
                self.sample_volume(ctx, i, &mut ib, &iv);
                for iz in 0..vol.size_z {
                    for ix in 0..vol.size_x {
                        let v = ib[iv.index_unchecked(ix, 0, iz)];
                        let s = vol.index_unchecked(ix, 0, iz);
                        out[s..s + vol.size_y as usize].fill(v);
                    }
                }
                ctx.release(ib);
            }
            Node::SliceZ(i, c) => {
                if vol.size_z == 1 && vol.min_z == c {
                    self.sample_volume(ctx, i, out, vol);
                    return;
                }
                let iv = DensityVolume::new(vol.size_x, vol.size_y, 1, vol.min_x, vol.min_y, c, vol.step_x, vol.step_y, vol.step_z);
                let mut ib = ctx.acquire(iv.size());
                self.sample_volume(ctx, i, &mut ib, &iv);
                let mut idx = 0usize;
                for _iz in 0..vol.size_z {
                    for ix in 0..vol.size_x {
                        for iy in 0..vol.size_y {
                            out[idx] = ib[iv.index_unchecked(ix, iy, 0)];
                            idx += 1;
                        }
                    }
                }
                ctx.release(ib);
            }
            Node::SliceXz(i, cx, cz) => {
                if vol.size_x == 1 && vol.size_z == 1 && vol.min_x == cx && vol.min_z == cz {
                    self.sample_volume(ctx, i, out, vol);
                    return;
                }
                let iv = DensityVolume::new(1, vol.size_y, 1, cx, vol.min_y, cz, vol.step_x, vol.step_y, vol.step_z);
                let mut ib = ctx.acquire(iv.size());
                self.sample_volume(ctx, i, &mut ib, &iv);
                // the single column is copied into every column (vanilla writes row by row)
                for col in out.chunks_exact_mut(vol.size_y as usize) {
                    col.copy_from_slice(&ib);
                }
                ctx.release(ib);
            }
            Node::FindTopSurface { density, upper, lower, cell_height } => {
                debug_assert_eq!(vol.size_y, 1, "FindTopSurface volume must have sizeY=1");
                self.sample_volume(ctx, upper, out, vol);
                let mut idx = 0usize;
                for iz in 0..vol.size_z {
                    let bz = vol.block_z(iz);
                    for ix in 0..vol.size_x {
                        let bx = vol.block_x(ix);
                        let ub = out[idx];
                        out[idx] = self.find_surface(ctx, density, lower, cell_height, bx, bz, ub) as f32;
                        idx += 1;
                    }
                }
            }
            Node::ContextBound(key, fallback) => match (key, &ctx.beardifier) {
                (ContextKey::Beardifier, Some(b)) => b.sample_volume(out, vol),
                _ => out.fill(fallback),
            },
        }
    }

    fn naive_volume(&self, ctx: &mut SamplerContext, id: NodeId, out: &mut [f32], vol: &DensityVolume) {
        let mut idx = 0usize;
        for iz in 0..vol.size_z {
            let bz = vol.block_z(iz);
            for ix in 0..vol.size_x {
                let bx = vol.block_x(ix);
                for iy in 0..vol.size_y {
                    out[idx] = self.sample_value(ctx, id, bx, vol.block_y(iy), bz);
                    idx += 1;
                }
            }
        }
    }

    #[inline]
    fn map_unary(&self, ctx: &mut SamplerContext, i: NodeId, out: &mut [f32], vol: &DensityVolume, f: impl Fn(f32) -> f32) {
        self.sample_volume(ctx, i, out, vol);
        for v in out.iter_mut() {
            *v = f(*v);
        }
    }

    #[inline]
    fn map_binary(
        &self,
        ctx: &mut SamplerContext,
        a: NodeId,
        b: NodeId,
        out: &mut [f32],
        vol: &DensityVolume,
        f: impl Fn(f32, f32) -> f32,
    ) {
        self.sample_volume(ctx, a, out, vol);
        let mut rb = ctx.acquire(vol.size());
        self.sample_volume(ctx, b, &mut rb, vol);
        for (o, r) in out.iter_mut().zip(rb.iter()) {
            *o = f(*o, *r);
        }
        ctx.release(rb);
    }

    /// vanilla: `InterpolatedFunction.Sampler.sampleWithBlockStep`.
    #[allow(clippy::too_many_arguments)]
    fn interp_block_step(
        &self,
        ctx: &mut SamplerContext,
        input: NodeId,
        cxz: i32,
        cy: i32,
        inv_xz: f32,
        inv_y: f32,
        out: &mut [f32],
        vol: &DensityVolume,
    ) {
        let min_cx = mth::floor_div(vol.min_x, cxz);
        let min_cy = mth::floor_div(vol.min_y, cy);
        let min_cz = mth::floor_div(vol.min_z, cxz);
        let max_cx = mth::floor_div(vol.max_block_x(), cxz);
        let max_cy = mth::floor_div(vol.max_block_y(), cy);
        let max_cz = mth::floor_div(vol.max_block_z(), cxz);
        let count_x = max_cx - min_cx + 1;
        let count_y = max_cy - min_cy + 1;
        let count_z = max_cz - min_cz + 1;
        let cv = DensityVolume::new(
            if mth::floor_mod(vol.max_block_x(), cxz) == 0 { count_x } else { count_x + 1 },
            if mth::floor_mod(vol.max_block_y(), cy) == 0 { count_y } else { count_y + 1 },
            if mth::floor_mod(vol.max_block_z(), cxz) == 0 { count_z } else { count_z + 1 },
            min_cx * cxz,
            min_cy * cy,
            min_cz * cxz,
            cxz,
            cy,
            cxz,
        );
        let mut cb = ctx.acquire(cv.size());
        self.sample_volume(ctx, input, &mut cb, &cv);
        for cz in 0..count_z {
            let nz = (cz + 1).min(cv.size_z - 1);
            for cx in 0..count_x {
                let nx = (cx + 1).min(cv.size_x - 1);
                let mut v000 = cb[cv.index_unchecked(cx, 0, cz)];
                let mut v100 = cb[cv.index_unchecked(nx, 0, cz)];
                let mut v001 = cb[cv.index_unchecked(cx, 0, nz)];
                let mut v101 = cb[cv.index_unchecked(nx, 0, nz)];
                for cyi in 0..count_y {
                    let ny = (cyi + 1).min(cv.size_y - 1);
                    let v010 = cb[cv.index_unchecked(cx, ny, cz)];
                    let v110 = cb[cv.index_unchecked(nx, ny, cz)];
                    let v011 = cb[cv.index_unchecked(cx, ny, nz)];
                    let v111 = cb[cv.index_unchecked(nx, ny, nz)];
                    Self::fill_cell(out, vol, &cv, cxz, cy, inv_xz, inv_y, cx, cyi, cz, [v000, v100, v010, v110, v001, v101, v011, v111]);
                    v000 = v010;
                    v100 = v110;
                    v001 = v011;
                    v101 = v111;
                }
            }
        }
        ctx.release(cb);
    }

    /// vanilla: `InterpolatedFunction.Sampler.fillCell`.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn fill_cell(
        out: &mut [f32],
        ov: &DensityVolume,
        cv: &DensityVolume,
        cxz: i32,
        cy: i32,
        inv_xz: f32,
        inv_y: f32,
        cell_x: i32,
        cell_y: i32,
        cell_z: i32,
        v: [f32; 8],
    ) {
        let [v000, v100, v010, v110, v001, v101, v011, v111] = v;
        let cox = cv.block_x(cell_x) - ov.min_x;
        let coy = cv.block_y(cell_y) - ov.min_y;
        let coz = cv.block_z(cell_z) - ov.min_z;
        let x0 = 0.max(-cox);
        let y0 = 0.max(-coy);
        let z0 = 0.max(-coz);
        let x1 = cxz.min(ov.size_x - cox) - 1;
        let y1 = cy.min(ov.size_y - coy) - 1;
        let z1 = cxz.min(ov.size_z - coz) - 1;
        let mut z = z0;
        while z <= z1 {
            let oz = coz + z;
            let az = z as f32 * inv_xz;
            let v00 = lerp_f(az, v000, v001);
            let v01 = lerp_f(az, v010, v011);
            let v10 = lerp_f(az, v100, v101);
            let v11 = lerp_f(az, v110, v111);
            let mut x = x0;
            while x <= x1 {
                let ox = cox + x;
                let ax = x as f32 * inv_xz;
                let v0 = lerp_f(ax, v00, v10);
                let v1 = lerp_f(ax, v01, v11);
                let step = (v1 - v0) * inv_y;
                let mut value = v0 + step * y0 as f32;
                let mut idx = ov.index_unchecked(ox, coy + y0, oz);
                let mut y = y0;
                while y <= y1 {
                    out[idx] = value;
                    idx += 1;
                    value += step;
                    y += 1;
                }
                x += 1;
            }
            z += 1;
        }
    }
}

/// Rows per slab of a tiled evaluation (a multiple of every supported interpolation cell height).
const SLAB_ROWS: i32 = 16;

/// State of a tiled volume evaluation (`Program::sample_volume_tiled`), installed in the
/// sampling context while slabs are evaluated.
pub(crate) struct TileState {
    /// `Interpolated` nodes of the full-resolution part: node, coarse volume, coarse buffer.
    interp: Vec<(NodeId, DensityVolume, Vec<f32>)>,
    /// `Caching` nodes of the full-resolution part.
    caches: Vec<FineCache>,
    full: DensityVolume,
}

struct FineCache {
    node: NodeId,
    cell: u32,
    /// The cell already held the full volume before the evaluation (a cache hit everywhere).
    hit: bool,
    /// The full buffer assembled slab by slab (installed in the cell at the end, like vanilla).
    full: Vec<f32>,
    /// This slab's values (`stash_y` = slab `min_y`, `i32::MIN` = none).
    stash: Vec<f32>,
    stash_y: i32,
}

/// Visit order of `sample_volume` for the node kinds a tiled evaluation supports.
enum Visit {
    Interpolated(NodeId),
    Caching(NodeId),
}

impl Program {
    /// `sample_volume` over a unit-step volume, evaluated in slabs of `SLAB_ROWS` rows so the
    /// full-resolution part of the graph stays in cache. Results and cache-cell states are
    /// identical to `sample_volume`: inputs of `Interpolated` nodes are sampled over the same
    /// coarse volumes in the same order before the slabs; every full-resolution node is
    /// element-wise (a value depends only on its position and its inputs at that position), so
    /// slabs compute the same values; slabs follow the interpolation cell grid, so each cell
    /// interpolates with the same operations; `Caching` cells end with the full volume and buffer.
    /// Graphs outside the supported subset fall back to `sample_volume`.
    pub fn sample_volume_tiled(&self, ctx: &mut SamplerContext, root: NodeId, out: &mut [f32], vol: &DensityVolume) {
        if !self.tiling_applies(ctx, root, vol) {
            return self.sample_volume(ctx, root, out, vol);
        }
        // 1. coarse inputs, in sample_volume's visit order (repeats re-sampled like vanilla)
        let mut visits = Vec::new();
        let mut seen_cache = Vec::new();
        self.tile_walk(ctx, vol, root, &mut visits, &mut seen_cache);
        let mut state = TileState { interp: Vec::new(), caches: Vec::new(), full: *vol };
        for v in visits {
            match v {
                Visit::Interpolated(id) => {
                    let Node::Interpolated { input, cxz, cy, .. } = self.nodes[id as usize] else { unreachable!() };
                    let cv = coarse_volume(vol, cxz, cy);
                    let mut cb = ctx.acquire(cv.size());
                    self.sample_volume(ctx, input, &mut cb, &cv);
                    if let Some(e) = state.interp.iter_mut().find(|e| e.0 == id) {
                        let old = std::mem::replace(&mut e.2, cb);
                        ctx.release(old);
                    } else {
                        state.interp.push((id, cv, cb));
                    }
                }
                Visit::Caching(id) => {
                    let Node::Caching { id: cell, .. } = self.nodes[id as usize] else { unreachable!() };
                    let hit = ctx.cell(cell).volume == Some(*vol);
                    let full = if hit { Vec::new() } else { ctx.acquire(vol.size()) };
                    state.caches.push(FineCache { node: id, cell, hit, full, stash: Vec::new(), stash_y: i32::MIN });
                }
            }
        }
        // 2. slabs
        ctx.tile = Some(Box::new(state));
        let ny = vol.size_y;
        let mut y0 = 0;
        while y0 < ny {
            let h = SLAB_ROWS.min(ny - y0);
            let sv = DensityVolume::unit(vol.size_x, h, vol.size_z, vol.min_x, vol.min_y + y0, vol.min_z);
            let mut sb = ctx.acquire(sv.size());
            self.sample_volume(ctx, root, &mut sb, &sv);
            copy_slab(&sb, &sv, out, vol, y0);
            ctx.release(sb);
            y0 += h;
        }
        // 3. install the cache cells as vanilla leaves them, release scratch
        let state = ctx.tile.take().expect("tile state");
        let TileState { interp, caches, .. } = *state;
        for (_, _, b) in interp {
            ctx.release(b);
        }
        for fc in caches {
            ctx.release(fc.stash);
            if fc.hit {
                continue;
            }
            let cell = ctx.cell(fc.cell);
            let old = std::mem::replace(&mut cell.buffer, fc.full);
            cell.volume = Some(*vol);
            ctx.release(old);
        }
    }

    /// Whether `sample_volume_tiled(root, vol)` takes the tiled path (tests).
    #[doc(hidden)]
    pub fn tiling_applies_for(&self, ctx: &SamplerContext, root: NodeId, vol: &DensityVolume) -> bool {
        self.tiling_applies(ctx, root, vol)
    }

    /// Whether `root` over `vol` can be tiled (see `sample_volume_tiled`).
    fn tiling_applies(&self, ctx: &SamplerContext, root: NodeId, vol: &DensityVolume) -> bool {
        if !ctx.caches_enabled() || ctx.tile.is_some() || vol.step_x != 1 || vol.step_y != 1 || vol.step_z != 1 || vol.size_y <= SLAB_ROWS {
            return false;
        }
        let mut fine = Vec::new();
        let mut coarse_roots = Vec::new();
        if !self.fine_supported(root, vol, &mut fine, &mut coarse_roots) {
            return false;
        }
        // full-resolution cache cells must not be touched by any coarse sub-graph
        let fine_cells: Vec<NodeId> = fine.iter().copied().filter(|&n| matches!(self.nodes[n as usize], Node::Caching { .. })).collect();
        if fine_cells.is_empty() {
            return true;
        }
        let mut stack = coarse_roots;
        let mut seen = vec![false; self.nodes.len()];
        while let Some(n) = stack.pop() {
            if std::mem::replace(&mut seen[n as usize], true) {
                continue;
            }
            if let Node::Caching { id, .. } = self.nodes[n as usize]
                && fine_cells.iter().any(|&f| matches!(self.nodes[f as usize], Node::Caching { id: c, .. } if c == id))
            {
                return false;
            }
            stack.extend(children(&self.nodes[n as usize]));
        }
        true
    }

    /// Full-resolution part check: element-wise node kinds; `Interpolated` leaves on the cell grid;
    /// `Slice*` inputs must be plain (no cache cells, no interpolation). Collects the fine nodes
    /// and the inputs of the `Interpolated` leaves.
    fn fine_supported(&self, id: NodeId, vol: &DensityVolume, fine: &mut Vec<NodeId>, coarse: &mut Vec<NodeId>) -> bool {
        if fine.contains(&id) {
            return true;
        }
        fine.push(id);
        let node = &self.nodes[id as usize];
        match *node {
            Node::Interpolated { input, cxz, cy, .. } => {
                if cxz <= 0 || cy <= 0 || SLAB_ROWS % cy != 0 || mth::floor_mod(vol.min_y, cy) != 0 || vol.size_x == 1 || vol.size_z == 1 {
                    return false;
                }
                // must take the `interp_block_step` branch of `sample_volume` for the full volume
                if mth::floor_mod(vol.min_x, cxz) == 0 && mth::floor_mod(vol.min_z, cxz) == 0 && cxz == 1 && cy == 1 {
                    return false;
                }
                coarse.push(input);
                true
            }
            Node::SliceX(i, _) | Node::SliceY(i, _) | Node::SliceZ(i, _) | Node::SliceXz(i, _, _) => self.plain_subgraph(i),
            Node::Spline { .. } | Node::FindTopSurface { .. } | Node::EndIslands { .. } => false,
            _ => children(node).into_iter().all(|c| self.fine_supported(c, vol, fine, coarse)),
        }
    }

    /// No cache cells, interpolation, splines or surface searches below `id`.
    fn plain_subgraph(&self, id: NodeId) -> bool {
        match self.nodes[id as usize] {
            Node::Caching { .. }
            | Node::Interpolated { .. }
            | Node::Spline { .. }
            | Node::FindTopSurface { .. }
            | Node::EndIslands { .. } => false,
            ref n => children(n).into_iter().all(|c| self.plain_subgraph(c)),
        }
    }

    /// The `Interpolated` / `Caching` visits of `sample_volume(root)` in its evaluation order (a
    /// `Caching` node's input is evaluated on its first visit only: later visits are cache hits).
    fn tile_walk(&self, ctx: &SamplerContext, vol: &DensityVolume, id: NodeId, out: &mut Vec<Visit>, seen_cache: &mut Vec<NodeId>) {
        let node = &self.nodes[id as usize];
        match *node {
            Node::Interpolated { .. } => out.push(Visit::Interpolated(id)),
            Node::Caching { id: cell, input } => {
                if !seen_cache.contains(&id) {
                    seen_cache.push(id);
                    out.push(Visit::Caching(id));
                    // a cell already holding this volume is a hit: its input is not evaluated
                    if ctx.cell_volume(cell) != Some(*vol) {
                        self.tile_walk(ctx, vol, input, out, seen_cache);
                    }
                }
            }
            Node::SliceX(..) | Node::SliceY(..) | Node::SliceZ(..) | Node::SliceXz(..) => {}
            _ => {
                for c in volume_order(node) {
                    self.tile_walk(ctx, vol, c, out, seen_cache);
                }
            }
        }
    }

    /// Slab of an `Interpolated` leaf from its precomputed coarse buffer (vanilla
    /// `sampleWithBlockStep` restricted to the cells of the slab).
    fn tile_interpolated(&self, ctx: &mut SamplerContext, id: NodeId, out: &mut [f32], vol: &DensityVolume) -> bool {
        let Node::Interpolated { cxz, cy, inv_xz, inv_y, .. } = self.nodes[id as usize] else { return false };
        let Some(t) = ctx.tile.as_deref() else { return false };
        let Some((_, cv, cb)) = t.interp.iter().find(|e| e.0 == id) else { return false };
        let full = t.full;
        let count_x = mth::floor_div(full.max_block_x(), cxz) - mth::floor_div(full.min_x, cxz) + 1;
        let count_z = mth::floor_div(full.max_block_z(), cxz) - mth::floor_div(full.min_z, cxz) + 1;
        let cy0 = (vol.min_y - cv.min_y) / cy;
        let cy1 = cy0 + (vol.size_y + cy - 1) / cy;
        for cz in 0..count_z {
            let nz = (cz + 1).min(cv.size_z - 1);
            for cx in 0..count_x {
                let nx = (cx + 1).min(cv.size_x - 1);
                for cyi in cy0..cy1 {
                    let ny = (cyi + 1).min(cv.size_y - 1);
                    let v = [
                        cb[cv.index_unchecked(cx, cyi, cz)],
                        cb[cv.index_unchecked(nx, cyi, cz)],
                        cb[cv.index_unchecked(cx, ny, cz)],
                        cb[cv.index_unchecked(nx, ny, cz)],
                        cb[cv.index_unchecked(cx, cyi, nz)],
                        cb[cv.index_unchecked(nx, cyi, nz)],
                        cb[cv.index_unchecked(cx, ny, nz)],
                        cb[cv.index_unchecked(nx, ny, nz)],
                    ];
                    Self::fill_cell(out, vol, cv, cxz, cy, inv_xz, inv_y, cx, cyi, cz, v);
                }
            }
        }
        true
    }

    /// Slab of a full-resolution `Caching` node: computed once per slab and copied into the
    /// cell's full buffer, or read from the cell when it already held the full volume.
    fn tile_cached(&self, ctx: &mut SamplerContext, id: NodeId, input: NodeId, out: &mut [f32], vol: &DensityVolume) -> bool {
        let Some(t) = ctx.tile.as_deref_mut() else { return false };
        let full = t.full;
        let Some(k) = t.caches.iter().position(|c| c.node == id) else { return false };
        let fc = &mut t.caches[k];
        if fc.stash_y == vol.min_y {
            out.copy_from_slice(&fc.stash);
            return true;
        }
        let y0 = vol.min_y - full.min_y;
        if fc.hit {
            let cell = fc.cell;
            let buf = std::mem::take(&mut ctx.cell(cell).buffer);
            copy_from_full(&buf, &full, out, vol, y0);
            ctx.cell(cell).buffer = buf;
        } else {
            self.sample_volume(ctx, input, out, vol);
            let t = ctx.tile.as_deref_mut().expect("tile state");
            copy_slab(out, vol, &mut t.caches[k].full, &full, y0);
        }
        let t = ctx.tile.as_deref_mut().expect("tile state");
        let fc = &mut t.caches[k];
        fc.stash.clear();
        fc.stash.extend_from_slice(out);
        fc.stash_y = vol.min_y;
        true
    }
}

/// The coarse volume `sampleWithBlockStep` samples for `vol` (vanilla's cell grid sizes).
fn coarse_volume(vol: &DensityVolume, cxz: i32, cy: i32) -> DensityVolume {
    let min_cx = mth::floor_div(vol.min_x, cxz);
    let min_cy = mth::floor_div(vol.min_y, cy);
    let min_cz = mth::floor_div(vol.min_z, cxz);
    let count_x = mth::floor_div(vol.max_block_x(), cxz) - min_cx + 1;
    let count_y = mth::floor_div(vol.max_block_y(), cy) - min_cy + 1;
    let count_z = mth::floor_div(vol.max_block_z(), cxz) - min_cz + 1;
    DensityVolume::new(
        if mth::floor_mod(vol.max_block_x(), cxz) == 0 { count_x } else { count_x + 1 },
        if mth::floor_mod(vol.max_block_y(), cy) == 0 { count_y } else { count_y + 1 },
        if mth::floor_mod(vol.max_block_z(), cxz) == 0 { count_z } else { count_z + 1 },
        min_cx * cxz,
        min_cy * cy,
        min_cz * cxz,
        cxz,
        cy,
        cxz,
    )
}

/// Copy a slab (rows `y0..y0 + sv.size_y` of `full`) into the full-volume buffer.
fn copy_slab(sb: &[f32], sv: &DensityVolume, out: &mut [f32], full: &DensityVolume, y0: i32) {
    let (h, n) = (sv.size_y as usize, full.size_y as usize);
    for (c, col) in sb.chunks_exact(h).enumerate() {
        let s = c * n + y0 as usize;
        out[s..s + h].copy_from_slice(col);
    }
}

/// Copy rows `y0..y0 + sv.size_y` of a full-volume buffer into a slab buffer.
fn copy_from_full(fb: &[f32], full: &DensityVolume, out: &mut [f32], sv: &DensityVolume, y0: i32) {
    let (h, n) = (sv.size_y as usize, full.size_y as usize);
    for (c, col) in out.chunks_exact_mut(h).enumerate() {
        let s = c * n + y0 as usize;
        col.copy_from_slice(&fb[s..s + h]);
    }
}

/// Inputs of a node (any order).
fn children(n: &Node) -> Vec<NodeId> {
    volume_order(n)
}

/// Inputs in the order `sample_volume` evaluates them.
fn volume_order(n: &Node) -> Vec<NodeId> {
    match *n {
        Node::NoiseXz { sx, sz, .. } => vec![sx, sz],
        Node::NoiseXyz { sx, sy, sz, .. } => vec![sx, sy, sz],
        Node::Abs(i)
        | Node::Square(i)
        | Node::Cube(i)
        | Node::Sqrt(i)
        | Node::LeakyRelu(i, _)
        | Node::Reciprocal(i)
        | Node::Negate(i)
        | Node::Squeeze(i)
        | Node::Log(i)
        | Node::Sign(i)
        | Node::ConstAdd(i, _)
        | Node::ConstSub(_, i)
        | Node::ConstMul(i, _)
        | Node::ConstDiv(_, i)
        | Node::ConstMin(i, _)
        | Node::ConstMax(i, _)
        | Node::PowConstBase(_, i)
        | Node::PowConstExponent(i, _)
        | Node::RoundInteger(_, i)
        | Node::Clamp(i, _, _)
        | Node::RangeChoiceConst { input: i, .. }
        | Node::Caching { input: i, .. }
        | Node::BlendDensity(i)
        | Node::Interpolated { input: i, .. }
        | Node::SliceX(i, _)
        | Node::SliceY(i, _)
        | Node::SliceZ(i, _)
        | Node::SliceXz(i, _, _) => vec![i],
        Node::Add(a, b)
        | Node::Sub(a, b)
        | Node::Mul(a, b)
        | Node::Div(a, b)
        | Node::Min(a, b, _)
        | Node::Max(a, b, _)
        | Node::Pow(a, b)
        | Node::Round(_, a, b)
        | Node::LerpConstFirst(a, _, b)
        | Node::LerpConstSecond(a, b, _) => vec![a, b],
        Node::Lerp(a, f, s) => vec![a, f, s],
        Node::RangeChoice { input, in_range, out_range, .. } => vec![in_range, input, out_range],
        Node::IntervalSelect { input, ref samplers, .. } => {
            let mut v = vec![input];
            v.extend_from_slice(samplers);
            v
        }
        Node::IntervalSelectSingle { input, below, above, .. } => vec![input, below, above],
        Node::Spline { ref coords, .. } => coords.clone(),
        Node::FindTopSurface { density, upper, .. } => vec![upper, density],
        Node::Constant(_)
        | Node::Noise { .. }
        | Node::ShiftB { .. }
        | Node::EndIslands { .. }
        | Node::DistanceToPoint { .. }
        | Node::GradientClamped { .. }
        | Node::GradientRepeat { .. }
        | Node::GradientMirrored { .. }
        | Node::ContextBound(..) => Vec::new(),
    }
}

#[inline(always)]
fn select_index(thresholds: &[f32], n: usize, v: f32) -> usize {
    for (i, t) in thresholds.iter().enumerate() {
        if v < *t {
            return i;
        }
    }
    n - 1
}
