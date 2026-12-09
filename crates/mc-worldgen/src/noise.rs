//! Vanilla 26.3 float noise: `GradientNoise`, `PerlinNoise`, `SmearedPerlinNoise`,
//! `SimplexNoise`, `NoiseStack`, `NormalNoise` and `LegacyFbmInitializer`.
//!
//! Both sampling paths are ported verbatim: point sampling (`get`) and volume sampling
//! (`add_to_volume`). They are *not* always bit-identical in vanilla (e.g. frequency scaling is
//! associated differently), so callers must use the same path vanilla uses.

use crate::interval::{IResult, Interval};
use crate::mth::{self, floor, lerp3_f, smoothstep_f};
use crate::random::{LegacyRandom, RandomSource};
use crate::volume::DensityVolume;

/// vanilla: `GradientNoise.GRADIENT`.
const GRADIENT: [[i32; 3]; 16] = [
    [1, 1, 0],
    [-1, 1, 0],
    [1, -1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, 1],
    [1, 0, -1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, 1],
    [0, 1, -1],
    [0, -1, -1],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 1, 0],
    [0, -1, -1],
];

#[inline(always)]
fn grad_dot_f(hash: i32, x: f32, y: f32, z: f32) -> f32 {
    let g = GRADIENT[(hash & 15) as usize];
    g[0] as f32 * x + g[1] as f32 * y + g[2] as f32 * z
}

#[inline(always)]
fn grad_dot_xz(g: [i32; 3], x: f32, z: f32) -> f32 {
    g[0] as f32 * x + g[2] as f32 * z
}

/// `Math.nextDown(1.6777216E7)`.
const HALF_ROUND_OFF: f64 = 16777215.999999998;

/// vanilla: `GradientNoise.wrap`.
#[inline(always)]
fn wrap(x: f64) -> f64 {
    if (-HALF_ROUND_OFF..HALF_ROUND_OFF).contains(&x) { x } else { x - (x / 3.3554432E7 + 0.5).floor() * 3.3554432E7 }
}

/// vanilla: `GradientNoise` state (permutation table and offsets).
#[derive(Clone, Debug)]
pub struct GradientBase {
    perms: [u8; 256],
    pub offset_x: f64,
    pub offset_y: f64,
    pub offset_z: f64,
}

impl GradientBase {
    fn new(random: &mut RandomSource, offset_scale: f64) -> Self {
        let offset_x = random.next_double() * offset_scale;
        let offset_y = random.next_double() * offset_scale;
        let offset_z = random.next_double() * offset_scale;
        let mut perms = [0u8; 256];
        for (i, p) in perms.iter_mut().enumerate() {
            *p = i as u8;
        }
        for i in 0..256 {
            let offset = random.next_int_bound(256 - i as i32) as usize;
            perms.swap(i, offset + i);
        }
        GradientBase { perms, offset_x, offset_y, offset_z }
    }
    #[inline(always)]
    fn permute(&self, x: i32) -> i32 {
        self.perms[(x & 255) as usize] as i32
    }
    #[inline(always)]
    fn permute_to_grad(&self, x: i32) -> [i32; 3] {
        GRADIENT[(self.permute(x) & 15) as usize]
    }
    pub fn perm(&self, i: usize) -> u8 {
        self.perms[i]
    }
}

/// Per-row terms of a volume column: lattice cell `fy`, the fraction used by the gradients `r`
/// and the smoothstepped fraction `a`, plus runs of consecutive rows sharing `fy`.
#[derive(Default)]
struct Rows {
    fy: Vec<i32>,
    r: Vec<f32>,
    a: Vec<f32>,
    run_start: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Run {
    fy: i32,
    start: usize,
    end: usize,
}

thread_local! {
    static ROWS: std::cell::RefCell<Rows> = std::cell::RefCell::new(Rows::default());
}

impl Rows {
    /// Run `f` with this thread's (cleared) row scratch.
    #[inline(always)]
    fn with<R>(f: impl FnOnce(&mut Rows) -> R) -> R {
        ROWS.with(|r| {
            let mut r = r.borrow_mut();
            r.fy.clear();
            r.r.clear();
            r.a.clear();
            r.run_start.clear();
            f(&mut r)
        })
    }
    #[inline(always)]
    fn push(&mut self, fy: i32, r: f32, a: f32) {
        if self.fy.last() != Some(&fy) {
            self.run_start.push(self.fy.len() as u32);
        }
        self.fy.push(fy);
        self.r.push(r);
        self.a.push(a);
    }
    #[inline(always)]
    fn finish(&mut self) {
        self.run_start.push(self.fy.len() as u32);
    }
    #[inline(always)]
    fn runs(&self) -> impl Iterator<Item = Run> + '_ {
        self.run_start.windows(2).map(move |w| {
            let start = w[0] as usize;
            Run { fy: self.fy[start], start, end: w[1] as usize }
        })
    }
}

/// The xz part and the y gradient component of the 8 lattice corners of a cell (corner order
/// 000, 100, 010, 110, 001, 101, 011, 111).
struct Corners {
    dxz: [f32; 8],
    gy: [f32; 8],
}

impl Corners {
    #[inline(always)]
    fn new(g: &[[i32; 3]; 8], dxz: &[f32; 8]) -> Self {
        let mut gy = [0f32; 8];
        for k in 0..8 {
            gy[k] = g[k][1] as f32;
        }
        Corners { dxz: *dxz, gy }
    }
}

