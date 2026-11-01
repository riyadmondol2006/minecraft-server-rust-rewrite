//! Java-exact arithmetic helpers (vanilla `net.minecraft.util.Mth` plus `java.lang.Math` semantics).
//!
//! Every function here reproduces the exact IEEE-754 / two's-complement behaviour of the Java
//! original, including NaN and signed-zero handling where it can matter.

/// Java `(int) Math.floor(v)` for doubles (saturating, NaN -> 0). vanilla: `Mth.floor(double)`.
#[inline(always)]
pub fn floor(v: f64) -> i32 {
    v.floor() as i32
}

/// vanilla: `Mth.floor(float)` = `(int) Math.floor((double) v)`.
#[inline(always)]
pub fn floor_f(v: f32) -> i32 {
    v.floor() as i32
}

/// vanilla: `Mth.lfloor`.
#[inline(always)]
pub fn lfloor(v: f64) -> i64 {
    v.floor() as i64
}

/// Java `Math.floorDiv(int, int)`. `b` must be non-zero.
#[inline(always)]
pub fn floor_div(a: i32, b: i32) -> i32 {
    let q = a.wrapping_div(b);
    if (a % b != 0) && ((a ^ b) < 0) { q - 1 } else { q }
}

/// Java `Math.floorMod(int, int)`. `b` must be non-zero.
#[inline(always)]
pub fn floor_mod(a: i32, b: i32) -> i32 {
    let m = a.wrapping_rem(b);
    if m != 0 && ((m ^ b) < 0) { m + b } else { m }
}

/// Java `Math.floorDiv(long, long)`.
#[inline(always)]
pub fn floor_div_l(a: i64, b: i64) -> i64 {
    let q = a.wrapping_div(b);
    if (a % b != 0) && ((a ^ b) < 0) { q - 1 } else { q }
}

/// Java `Math.floorMod(long, long)`.
#[inline(always)]
pub fn floor_mod_l(a: i64, b: i64) -> i64 {
    let m = a.wrapping_rem(b);
    if m != 0 && ((m ^ b) < 0) { m + b } else { m }
}

/// vanilla: `Mth.positiveCeilDiv`.
#[inline]
pub fn positive_ceil_div(input: i32, divisor: i32) -> i32 {
    floor_div(input.wrapping_neg(), divisor).wrapping_neg()
}

/// vanilla: `Mth.roundToward`.
#[inline]
pub fn round_toward(input: i32, multiple: i32) -> i32 {
    positive_ceil_div(input, multiple).wrapping_mul(multiple)
}

/// Java `Math.min(float, float)` (NaN-propagating, -0.0 < +0.0).
#[inline(always)]
pub fn min_f(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.to_bits() == (-0.0f32).to_bits() {
        return b;
    }
    if a <= b { a } else { b }
}

/// Java `Math.max(float, float)`.
#[inline(always)]
pub fn max_f(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.to_bits() == (-0.0f32).to_bits() {
        return b;
    }
    if a >= b { a } else { b }
}

/// Java `Math.min(double, double)`.
#[inline(always)]
pub fn min_d(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.to_bits() == (-0.0f64).to_bits() {
        return b;
    }
    if a <= b { a } else { b }
}

/// Java `Math.max(double, double)`.
#[inline(always)]
pub fn max_d(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.to_bits() == (-0.0f64).to_bits() {
        return b;
    }
    if a >= b { a } else { b }
}

/// vanilla: `Mth.clamp(float, float, float)`.
#[inline(always)]
pub fn clamp_f(value: f32, min: f32, max: f32) -> f32 {
    if value < min { min } else { min_f(value, max) }
}

/// vanilla: `Mth.clamp(double, double, double)`.
#[inline(always)]
pub fn clamp_d(value: f64, min: f64, max: f64) -> f64 {
    if value < min { min } else { min_d(value, max) }
}

/// vanilla: `Mth.clamp(int, int, int)` = `Math.min(Math.max(value, min), max)`.
#[inline(always)]
pub fn clamp_i(value: i32, min: i32, max: i32) -> i32 {
    value.max(min).min(max)
}

/// vanilla: `Mth.lerp(float, float, float)`.
#[inline(always)]
pub fn lerp_f(alpha: f32, p0: f32, p1: f32) -> f32 {
    p0 + alpha * (p1 - p0)
}

/// vanilla: `Mth.lerp(double, double, double)`.
#[inline(always)]
pub fn lerp_d(alpha: f64, p0: f64, p1: f64) -> f64 {
    p0 + alpha * (p1 - p0)
}

/// vanilla: `Mth.ceil(float)` (`(int) Math.ceil(v)`).
#[inline]
pub fn ceil_f(v: f32) -> i32 {
    (v as f64).ceil() as i32
}

