//! Collision core shared by entities, players and block code.
//!
//! OWNERSHIP: agent A (entities / physics / combat). Block code (agent B) only overrides
//! `BlockBehaviour::collision_shape`; signature changes here go through a STATUS.md request.
//!
//! * [`Aabb`] — vanilla `AABB` (double precision, same operation order).
//! * [`shape`] — vanilla `VoxelShape` as a coordinate grid + full-cell set, built from mc-data's
//!   extracted boxes; `collide` is a literal port of `VoxelShape.collideX`.
//! * [`collide`] — `BlockCollisions` iteration, `Entity.collide` (axis order, step-up),
//!   world-border collider, `findSupportingBlock`, `noCollision`.

pub mod collide;
pub mod raycast;
pub mod shape;

use mc_protocol::types::Vec3;

/// vanilla: Direction.Axis
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    X = 0,
    Y = 1,
    Z = 2,
}

impl Axis {
    pub const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
    #[inline]
    pub fn idx(self) -> usize {
        self as usize
    }
}

/// vanilla: AABB
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Aabb {
    pub const fn new(x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64) -> Aabb {
        Aabb { min: [x0, y0, z0], max: [x1, y1, z1] }
    }
    /// vanilla: the AABB constructor sorts each axis (`Math.min/max`).
    pub fn sorted(x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64) -> Aabb {
        Aabb::new(x0.min(x1), y0.min(y1), z0.min(z1), x0.max(x1), y0.max(y1), z0.max(z1))
    }
    /// vanilla: EntityDimensions.makeBoundingBox(x, y, z)
    pub fn for_entity(pos: Vec3, width: f32, height: f32) -> Aabb {
        let w = width as f64 / 2.0;
        let h = height as f64;
        Aabb::new(pos.x - w, pos.y, pos.z - w, pos.x + w, pos.y + h, pos.z + w)
    }
    #[inline]
    pub fn min(&self, a: Axis) -> f64 {
        self.min[a.idx()]
    }
    #[inline]
    pub fn max(&self, a: Axis) -> f64 {
        self.max[a.idx()]
    }
    /// vanilla: AABB.move
    pub fn moved(&self, d: Vec3) -> Aabb {
        Aabb::new(
            self.min[0] + d.x,
            self.min[1] + d.y,
            self.min[2] + d.z,
            self.max[0] + d.x,
            self.max[1] + d.y,
            self.max[2] + d.z,
        )
    }
    /// vanilla: AABB.expandTowards
    pub fn expand_towards(&self, d: Vec3) -> Aabb {
        let mut r = *self;
        for (i, v) in [d.x, d.y, d.z].into_iter().enumerate() {
            if v < 0.0 {
                r.min[i] += v;
            } else if v > 0.0 {
                r.max[i] += v;
            }
        }
        r
    }
    /// vanilla: AABB.inflate(x, y, z)
    pub fn inflate(&self, x: f64, y: f64, z: f64) -> Aabb {
        Aabb::new(self.min[0] - x, self.min[1] - y, self.min[2] - z, self.max[0] + x, self.max[1] + y, self.max[2] + z)
    }
    /// vanilla: AABB.deflate(v) = inflate(-v)
    pub fn deflate(&self, v: f64) -> Aabb {
        self.inflate(-v, -v, -v)
    }
    /// vanilla: AABB.intersects (strict on every axis)
    pub fn intersects(&self, o: &Aabb) -> bool {
        self.min[0] < o.max[0]
            && self.max[0] > o.min[0]
            && self.min[1] < o.max[1]
            && self.max[1] > o.min[1]
            && self.min[2] < o.max[2]
            && self.max[2] > o.min[2]
    }
    pub fn xsize(&self) -> f64 {
        self.max[0] - self.min[0]
    }
    pub fn ysize(&self) -> f64 {
        self.max[1] - self.min[1]
    }
    pub fn zsize(&self) -> f64 {
        self.max[2] - self.min[2]
    }
    /// vanilla: AABB.getSize (mean edge length)
    pub fn size(&self) -> f64 {
        (self.xsize() + self.ysize() + self.zsize()) / 3.0
    }
    pub fn center(&self) -> Vec3 {
        Vec3::new(
            (self.min[0] + self.max[0]) / 2.0,
            (self.min[1] + self.max[1]) / 2.0,
            (self.min[2] + self.max[2]) / 2.0,
        )
    }
    /// vanilla: AABB.getBottomCenter
    pub fn bottom_center(&self) -> Vec3 {
        Vec3::new((self.min[0] + self.max[0]) / 2.0, self.min[1], (self.min[2] + self.max[2]) / 2.0)
    }
}