/// `col[i] += amplitude * lerp3(ax, a[i], az, corners at fraction r[i])` for one run of rows —
/// the per-point expression of vanilla's volume loop, written branch-free so it vectorizes
/// (element-wise IEEE operations: identical results per lane).
#[inline(always)]
fn accumulate_run(col: &mut [f32], r: &[f32], a: &[f32], ax: f32, az: f32, c: &Corners, amplitude: f32) {
    let n = col.len();
    let (r, a) = (&r[..n], &a[..n]);
    let (d, g) = (&c.dxz, &c.gy);
    for i in 0..n {
        let ry = r[i];
        let ry1 = ry - 1.0;
        let v = lerp3_f(
            ax,
            a[i],
            az,
            d[0] + g[0] * ry,
            d[1] + g[1] * ry,
            d[2] + g[2] * ry1,
            d[3] + g[3] * ry1,
            d[4] + g[4] * ry,
            d[5] + g[5] * ry,
            d[6] + g[6] * ry1,
            d[7] + g[7] * ry1,
        );
        col[i] += amplitude * v;
    }
}

/// vanilla: `PerlinNoise` (formerly `ImprovedNoise`), float precision.
#[derive(Clone, Debug)]
pub struct PerlinNoise {
    pub base: GradientBase,
}

impl PerlinNoise {
    pub fn new(random: &mut RandomSource) -> Self {
        PerlinNoise { base: GradientBase::new(random, 256.0) }
    }

    #[inline]
    pub fn get2(&self, x: f64, y: f64) -> f32 {
        self.get(wrap(x), 0.0, wrap(y))
    }

    #[inline]
    pub fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let x = wrap(x) + self.base.offset_x;
        let y = wrap(y) + self.base.offset_y;
        let z = wrap(z) + self.base.offset_z;
        let fx = floor(x);
        let fy = floor(y);
        let fz = floor(z);
        let rx = (x - fx as f64) as f32;
        let ry = (y - fy as f64) as f32;
        let rz = (z - fz as f64) as f32;
        self.sample_and_lerp(fx, fy, fz, rx, ry, rz, ry)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn sample_and_lerp(&self, x: i32, y: i32, z: i32, rx: f32, ry: f32, rz: f32, ory: f32) -> f32 {
        let b = &self.base;
        let x0 = b.permute(x);
        let x1 = b.permute(x.wrapping_add(1));
        let xy00 = b.permute(x0.wrapping_add(y));
        let xy01 = b.permute(x0.wrapping_add(y).wrapping_add(1));
        let xy10 = b.permute(x1.wrapping_add(y));
        let xy11 = b.permute(x1.wrapping_add(y).wrapping_add(1));
        let d000 = grad_dot_f(b.permute(xy00.wrapping_add(z)), rx, ry, rz);
        let d100 = grad_dot_f(b.permute(xy10.wrapping_add(z)), rx - 1.0, ry, rz);
        let d010 = grad_dot_f(b.permute(xy01.wrapping_add(z)), rx, ry - 1.0, rz);
        let d110 = grad_dot_f(b.permute(xy11.wrapping_add(z)), rx - 1.0, ry - 1.0, rz);
        let d001 = grad_dot_f(b.permute(xy00.wrapping_add(z).wrapping_add(1)), rx, ry, rz - 1.0);
        let d101 = grad_dot_f(b.permute(xy10.wrapping_add(z).wrapping_add(1)), rx - 1.0, ry, rz - 1.0);
        let d011 = grad_dot_f(b.permute(xy01.wrapping_add(z).wrapping_add(1)), rx, ry - 1.0, rz - 1.0);
        let d111 = grad_dot_f(b.permute(xy11.wrapping_add(z).wrapping_add(1)), rx - 1.0, ry - 1.0, rz - 1.0);
        let xa = smoothstep_f(rx);
        let ya = smoothstep_f(ory);
        let za = smoothstep_f(rz);
        lerp3_f(xa, ya, za, d000, d100, d010, d110, d001, d101, d011, d111)
    }

    /// vanilla: `PerlinNoise.addToVolume`. The y terms (`floor`, fraction, smoothstep) depend only
    /// on the row, so they are computed once per call; corners are set up once per run of rows in
    /// the same lattice cell (vanilla recomputes them whenever the cell changes, same values), and
    /// the per-row arithmetic is unchanged (same operations in the same order per point).
    pub fn add_to_volume(&self, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        Rows::with(|rows| self.add_to_volume_rows(rows, buf, vol, xz_scale, y_scale, amplitude))
    }

    #[inline(always)]
    fn add_to_volume_rows(&self, rows: &mut Rows, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        let ny = vol.size_y as usize;
        let b = &self.base;
        for iy in 0..ny {
            let y = wrap(vol.block_y(iy as i32) as f64 * y_scale) + b.offset_y;
            let fy = floor(y);
            let ry = (y - fy as f64) as f32;
            rows.push(fy, ry, smoothstep_f(ry));
        }
        rows.finish();
        let mut g = [[0i32; 3]; 8];
        let mut dxz = [0f32; 8];
        let mut index = 0usize;
        for iz in 0..vol.size_z {
            let z = wrap(vol.block_z(iz) as f64 * xz_scale) + b.offset_z;
            let fz = floor(z);
            let rz = (z - fz as f64) as f32;
            let az = smoothstep_f(rz);
            for ix in 0..vol.size_x {
                let x = wrap(vol.block_x(ix) as f64 * xz_scale) + b.offset_x;
                let fx = floor(x);
                let rx = (x - fx as f64) as f32;
                let x0 = b.permute(fx);
                let x1 = b.permute(fx.wrapping_add(1));
                let ax = smoothstep_f(rx);
                let col = &mut buf[index..index + ny];
                for run in rows.runs() {
                    Self::corner_setup(b, x0, x1, run.fy, fz, rx, rz, &mut g, &mut dxz);
                    let c = Corners::new(&g, &dxz);
                    let (s, e) = (run.start, run.end);
                    accumulate_run(&mut col[s..e], &rows.r[s..e], &rows.a[s..e], ax, az, &c, amplitude);
                }
                index += ny;
            }
        }
    }