/// vanilla: `Mth.ceil(double)`.
#[inline]
pub fn ceil(v: f64) -> i32 {
    v.ceil() as i32
}

/// vanilla: `Mth.lerp2(float...)`.
#[inline(always)]
pub fn lerp2_f(a1: f32, a2: f32, x00: f32, x10: f32, x01: f32, x11: f32) -> f32 {
    lerp_f(a2, lerp_f(a1, x00, x10), lerp_f(a1, x01, x11))
}

/// vanilla: `Mth.lerp3(float...)`.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub fn lerp3_f(
    a1: f32,
    a2: f32,
    a3: f32,
    x000: f32,
    x100: f32,
    x010: f32,
    x110: f32,
    x001: f32,
    x101: f32,
    x011: f32,
    x111: f32,
) -> f32 {
    lerp_f(
        a3,
        lerp2_f(a1, a2, x000, x100, x010, x110),
        lerp2_f(a1, a2, x001, x101, x011, x111),
    )
}

/// vanilla: `Mth.smoothstep(float)` = `x * x * x * (x * (x * 6 - 15) + 10)`.
#[inline(always)]
pub fn smoothstep_f(x: f32) -> f32 {
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

/// vanilla: `Mth.inverseLerp(double...)`.
#[inline(always)]
pub fn inverse_lerp_d(value: f64, min: f64, max: f64) -> f64 {
    (value - min) / (max - min)
}

/// vanilla: `Mth.clampedLerp(double...)`.
#[inline(always)]
pub fn clamped_lerp_d(factor: f64, min: f64, max: f64) -> f64 {
    if factor < 0.0 {
        min
    } else if factor > 1.0 {
        max
    } else {
        lerp_d(factor, min, max)
    }
}

/// vanilla: `Mth.clampedMap(double...)`.
#[inline(always)]
pub fn clamped_map_d(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    clamped_lerp_d(inverse_lerp_d(value, from_min, from_max), to_min, to_max)
}

/// vanilla: `Mth.map(double...)`.
#[inline(always)]
pub fn map_d(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    lerp_d(inverse_lerp_d(value, from_min, from_max), to_min, to_max)
}

/// vanilla: `Mth.square(float)`.
#[inline(always)]
pub fn square_f(x: f32) -> f32 {
    x * x
}

/// vanilla: `Mth.cube(float)`.
#[inline(always)]
pub fn cube_f(x: f32) -> f32 {
    x * x * x
}

/// vanilla: `Mth.sqrt(float)` = `(float) Math.sqrt(x)`.
#[inline(always)]
pub fn sqrt_f(x: f32) -> f32 {
    (x as f64).sqrt() as f32
}

/// vanilla: `Mth.quantize(double, int)`.
#[inline]
pub fn quantize(value: f64, resolution: i32) -> i32 {
    floor(value / resolution as f64).wrapping_mul(resolution)
}

/// Java `Math.signum(float)`.
#[inline]
pub fn signum_f(x: f32) -> f32 {
    if x.is_nan() || x == 0.0 { x } else if x > 0.0 { 1.0 } else { -1.0 }
}

/// Java `Math.round(float)` (exact JDK algorithm, ties toward positive infinity).
pub fn round_f(a: f32) -> i32 {
    const SIGNIFICAND_WIDTH: i32 = 24;
    const EXP_BIAS: i32 = 127;
    const EXP_BIT_MASK: i32 = 0x7F80_0000;
    const SIGNIF_BIT_MASK: i32 = 0x007F_FFFF;
    let int_bits = a.to_bits() as i32;
    let biased_exp = (int_bits & EXP_BIT_MASK) >> (SIGNIFICAND_WIDTH - 1);
    let shift = (SIGNIFICAND_WIDTH - 2 + EXP_BIAS) - biased_exp;
    if (shift & -32) == 0 {
        let mut r = (int_bits & SIGNIF_BIT_MASK) | (SIGNIF_BIT_MASK + 1);
        if int_bits < 0 {
            r = -r;
        }
        ((r >> shift) + 1) >> 1
    } else {
        a as i32
    }
}

/// vanilla: `Mth.getSeed(int, int, int)`.
#[inline]
pub fn get_seed(x: i32, y: i32, z: i32) -> i64 {
    let seed = (x.wrapping_mul(3129871) as i64) ^ (z as i64).wrapping_mul(116129781) ^ (y as i64);
    seed.wrapping_mul(seed)
        .wrapping_mul(42317861)
        .wrapping_add(seed.wrapping_mul(11))
        >> 16
}

/// vanilla: `BlockPos.asLong` (26/12/26 bit packing).
#[inline(always)]
pub fn block_pos_as_long(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FF_FFFF) << 38) | ((z as i64 & 0x3FF_FFFF) << 12) | (y as i64 & 0xFFF)
}