/// vanilla: Vec3 helpers that keep the same double arithmetic.
pub mod vec {
    use mc_protocol::types::Vec3;

    #[inline]
    pub fn add(a: Vec3, b: Vec3) -> Vec3 {
        Vec3::new(a.x + b.x, a.y + b.y, a.z + b.z)
    }
    #[inline]
    pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
        Vec3::new(a.x - b.x, a.y - b.y, a.z - b.z)
    }
    #[inline]
    pub fn scale(a: Vec3, s: f64) -> Vec3 {
        Vec3::new(a.x * s, a.y * s, a.z * s)
    }
    #[inline]
    pub fn mul(a: Vec3, x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(a.x * x, a.y * y, a.z * z)
    }
    #[inline]
    pub fn length_sqr(a: Vec3) -> f64 {
        a.x * a.x + a.y * a.y + a.z * a.z
    }
    #[inline]
    pub fn horizontal_distance_sqr(a: Vec3) -> f64 {
        a.x * a.x + a.z * a.z
    }
    #[inline]
    pub fn distance_to_sqr(a: Vec3, b: Vec3) -> f64 {
        let (dx, dy, dz) = (b.x - a.x, b.y - a.y, b.z - a.z);
        dx * dx + dy * dy + dz * dz
    }
    /// vanilla: Vec3.normalize (zero below 1e-5)
    pub fn normalize(a: Vec3) -> Vec3 {
        let d = length_sqr(a).sqrt();
        // vanilla Vec3.normalize compares with the float constant 1.0E-5F
        if d < 9.999999747378752E-6 { Vec3::ZERO } else { Vec3::new(a.x / d, a.y / d, a.z / d) }
    }
    #[inline]
    pub fn get(a: Vec3, axis: super::Axis) -> f64 {
        match axis {
            super::Axis::X => a.x,
            super::Axis::Y => a.y,
            super::Axis::Z => a.z,
        }
    }
    #[inline]
    pub fn with(a: Vec3, axis: super::Axis, v: f64) -> Vec3 {
        match axis {
            super::Axis::X => Vec3::new(v, a.y, a.z),
            super::Axis::Y => Vec3::new(a.x, v, a.z),
            super::Axis::Z => Vec3::new(a.x, a.y, v),
        }
    }
}

/// vanilla: Mth.floor(double)
#[inline]
pub fn floor(v: f64) -> i32 {
    let i = mc_protocol::codec::java_f64_to_int(v);
    // Java int arithmetic: Mth.floor(-1e20) wraps to Integer.MAX_VALUE
    if v < i as f64 { i.wrapping_sub(1) } else { i }
}

/// vanilla: Mth.equal(double, double) — |a - b| < 1.0E-5
#[inline]
pub fn mth_equal(a: f64, b: f64) -> bool {
    (b - a).abs() < 1.0E-5
}

/// vanilla: Mth sine table (65536 floats of `Math.sin(i / 10430.378350470453)`).
fn sin_table() -> &'static [f32; 65536] {
    static T: std::sync::OnceLock<Box<[f32; 65536]>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = Box::new([0f32; 65536]);
        for (i, v) in t.iter_mut().enumerate() {
            *v = (i as f64 / 10430.378350470453).sin() as f32;
        }
        t
    })
}

/// vanilla: Mth.sin(double) — table lookup, `(int)((long)(i * SCALE) & 65535)`
pub fn mth_sin(i: f64) -> f32 {
    // Rust `as i64` is Java's (long) cast: truncating, saturating, NaN -> 0.
    let k = (i * 10430.378350470453) as i64;
    sin_table()[(k & 65535) as usize]
}

/// vanilla: Mth.cos(double)
pub fn mth_cos(i: f64) -> f32 {
    let k = (i * 10430.378350470453 + 16384.0) as i64;
    sin_table()[(k & 65535) as usize]
}

/// vanilla `Entity.calculateViewVector(xRot, yRot)` (float math, `Mth` tables).
pub fn view_vector(x_rot: f32, y_rot: f32) -> mc_protocol::types::Vec3 {
    let xr = x_rot * 0.017453292;
    let yr = -y_rot * 0.017453292;
    let (yc, ys) = (mth_cos(yr as f64), mth_sin(yr as f64));
    let (xc, xs) = (mth_cos(xr as f64), mth_sin(xr as f64));
    mc_protocol::types::Vec3::new((ys * xc) as f64, (-xs) as f64, (yc * xc) as f64)
}