    /// Reference form of `add_to_volume` (vanilla's loop structure), kept for the equivalence test.
    #[cfg(test)]
    fn add_to_volume_scalar(&self, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        let b = &self.base;
        let mut g = [[0i32; 3]; 8];
        let mut dxz = [0f32; 8];
        let mut index = 0usize;
        for iz in 0..vol.size_z {
            let z = wrap(vol.block_z(iz) as f64 * xz_scale) + b.offset_z;
            let fz = floor(z);
            let rz = (z - fz as f64) as f32;
            let az = smoothstep_f(rz);
            for ix in 0..vol.size_x {
                let x = wrap(vol.block_x(ix) as f64 * xz_scale) + b.offset_x;
                let fx = floor(x);
                let rx = (x - fx as f64) as f32;
                let x0 = b.permute(fx);
                let x1 = b.permute(fx.wrapping_add(1));
                let ax = smoothstep_f(rx);
                let mut last_fy = i32::MIN;
                for iy in 0..vol.size_y {
                    let y = wrap(vol.block_y(iy) as f64 * y_scale) + b.offset_y;
                    let fy = floor(y);
                    let ry = (y - fy as f64) as f32;
                    let ay = smoothstep_f(ry);
                    if last_fy != fy {
                        Self::corner_setup(b, x0, x1, fy, fz, rx, rz, &mut g, &mut dxz);
                        last_fy = fy;
                    }
                    let v = lerp3_f(
                        ax,
                        ay,
                        az,
                        dxz[0] + g[0][1] as f32 * ry,
                        dxz[1] + g[1][1] as f32 * ry,
                        dxz[2] + g[2][1] as f32 * (ry - 1.0),
                        dxz[3] + g[3][1] as f32 * (ry - 1.0),
                        dxz[4] + g[4][1] as f32 * ry,
                        dxz[5] + g[5][1] as f32 * ry,
                        dxz[6] + g[6][1] as f32 * (ry - 1.0),
                        dxz[7] + g[7][1] as f32 * (ry - 1.0),
                    );
                    buf[index] += amplitude * v;
                    index += 1;
                }
            }
        }
    }

    /// Order of corners: 000, 100, 010, 110, 001, 101, 011, 111 (x, y, z bits).
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn corner_setup(b: &GradientBase, x0: i32, x1: i32, fy: i32, fz: i32, rx: f32, rz: f32, g: &mut [[i32; 3]; 8], dxz: &mut [f32; 8]) {
        let xy00 = b.permute(x0.wrapping_add(fy));
        let xy01 = b.permute(x0.wrapping_add(fy).wrapping_add(1));
        let xy10 = b.permute(x1.wrapping_add(fy));
        let xy11 = b.permute(x1.wrapping_add(fy).wrapping_add(1));
        g[0] = b.permute_to_grad(xy00.wrapping_add(fz));
        dxz[0] = grad_dot_xz(g[0], rx, rz);
        g[1] = b.permute_to_grad(xy10.wrapping_add(fz));
        dxz[1] = grad_dot_xz(g[1], rx - 1.0, rz);
        g[2] = b.permute_to_grad(xy01.wrapping_add(fz));
        dxz[2] = grad_dot_xz(g[2], rx, rz);
        g[3] = b.permute_to_grad(xy11.wrapping_add(fz));
        dxz[3] = grad_dot_xz(g[3], rx - 1.0, rz);
        g[4] = b.permute_to_grad(xy00.wrapping_add(fz).wrapping_add(1));
        dxz[4] = grad_dot_xz(g[4], rx, rz - 1.0);
        g[5] = b.permute_to_grad(xy10.wrapping_add(fz).wrapping_add(1));
        dxz[5] = grad_dot_xz(g[5], rx - 1.0, rz - 1.0);
        g[6] = b.permute_to_grad(xy01.wrapping_add(fz).wrapping_add(1));
        dxz[6] = grad_dot_xz(g[6], rx, rz - 1.0);
        g[7] = b.permute_to_grad(xy11.wrapping_add(fz).wrapping_add(1));
        dxz[7] = grad_dot_xz(g[7], rx - 1.0, rz - 1.0);
    }
}

/// vanilla: `SmearedPerlinNoise` (legacy "old blended noise" octaves).
#[derive(Clone, Debug)]
pub struct SmearedPerlinNoise {
    pub perlin: PerlinNoise,
    fudge_y_scale: f64,
}

impl SmearedPerlinNoise {
    pub fn new(random: &mut RandomSource, fudge_y_scale: f64) -> Self {
        SmearedPerlinNoise { perlin: PerlinNoise::new(random), fudge_y_scale }
    }
    pub fn range_for(fudge_y_scale: f64) -> IResult {
        Interval::of_symmetric((fudge_y_scale.abs() + 2.0) as f32)
    }
    #[inline(always)]
    fn compute_fudge_y(&self, original_y: f64, relative_y: f64) -> f64 {
        let limit = if original_y >= 0.0 && original_y < relative_y { original_y } else { relative_y };
        floor(limit / self.fudge_y_scale + 1.0000000116860974E-7) as f64 * self.fudge_y_scale
    }
    #[inline]
    pub fn get(&self, ox: f64, oy: f64, oz: f64) -> f32 {
        let b = &self.perlin.base;
        let x = wrap(ox) + b.offset_x;
        let y = wrap(oy) + b.offset_y;
        let z = wrap(oz) + b.offset_z;
        let fx = floor(x);
        let fy = floor(y);
        let fz = floor(z);
        let rx = (x - fx as f64) as f32;
        let ry = y - fy as f64;
        let rz = (z - fz as f64) as f32;
        let fudged = (ry - self.compute_fudge_y(oy, ry)) as f32;
        self.perlin.sample_and_lerp(fx, fy, fz, rx, fudged, rz, ry as f32)
    }
    #[inline]
    pub fn get2(&self, x: f64, y: f64) -> f32 {
        // PerlinNoise.get(double, double) is inherited and dispatches to the overridden 3D get.
        self.get(wrap(x), 0.0, wrap(y))
    }
    /// vanilla: `SmearedPerlinNoise.addToVolume` (row terms hoisted like `PerlinNoise.add_to_volume`).
    pub fn add_to_volume(&self, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        Rows::with(|rows| self.add_to_volume_rows(rows, buf, vol, xz_scale, y_scale, amplitude))
    }