/// vanilla: `BlockPos.getX(long)`.
#[inline(always)]
pub fn block_pos_x(v: i64) -> i32 {
    (v >> 38) as i32
}

/// vanilla: `BlockPos.getY(long)`.
#[inline(always)]
pub fn block_pos_y(v: i64) -> i32 {
    ((v << 52) >> 52) as i32
}

/// vanilla: `BlockPos.getZ(long)`.
#[inline(always)]
pub fn block_pos_z(v: i64) -> i32 {
    ((v << 26) >> 38) as i32
}

/// vanilla: `ChunkPos.pack(int, int)`.
#[inline(always)]
pub fn chunk_pos_pack(x: i32, z: i32) -> i64 {
    (x as i64 & 0xFFFF_FFFF) | ((z as i64 & 0xFFFF_FFFF) << 32)
}

/// vanilla: `Mth.binarySearch(from, to, condition)`: first index in `[from, to)` where the
/// predicate holds (assuming it is monotone), or `to`.
#[inline]
pub fn binary_search(mut from: i32, to: i32, mut condition: impl FnMut(i32) -> bool) -> i32 {
    let mut len = to - from;
    while len > 0 {
        let half = len / 2;
        let middle = from + half;
        if condition(middle) {
            len = half;
        } else {
            from = middle + 1;
            len -= half + 1;
        }
    }
    from
}

/// vanilla: `QuartPos.fromBlock`.
#[inline(always)]
pub fn quart_from_block(v: i32) -> i32 {
    v >> 2
}

/// vanilla: `QuartPos.toBlock`.
#[inline(always)]
pub fn quart_to_block(v: i32) -> i32 {
    v << 2
}

/// vanilla: `LinearCongruentialGenerator.next`.
#[inline(always)]
pub fn lcg_next(rval: i64, c: i64) -> i64 {
    rval.wrapping_mul(
        rval.wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407),
    )
    .wrapping_add(c)
}

/// Java `DoubleStream.sum()` (Kahan-compensated, JDK 18+ `computeFinalSum`).
pub fn java_double_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut sum, mut comp, mut simple) = (0.0f64, 0.0f64, 0.0f64);
    for x in values {
        let tmp = x - comp;
        let velvel = sum + tmp;
        comp = (velvel - sum) - tmp;
        sum = velvel;
        simple += x;
    }
    let tmp = sum - comp;
    if tmp.is_nan() && simple.is_infinite() { simple } else { tmp }
}

/// Java `String.hashCode()` over UTF-16 code units.
pub fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_div_mod_match_java() {
        assert_eq!(floor_div(-7, 4), -2);
        assert_eq!(floor_mod(-7, 4), 1);
        assert_eq!(floor_div(7, -4), -2);
        assert_eq!(floor_mod(7, -4), -1);
        assert_eq!(floor_div(-8, 4), -2);
        assert_eq!(floor_mod(-8, 4), 0);
    }

    #[test]
    fn min_max_signed_zero_and_nan() {
        assert_eq!(min_f(0.0, -0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(min_f(-0.0, 0.0).to_bits(), (-0.0f32).to_bits());
        assert_eq!(max_f(-0.0, 0.0).to_bits(), 0.0f32.to_bits());
        assert!(min_f(f32::NAN, 1.0).is_nan());
        assert!(min_f(1.0, f32::NAN).is_nan());
        assert!(max_f(1.0, f32::NAN).is_nan());
    }

    #[test]
    fn java_round() {
        assert_eq!(round_f(0.5), 1);
        assert_eq!(round_f(-0.5), 0);
        assert_eq!(round_f(0.49999997), 0);
        assert_eq!(round_f(-2.5), -2);
        assert_eq!(round_f(2.5), 3);
        assert_eq!(round_f(f32::NAN), 0);
        assert_eq!(round_f(1e20), i32::MAX);
        assert_eq!(round_f(-1e20), i32::MIN);
    }

    #[test]
    fn block_pos_roundtrip() {
        for &(x, y, z) in &[(0, 0, 0), (-1, -64, 1), (29_999_999, 2031, -29_999_999)] {
            let l = block_pos_as_long(x, y, z);
            assert_eq!((block_pos_x(l), block_pos_y(l), block_pos_z(l)), (x, y, z));
        }
    }

    #[test]
    fn string_hash() {
        assert_eq!(java_string_hash(""), 0);
        assert_eq!(java_string_hash("hello world"), 1794106052);
    }
}
