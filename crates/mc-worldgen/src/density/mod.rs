//! Density functions: parsed AST (`Df`), the vanilla optimizer/compiler
//! (`DensityFunctionCompiler`), and the compiled sampler program with exact
//! point (`sampleValue`) and volume (`sampleVolume`) semantics.

pub mod compile;
pub mod context;
pub mod parse;
pub mod sampler;
pub mod spline;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::noise::NormalNoiseDef;
pub use context::{ContextSampler, SamplerContext};
pub use sampler::{NodeId, Program};

pub const AXIS_X: u8 = 1;
pub const AXIS_Y: u8 = 2;
pub const AXIS_Z: u8 = 4;
pub const ALL_AXES: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn bits(self) -> u8 {
        match self {
            Axis::X => AXIS_X,
            Axis::Y => AXIS_Y,
            Axis::Z => AXIS_Z,
        }
    }
    #[inline(always)]
    pub fn choose(self, x: i32, y: i32, z: i32) -> i32 {
        match self {
            Axis::X => x,
            Axis::Y => y,
            Axis::Z => z,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tiling {
    ClampToEdge,
    Repeat,
    MirroredRepeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Metric {
    Euclidean,
    EuclideanSquared,
    Manhattan,
    Chebyshev,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    Abs,
    Square,
    Cube,
    Sqrt,
    HalfNegative,
    QuarterNegative,
    Reciprocal,
    Negate,
    Squeeze,
    Log,
    Sign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundOp {
    Floor,
    Round,
    Ceil,
    Truncate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimpleKind {
    BlendAlpha,
    BlendOffset,
    Beardifier,
}

/// A float compared like Java record components (`Float.compare(a, b) == 0`).
#[derive(Clone, Copy, Debug)]
pub struct F32(pub f32);
impl PartialEq for F32 {
    fn eq(&self, o: &Self) -> bool {
        canon32(self.0) == canon32(o.0)
    }
}
impl Eq for F32 {}
impl Hash for F32 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        canon32(self.0).hash(h)
    }
}
fn canon32(v: f32) -> u32 {
    if v.is_nan() { 0x7fc0_0000 } else { v.to_bits() }
}

/// A double compared like Java record components (`Double.compare(a, b) == 0`).
#[derive(Clone, Copy, Debug)]
pub struct F64(pub f64);
impl PartialEq for F64 {
    fn eq(&self, o: &Self) -> bool {
        canon64(self.0) == canon64(o.0)
    }
}
impl Eq for F64 {}
impl Hash for F64 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        canon64(self.0).hash(h)
    }
}
fn canon64(v: f64) -> u64 {
    if v.is_nan() { 0x7ff8_0000_0000_0000 } else { v.to_bits() }
}

/// A registry noise reference (`Holder<NormalNoise>`); equality by key like `Holder.Reference`.
#[derive(Clone, Debug)]
pub struct NoiseRef {
    pub key: Arc<str>,
    pub def: Arc<NormalNoiseDef>,
}
impl PartialEq for NoiseRef {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
    }
}
impl Eq for NoiseRef {}
impl Hash for NoiseRef {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.key.hash(h)
    }
}

/// A density-function registry reference (`DensityFunctions.HolderHolder`).
#[derive(Clone, Debug)]
pub struct DfRef {
    pub key: Arc<str>,
    pub value: Arc<Df>,
}
impl PartialEq for DfRef {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
    }
}
impl Eq for DfRef {}
impl Hash for DfRef {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.key.hash(h)
    }
}

/// The optimizer's `DensityFunctionCompiler.PreparedCache`; equal iff same cache id.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub id: u32,
    pub range: crate::interval::Interval,
    pub axes: u8,
    pub node: NodeId,
}
impl PartialEq for Prepared {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl Eq for Prepared {}
impl Hash for Prepared {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.id.hash(h)
    }
}

pub type DfArc = Arc<Df>;

/// Parsed density function (mirrors the vanilla `DensityFunction` record types).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Df {
    Constant(F32),
    Ref(DfRef),
    Noise { noise: NoiseRef, xz_scale: F64, y_scale: F64, shift_x: DfArc, shift_y: DfArc, shift_z: DfArc },
    EndIslands,
    DistanceToPoint { point: [i32; 3], metric: Metric },
    Gradient { axis: Axis, tiling: Tiling, from: i32, to: i32, from_value: F32, to_value: F32 },
    ShiftA(NoiseRef),
    ShiftB(NoiseRef),
    Shift(NoiseRef),
    Unary(UnaryOp, DfArc),
    Round(RoundOp, DfArc, DfArc),
    Binary(BinaryOp, DfArc, DfArc),
    Pow(DfArc, DfArc),
    Spline(Arc<spline::SplineDef>),
    Lerp(DfArc, DfArc, DfArc),
    Clamp(DfArc, F32, F32),
    RangeChoice { input: DfArc, min_inclusive: F32, max_exclusive: F32, in_range: DfArc, out_of_range: DfArc },
    IntervalSelect { input: DfArc, thresholds: Vec<F32>, functions: Vec<DfArc> },
    Cache(DfArc),
    BlendDensity(DfArc),
    Interpolated { input: DfArc, cell_xz: i32, cell_y: i32 },
    Slice { axis: Axis, coordinate: i32, input: DfArc },
    FindTopSurface { density: DfArc, upper_bound: DfArc, lower_bound: i32, cell_height: i32 },
    OldBlendedNoise { xz_scale: F64, y_scale: F64, xz_factor: F64, y_factor: F64, smear: F64 },
    Simple(SimpleKind),
    Prepared(Prepared),
}

impl Df {
    pub fn constant(v: f32) -> DfArc {
        Arc::new(Df::Constant(F32(v)))
    }
    pub fn as_constant(&self) -> Option<f32> {
        match self {
            Df::Constant(v) => Some(v.0),
            _ => None,
        }
    }
    /// `DensityFunctions.zero()` equality (`ConstantFunction(0.0F)`).
    pub fn is_zero(&self) -> bool {
        matches!(self, Df::Constant(v) if *v == F32(0.0))
    }
}

/// Error type for parsing/compiling density functions and settings.
#[derive(Debug, Clone)]
pub struct DfError(pub String);

impl std::fmt::Display for DfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DfError {}

impl From<crate::interval::IntervalError> for DfError {
    fn from(e: crate::interval::IntervalError) -> Self {
        DfError(e.0)
    }
}
impl From<String> for DfError {
    fn from(e: String) -> Self {
        DfError(e)
    }
}