    #[inline(always)]
    fn add_to_volume_rows(&self, rows: &mut Rows, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        let ny = vol.size_y as usize;
        let b = &self.perlin.base;
        for iy in 0..ny {
            let original_y = vol.block_y(iy as i32) as f64 * y_scale;
            let y = wrap(original_y) + b.offset_y;
            let fy = floor(y);
            let ry = y - fy as f64;
            let ay = smoothstep_f(ry as f32);
            let f = (ry - self.compute_fudge_y(original_y, ry)) as f32;
            rows.push(fy, f, ay);
        }
        rows.finish();
        let mut g = [[0i32; 3]; 8];
        let mut dxz = [0f32; 8];
        let mut index = 0usize;
        for iz in 0..vol.size_z {
            let z = wrap(vol.block_z(iz) as f64 * xz_scale) + b.offset_z;
            let fz = floor(z);
            let rz = (z - fz as f64) as f32;
            let az = smoothstep_f(rz);
            for ix in 0..vol.size_x {
                let x = wrap(vol.block_x(ix) as f64 * xz_scale) + b.offset_x;
                let fx = floor(x);
                let rx = (x - fx as f64) as f32;
                let x0 = b.permute(fx);
                let x1 = b.permute(fx.wrapping_add(1));
                let ax = smoothstep_f(rx);
                let col = &mut buf[index..index + ny];
                for run in rows.runs() {
                    PerlinNoise::corner_setup(b, x0, x1, run.fy, fz, rx, rz, &mut g, &mut dxz);
                    let c = Corners::new(&g, &dxz);
                    let (s, e) = (run.start, run.end);
                    accumulate_run(&mut col[s..e], &rows.r[s..e], &rows.a[s..e], ax, az, &c, amplitude);
                }
                index += ny;
            }
        }
    }

    /// Reference form of `add_to_volume` (vanilla's loop structure), kept for the equivalence test.
    #[cfg(test)]
    fn add_to_volume_scalar(&self, buf: &mut [f32], vol: &DensityVolume, xz_scale: f64, y_scale: f64, amplitude: f32) {
        let b = &self.perlin.base;
        let mut g = [[0i32; 3]; 8];
        let mut dxz = [0f32; 8];
        let mut index = 0usize;
        for iz in 0..vol.size_z {
            let z = wrap(vol.block_z(iz) as f64 * xz_scale) + b.offset_z;
            let fz = floor(z);
            let rz = (z - fz as f64) as f32;
            let az = smoothstep_f(rz);
            for ix in 0..vol.size_x {
                let x = wrap(vol.block_x(ix) as f64 * xz_scale) + b.offset_x;
                let fx = floor(x);
                let rx = (x - fx as f64) as f32;
                let x0 = b.permute(fx);
                let x1 = b.permute(fx.wrapping_add(1));
                let ax = smoothstep_f(rx);
                let mut last_fy = i32::MIN;
                for iy in 0..vol.size_y {
                    let original_y = vol.block_y(iy) as f64 * y_scale;
                    let y = wrap(original_y) + b.offset_y;
                    let fy = floor(y);
                    let ry = y - fy as f64;
                    let ay = smoothstep_f(ry as f32);
                    if last_fy != fy {
                        PerlinNoise::corner_setup(b, x0, x1, fy, fz, rx, rz, &mut g, &mut dxz);
                        last_fy = fy;
                    }
                    let f = (ry - self.compute_fudge_y(original_y, ry)) as f32;
                    let v = lerp3_f(
                        ax,
                        ay,
                        az,
                        dxz[0] + g[0][1] as f32 * f,
                        dxz[1] + g[1][1] as f32 * f,
                        dxz[2] + g[2][1] as f32 * (f - 1.0),
                        dxz[3] + g[3][1] as f32 * (f - 1.0),
                        dxz[4] + g[4][1] as f32 * f,
                        dxz[5] + g[5][1] as f32 * f,
                        dxz[6] + g[6][1] as f32 * (f - 1.0),
                        dxz[7] + g[7][1] as f32 * (f - 1.0),
                    );
                    buf[index] += amplitude * v;
                    index += 1;
                }
            }
        }
    }
}

/// vanilla: `SimplexNoise`.
#[derive(Clone, Debug)]
pub struct SimplexNoise {
    pub base: GradientBase,
}

const F2: f64 = 0.3660254037844386; // 0.5 * (sqrt(3) - 1)
const G2: f64 = 0.21132486540518713; // (3 - sqrt(3)) / 6