/// vanilla: Mth.fastInvSqrt(double)
pub fn fast_inv_sqrt(x: f64) -> f64 {
    let xhalf = 0.5 * x;
    let i = x.to_bits() as i64;
    let x2 = f64::from_bits(6910469410427058090i64.wrapping_sub(i >> 1) as u64);
    x2 * (1.5 - xhalf * x2 * x2)
}

/// vanilla: Mth.atan2(y, x) — the lookup-table approximation (not `Math.atan2`).
pub fn mth_atan2(y: f64, x: f64) -> f64 {
    static TABS: std::sync::OnceLock<(Vec<f64>, Vec<f64>)> = std::sync::OnceLock::new();
    let (asin_tab, cos_tab) = TABS.get_or_init(|| {
        let mut a = Vec::with_capacity(257);
        let mut c = Vec::with_capacity(257);
        for ind in 0..257 {
            let v = ind as f64 / 256.0;
            let asinv = v.asin();
            c.push(asinv.cos());
            a.push(asinv);
        }
        (a, c)
    });
    let frac_bias = f64::from_bits(4805340802404319232u64);
    let d2 = x * x + y * y;
    if d2.is_nan() {
        return f64::NAN;
    }
    let (mut y, mut x) = (y, x);
    let neg_y = y < 0.0;
    if neg_y {
        y = -y;
    }
    let neg_x = x < 0.0;
    if neg_x {
        x = -x;
    }
    let steep = y > x;
    if steep {
        std::mem::swap(&mut x, &mut y);
    }
    let rinv = fast_inv_sqrt(d2);
    let x2 = x * rinv;
    let y2 = y * rinv;
    let yp = frac_bias + y2;
    // vanilla: (int) Double.doubleToRawLongBits(yp) — low 32 bits
    let index = (yp.to_bits() as i64) as i32;
    let Some((&phi, &c_phi)) = usize::try_from(index).ok().and_then(|i| Some((asin_tab.get(i)?, cos_tab.get(i)?))) else {
        return f64::NAN;
    };
    let s_phi = yp - frac_bias;
    let sd = y2 * c_phi - x2 * s_phi;
    let d = (6.0 + sd * sd) * sd * (1.0 / 6.0);
    let mut theta = phi + d;
    if steep {
        theta = std::f64::consts::FRAC_PI_2 - theta;
    }
    if neg_x {
        theta = std::f64::consts::PI - theta;
    }
    if neg_y {
        theta = -theta;
    }
    theta
}

/// vanilla: Mth.wrapDegrees(float)
pub fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

/// vanilla: Mth.degreesDifferenceAbs(a, b) = |wrapDegrees(b - a)|
pub fn degrees_difference_abs(a: f32, b: f32) -> f32 {
    wrap_degrees(b - a).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mth_atan2_close_to_exact() {
        for (y, x) in [(1.0, 1.0), (-2.0, 0.5), (0.3, -4.0), (-1.0, -1.0), (0.0, 1.0)] {
            assert!((mth_atan2(y, x) - f64::atan2(y, x)).abs() < 1e-5, "{y} {x}");
        }
        assert_eq!(degrees_difference_abs(170.0, -170.0), 20.0);
    }

    #[test]
    fn mth_trig_matches_java_table() {
        // Mth.sin(0) = 0, Mth.cos(0) = 1, sin(pi/2) = table[16384] = 1
        assert_eq!(mth_sin(0.0), 0.0);
        assert_eq!(mth_cos(0.0), 1.0);
        assert_eq!(mth_sin(std::f64::consts::FRAC_PI_2), 1.0);
        // negative arguments wrap through the (long) cast and & 65535
        assert_eq!(mth_sin(-std::f64::consts::FRAC_PI_2), -1.0);
    }

    #[test]
    fn aabb_ops() {
        let b = Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        let e = b.expand_towards(Vec3::new(-0.5, 2.0, 0.0));
        assert_eq!(e, Aabb::new(-0.5, 0.0, 0.0, 1.0, 3.0, 1.0));
        assert!(!b.intersects(&Aabb::new(1.0, 0.0, 0.0, 2.0, 1.0, 1.0)), "touching faces do not intersect");
        assert!(b.intersects(&Aabb::new(0.999, 0.0, 0.0, 2.0, 1.0, 1.0)));
    }
}