impl SimplexNoise {
    pub fn new(random: &mut RandomSource) -> Self {
        SimplexNoise { base: GradientBase::new(random, 256.0) }
    }
    /// `SimplexNoise(random, discardNoiseOffset)`.
    pub fn new_discard_offset(random: &mut RandomSource, discard: bool) -> Self {
        SimplexNoise { base: GradientBase::new(random, if discard { 0.0 } else { 256.0 }) }
    }
    #[inline(always)]
    fn corner(index: i32, x: f64, y: f64, z: f64, base: f64) -> f64 {
        let t0 = base - x * x - y * y - z * z;
        if t0 < 0.0 {
            0.0
        } else {
            let t1 = t0 * t0;
            let g = GRADIENT[index as usize];
            t1 * t1 * (g[0] as f64 * x + g[1] as f64 * y + g[2] as f64 * z)
        }
    }
    pub fn get2(&self, xin: f64, yin: f64) -> f32 {
        let b = &self.base;
        let xin = xin + b.offset_x;
        let yin = yin + b.offset_y;
        let s = (xin + yin) * F2;
        let i = floor(xin + s);
        let j = floor(yin + s);
        let t = i.wrapping_add(j) as f64 * G2;
        let x0 = xin - (i as f64 - t);
        let y0 = yin - (j as f64 - t);
        let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
        let x1 = x0 - i1 as f64 + G2;
        let y1 = y0 - j1 as f64 + G2;
        let x2 = x0 - 1.0 + 2.0 * G2;
        let y2 = y0 - 1.0 + 2.0 * G2;
        let ii = i & 255;
        let jj = j & 255;
        let gi0 = b.permute(ii + b.permute(jj)) % 12;
        let gi1 = b.permute(ii + i1 + b.permute(jj + j1)) % 12;
        let gi2 = b.permute(ii + 1 + b.permute(jj + 1)) % 12;
        let n0 = Self::corner(gi0, x0, y0, 0.0, 0.5);
        let n1 = Self::corner(gi1, x1, y1, 0.0, 0.5);
        let n2 = Self::corner(gi2, x2, y2, 0.0, 0.5);
        (70.0 * (n0 + n1 + n2)) as f32
    }
    pub fn get(&self, xin: f64, yin: f64, zin: f64) -> f32 {
        let b = &self.base;
        let xin = xin + b.offset_x;
        let yin = yin + b.offset_y;
        let zin = zin + b.offset_z;
        let s = (xin + yin + zin) * 0.3333333333333333;
        let i = floor(xin + s);
        let j = floor(yin + s);
        let k = floor(zin + s);
        let t = i.wrapping_add(j).wrapping_add(k) as f64 * 0.16666666666666666;
        let x0 = xin - (i as f64 - t);
        let y0 = yin - (j as f64 - t);
        let z0 = zin - (k as f64 - t);
        let (i1, j1, k1, i2, j2, k2);
        if x0 >= y0 {
            if y0 >= z0 {
                (i1, j1, k1, i2, j2, k2) = (1, 0, 0, 1, 1, 0);
            } else if x0 >= z0 {
                (i1, j1, k1, i2, j2, k2) = (1, 0, 0, 1, 0, 1);
            } else {
                (i1, j1, k1, i2, j2, k2) = (0, 0, 1, 1, 0, 1);
            }
        } else if y0 < z0 {
            (i1, j1, k1, i2, j2, k2) = (0, 0, 1, 0, 1, 1);
        } else if x0 < z0 {
            (i1, j1, k1, i2, j2, k2) = (0, 1, 0, 0, 1, 1);
        } else {
            (i1, j1, k1, i2, j2, k2) = (0, 1, 0, 1, 1, 0);
        }
        let x1 = x0 - i1 as f64 + 0.16666666666666666;
        let y1 = y0 - j1 as f64 + 0.16666666666666666;
        let z1 = z0 - k1 as f64 + 0.16666666666666666;
        let x2 = x0 - i2 as f64 + 0.3333333333333333;
        let y2 = y0 - j2 as f64 + 0.3333333333333333;
        let z2 = z0 - k2 as f64 + 0.3333333333333333;
        let x3 = x0 - 1.0 + 0.5;
        let y3 = y0 - 1.0 + 0.5;
        let z3 = z0 - 1.0 + 0.5;
        let ii = i & 255;
        let jj = j & 255;
        let kk = k & 255;
        let gi0 = b.permute(ii + b.permute(jj + b.permute(kk))) % 12;
        let gi1 = b.permute(ii + i1 + b.permute(jj + j1 + b.permute(kk + k1))) % 12;
        let gi2 = b.permute(ii + i2 + b.permute(jj + j2 + b.permute(kk + k2))) % 12;
        let gi3 = b.permute(ii + 1 + b.permute(jj + 1 + b.permute(kk + 1))) % 12;
        let n0 = Self::corner(gi0, x0, y0, z0, 0.6);
        let n1 = Self::corner(gi1, x1, y1, z1, 0.6);
        let n2 = Self::corner(gi2, x2, y2, z2, 0.6);
        let n3 = Self::corner(gi3, x3, y3, z3, 0.6);
        (32.0 * (n0 + n1 + n2 + n3)) as f32
    }
}

/// One `NoiseStack` layer.
#[derive(Clone, Debug)]
pub struct Layer {
    pub noise: Noise,
    pub frequency: f64,
    pub amplitude: f32,
}

/// vanilla: `NoiseStack` (and its `Perlin`/`SmearedPerlin` subclasses, which share the code).
#[derive(Clone, Debug)]
pub struct NoiseStack {
    pub layers: Vec<Layer>,
    range: Interval,
}

impl NoiseStack {
    pub fn new(layers: Vec<Layer>) -> Result<Self, String> {
        let mut range = Interval::exact(0.0).map_err(|e| e.0)?;
        for l in &layers {
            let lr = Interval::mul(l.noise.range()?, Interval::exact(l.amplitude).map_err(|e| e.0)?).map_err(|e| e.0)?;
            range = Interval::add(range, lr).map_err(|e| e.0)?;
        }
        Ok(NoiseStack { layers, range })
    }
    #[inline]
    pub fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut value = 0.0f32;
        for l in &self.layers {
            let f = l.frequency;
            value += l.amplitude * l.noise.get(x * f, y * f, z * f);
        }
        value
    }
    pub fn get2(&self, x: f64, y: f64) -> f32 {
        let mut value = 0.0f32;
        for l in &self.layers {
            let f = l.frequency;
            value += l.amplitude * l.noise.get2(x * f, y * f);
        }
        value
    }
    pub fn add_to_volume(&self, buf: &mut [f32], vol: &DensityVolume, xz: f64, y: f64, amplitude: f32) {
        for l in &self.layers {
            let f = l.frequency;
            l.noise.add_to_volume(buf, vol, xz * f, y * f, amplitude * l.amplitude);
        }
    }
}

/// vanilla: the `Noise` interface.
#[derive(Clone, Debug)]
pub enum Noise {
    Perlin(Box<PerlinNoise>),
    Smeared(Box<SmearedPerlinNoise>),
    Simplex(Box<SimplexNoise>),
    Stack(Box<NoiseStack>),
}

impl Noise {
    pub fn range(&self) -> Result<Interval, String> {
        match self {
            Noise::Perlin(_) | Noise::Simplex(_) => Interval::of_symmetric(2.0).map_err(|e| e.0),
            Noise::Smeared(s) => SmearedPerlinNoise::range_for(s.fudge_y_scale).map_err(|e| e.0),
            Noise::Stack(s) => Ok(s.range),
        }
    }
    #[inline]
    pub fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        match self {
            Noise::Perlin(p) => p.get(x, y, z),
            Noise::Smeared(s) => s.get(x, y, z),
            Noise::Simplex(s) => s.get(x, y, z),
            Noise::Stack(s) => s.get(x, y, z),
        }
    }
    #[inline]
    pub fn get2(&self, x: f64, y: f64) -> f32 {
        match self {
            Noise::Perlin(p) => p.get2(x, y),
            Noise::Smeared(s) => s.get2(x, y),
            Noise::Simplex(s) => s.get2(x, y),
            Noise::Stack(s) => s.get2(x, y),
        }
    }
    /// vanilla: `Noise.addToVolume` (default implementation for Simplex).
    pub fn add_to_volume(&self, buf: &mut [f32], vol: &DensityVolume, xz: f64, y: f64, amplitude: f32) {
        match self {
            Noise::Perlin(p) => p.add_to_volume(buf, vol, xz, y, amplitude),
            Noise::Smeared(s) => s.add_to_volume(buf, vol, xz, y, amplitude),
            Noise::Stack(s) => s.add_to_volume(buf, vol, xz, y, amplitude),
            Noise::Simplex(s) => {
                let mut index = 0usize;
                for iz in 0..vol.size_z {
                    let z = vol.block_z(iz) as f64 * xz;
                    for ix in 0..vol.size_x {
                        let x = vol.block_x(ix) as f64 * xz;
                        for iy in 0..vol.size_y {
                            let yy = vol.block_y(iy) as f64 * y;
                            buf[index] += amplitude * s.get(x, yy, z);
                            index += 1;
                        }
                    }
                }
            }
        }
    }
}

/// vanilla: `NormalNoise.Normalization`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Normalization {
    Disabled,
    Enabled,
    Legacy,
}

#[derive(Clone, Copy, Debug)]
struct OctaveInfo {
    octave_index: i32,
    frequency: f64,
    amplitude: f64,
}

/// vanilla: `NormalNoise` parameters and derived constants (an unseeded noise definition).
#[derive(Clone, Debug)]
pub struct NormalNoiseDef {
    pub base_amplitude: f64,
    pub base_octave: i32,
    pub octave_count: i32,
    pub normalize: Normalization,
    pub amplitude_modifiers: Vec<f64>,
    octaves: Vec<OctaveInfo>,
    normalization_factor: f64,
    range: Interval,
}

const INPUT_FACTOR: f64 = 1.0181268882175227;

fn amplitude_modifier(mods: &[f64], i: i32) -> f64 {
    if mods.is_empty() { 1.0 } else { mods[i as usize] }
}

fn build_octaves(base_octave: i32, base_amplitude: f64, count: i32, normalize: bool, mods: &[f64]) -> Vec<OctaveInfo> {
    let mut frequency = 2f64.powi(base_octave);
    let mut amplitude = base_amplitude;
    if normalize {
        amplitude *= 0.5f64.powi(-(count - 1)) / (0.5f64.powi(-count) - 1.0);
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let m = amplitude_modifier(mods, i);
        if m != 0.0 {
            out.push(OctaveInfo { octave_index: base_octave + i, frequency, amplitude: amplitude * m });
        }
        frequency *= 2.0;
        amplitude *= 0.5;
    }
    out
}

fn estimate_deviation(octaves: &[OctaveInfo]) -> f64 {
    let mut variance = 0.0f64;
    for o in octaves {
        let d = 0.2702247831245211 * o.amplitude.abs();
        variance += d * d;
    }
    variance.sqrt()
}

fn normalization_factor_for(target_amplitude: f64, octaves: &[OctaveInfo]) -> f64 {
    let dev = estimate_deviation(octaves);
    if dev == 0.0 {
        return 0.0;
    }
    let input_sum_dev = dev * 2f64.sqrt();
    let target_dev = target_amplitude * 0.3333333333333333;
    target_dev / input_sum_dev
}

fn parity_normalization_factor(base_amplitude: f64, count: i32, mods: &[f64]) -> f64 {
    let mut min_octave = i32::MAX;
    let mut max_octave = i32::MIN;
    for i in 0..count {
        if amplitude_modifier(mods, i) != 0.0 {
            min_octave = min_octave.min(i);
            max_octave = max_octave.max(i);
        }
    }
    let span = max_octave.wrapping_sub(min_octave);
    base_amplitude * 0.5 * 0.3333333333333333 / (0.1 * (1.0 + 1.0 / (span.wrapping_add(1)) as f64))
}

/// vanilla: `NormalNoise.createParity(firstOctave, amplitudes...)` (geodes).
pub fn create_parity(first_octave: i32, amplitudes: &[f64]) -> Result<NormalNoiseDef, String> {
    if amplitudes.is_empty() {
        return Err("Need at least 1 amplitude".into());
    }
    let count = amplitudes.len() as i32;
    let octaves = build_octaves(first_octave, 1.0, count, true, amplitudes);
    let target = mth::java_double_sum(octaves.iter().map(|o| o.amplitude.abs()));
    let new_nf = normalization_factor_for(target, &octaves);
    let base = if new_nf == 0.0 { 1.0 } else { parity_normalization_factor(1.0, count, amplitudes) / new_nf };
    let mods: Vec<f64> = if amplitudes.iter().all(|&a| a == 1.0) { Vec::new() } else { amplitudes.to_vec() };
    NormalNoiseDef::new(base, first_octave, count, Normalization::Enabled, mods)
}

impl NormalNoiseDef {
    /// vanilla: `NormalNoise(Parameters)` constructor.
    pub fn new(
        base_amplitude: f64,
        base_octave: i32,
        octave_count: i32,
        normalize: Normalization,
        amplitude_modifiers: Vec<f64>,
    ) -> Result<Self, String> {
        if !(1..=32).contains(&octave_count) {
            return Err(format!("octave_count {octave_count} out of range [1, 32]"));
        }
        if !(-32..=32).contains(&base_octave) {
            return Err(format!("base_octave {base_octave} out of range [-32, 32]"));
        }
        if !amplitude_modifiers.is_empty() && amplitude_modifiers.len() != octave_count as usize {
            return Err(format!("amplitude_modifiers had size {}, but octave_count was {octave_count}", amplitude_modifiers.len()));
        }
        let octaves = build_octaves(base_octave, base_amplitude, octave_count, normalize != Normalization::Disabled, &amplitude_modifiers);
        let mut target_amplitude = mth::java_double_sum(octaves.iter().map(|o| o.amplitude.abs()));
        let mut nf = normalization_factor_for(target_amplitude, &octaves);
        if normalize == Normalization::Legacy && nf != 0.0 {
            let parity = parity_normalization_factor(base_amplitude, octave_count, &amplitude_modifiers);
            target_amplitude *= parity / nf;
            nf = parity;
        }
        let range = Interval::of_symmetric((target_amplitude * 0.3333333333333333 * 6.0) as f32).map_err(|e| e.0)?;
        Ok(NormalNoiseDef {
            base_amplitude,
            base_octave,
            octave_count,
            normalize,
            amplitude_modifiers,
            octaves,
            normalization_factor: nf,
            range,
        })
    }

    pub fn range(&self) -> Interval {
        self.range
    }

    /// vanilla: `NormalNoise.create(RandomSource)`.
    pub fn create(&self, random: &mut RandomSource) -> Result<Noise, String> {
        let first = random.fork_positional();
        let second = random.fork_positional();
        let mut layers = Vec::with_capacity(self.octaves.len() * 2);
        for o in &self.octaves {
            let seed = format!("octave_{}", o.octave_index);
            let n1 = PerlinNoise::new(&mut first.from_hash_of(&seed));
            let n2 = PerlinNoise::new(&mut second.from_hash_of(&seed));
            let vf = (self.normalization_factor * o.amplitude) as f32;
            layers.push(Layer { noise: Noise::Perlin(Box::new(n1)), frequency: o.frequency, amplitude: vf });
            layers.push(Layer { noise: Noise::Perlin(Box::new(n2)), frequency: o.frequency * INPUT_FACTOR, amplitude: vf });
        }
        Ok(Noise::Stack(Box::new(NoiseStack::new(layers)?)))
    }

    /// vanilla: `NormalNoise.createForLegacyNetherBiome`.
    pub fn create_for_legacy_nether_biome(&self, random: &mut RandomSource) -> Result<Noise, String> {
        let amps: Vec<f64> =
            if self.amplitude_modifiers.is_empty() { vec![1.0; self.octave_count as usize] } else { self.amplitude_modifiers.clone() };
        let first = legacy_fbm_for_nether(random, self.base_octave, &amps)?;
        let second = legacy_fbm_for_nether(random, self.base_octave, &amps)?;
        let vf = (self.normalization_factor * self.base_amplitude) as f32;
        let mut layers = Vec::new();
        for l in first.layers {
            layers.push(Layer { noise: l.noise, frequency: l.frequency * 1.0, amplitude: l.amplitude * vf });
        }
        for l in second.layers {
            layers.push(Layer { noise: l.noise, frequency: l.frequency * INPUT_FACTOR, amplitude: l.amplitude * vf });
        }
        Ok(Noise::Stack(Box::new(NoiseStack::new(layers)?)))
    }
}

/// vanilla: `LegacyFbmInitializer.createForLegacyNetherBiome`.
fn legacy_fbm_for_nether(random: &mut RandomSource, first_octave: i32, amps: &[f64]) -> Result<NoiseStack, String> {
    let octaves = amps.len() as i32;
    let zero_index = -first_octave;
    let mut levels: Vec<Option<PerlinNoise>> = (0..octaves).map(|_| None).collect();
    let zero = PerlinNoise::new(random);
    if zero_index >= 0 && zero_index < octaves && amps[zero_index as usize] != 0.0 {
        levels[zero_index as usize] = Some(zero);
    }
    let mut i = zero_index - 1;
    while i >= 0 {
        if i < octaves {
            if amps[i as usize] != 0.0 {
                levels[i as usize] = Some(PerlinNoise::new(random));
            } else {
                random.consume_count(262);
            }
        } else {
            random.consume_count(262);
        }
        i -= 1;
    }
    let present = levels.iter().filter(|l| l.is_some()).count();
    let nonzero = amps.iter().filter(|a| **a != 0.0).count();
    if present != nonzero {
        return Err("Failed to create correct number of noise levels for given non-zero amplitudes".into());
    }
    if zero_index < octaves - 1 {
        return Err("Positive octaves are temporarily disabled".into());
    }
    let mut factor = 2f64.powi(-zero_index);
    let mut value_factor = 2f64.powi(octaves - 1) / (2f64.powi(octaves) - 1.0);
    let mut layers = Vec::new();
    for (i, l) in levels.into_iter().enumerate() {
        if let Some(n) = l {
            layers.push(Layer { noise: Noise::Perlin(Box::new(n)), frequency: factor, amplitude: (value_factor * amps[i]) as f32 });
        }
        factor *= 2.0;
        value_factor /= 2.0;
    }
    NoiseStack::new(layers)
}

/// vanilla: `BlendedNoise.createFbm`.
pub fn blended_create_fbm(
    random: &mut RandomSource,
    first_octave: i32,
    smear_scale_y: f64,
    value_factor: f64,
) -> Result<NoiseStack, String> {
    if first_octave > 0 {
        return Err("firstOctave>0".into());
    }
    let octaves = -first_octave + 1;
    let mut factor = 1.0f64;
    let mut value_factor = value_factor / (2f64.powi(octaves) - 1.0);
    let mut layers = Vec::new();
    for _ in (0..octaves).rev() {
        let n = SmearedPerlinNoise::new(random, smear_scale_y * factor);
        layers.push(Layer { noise: Noise::Smeared(Box::new(n)), frequency: factor, amplitude: value_factor as f32 });
        factor /= 2.0;
        value_factor *= 2.0;
    }
    NoiseStack::new(layers)
}

/// vanilla: `BlendedNoise.computeFbmRange`.
pub fn blended_fbm_range(first_octave: i32, smear_scale_y: f64, value_factor: f64) -> IResult {
    let octaves = -first_octave + 1;
    let mut factor = 1.0f64;
    let mut value_factor = value_factor / (2f64.powi(octaves) - 1.0);
    let mut range = Interval::exact(0.0)?;
    for _ in (0..octaves).rev() {
        let lr = Interval::mul(SmearedPerlinNoise::range_for(smear_scale_y * factor)?, Interval::exact(value_factor as f32)?)?;
        range = Interval::add(range, lr)?;
        factor /= 2.0;
        value_factor *= 2.0;
    }
    Ok(range)
}

/// Seeded legacy simplex helper used by biome temperature noise.
pub fn legacy_simplex(seed: i64) -> SimplexNoise {
    SimplexNoise::new_discard_offset(&mut RandomSource::Legacy(LegacyRandom::new(seed)), true)
}

#[cfg(test)]
mod volume_tests {
    use super::*;

    /// The hoisted/vectorized volume paths equal vanilla's loop bit for bit (incl. wrap, negative
    /// coordinates, steps, tall columns and smeared fudging).
    #[test]
    fn fast_volume_paths_match_reference() {
        let mut rnd = RandomSource::new(false, 42);
        let perlin = PerlinNoise::new(&mut rnd);
        let smeared = SmearedPerlinNoise::new(&mut rnd, 0.0625);
        let scales = [
            (1.0, 1.0),
            (0.25, 0.125),
            (171.103, 85.5515),
            (684.412 / 32768.0, 0.02),
            (1.0e-6, 1.0e-6),
            (3.0e7, 2.0e7),
            (2.6666666666666665, 1.5),
        ];
        let vols = [
            DensityVolume::new(5, 49, 5, 32, -64, -48, 4, 8, 4),
            DensityVolume::unit(16, 384, 16, -16, -64, 1024),
            DensityVolume::new(3, 7, 2, -1_000_000, 13, 999_999, 1, 3, 7),
            DensityVolume::unit(1, 700, 1, 5, -2000, 5),
            DensityVolume::new(4, 1, 4, 0, 0, 0, 4, 1, 4),
        ];
        for (xz, y) in scales {
            for vol in &vols {
                for amp in [1.0f32, 0.37] {
                    let init: Vec<f32> = (0..vol.size()).map(|i| (i as f32 * 0.013).sin()).collect();
                    let (mut a, mut b) = (init.clone(), init.clone());
                    perlin.add_to_volume(&mut a, vol, xz, y, amp);
                    perlin.add_to_volume_scalar(&mut b, vol, xz, y, amp);
                    assert!(a.iter().zip(&b).all(|(p, q)| p.to_bits() == q.to_bits()), "perlin {xz} {y} {vol:?}");
                    let (mut a, mut b) = (init.clone(), init);
                    smeared.add_to_volume(&mut a, vol, xz, y, amp);
                    smeared.add_to_volume_scalar(&mut b, vol, xz, y, amp);
                    assert!(a.iter().zip(&b).all(|(p, q)| p.to_bits() == q.to_bits()), "smeared {xz} {y} {vol:?}");
                }
            }
        }
    }
}
