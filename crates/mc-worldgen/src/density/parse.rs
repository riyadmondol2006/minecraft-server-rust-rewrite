//! JSON decoding of worldgen data (density functions, noises) through `ResourceSource`,
//! mirroring the vanilla codecs (field names, defaults, ranges).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use mc_registry::ResourceSource;
use serde_json::Value;

use super::spline::SplineDef;
use super::*;
use crate::noise::{NormalNoiseDef, Normalization};

/// Adds the default `minecraft:` namespace (vanilla `Identifier.parse`).
pub fn normalize_id(name: &str) -> String {
    if name.contains(':') { name.to_string() } else { format!("minecraft:{name}") }
}

fn split_id(name: &str) -> (&str, &str) {
    match name.split_once(':') {
        Some((ns, p)) => (ns, p),
        None => ("minecraft", name),
    }
}

fn valid_id(name: &str) -> bool {
    let (ns, p) = split_id(name);
    !ns.is_empty()
        && !p.is_empty()
        && ns.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'))
        && p.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'))
        && !p.split('/').any(|s| s == ".." || s == ".")
}

/// Lazily loads and caches worldgen registry entries from a resource source.
pub struct Loader<'a> {
    src: &'a dyn ResourceSource,
    dfs: RefCell<HashMap<String, DfArc>>,
    noises: RefCell<HashMap<String, Arc<NormalNoiseDef>>>,
    loading: RefCell<Vec<String>>,
}

pub type PResult<T> = Result<T, DfError>;

fn err<T>(msg: impl Into<String>) -> PResult<T> {
    Err(DfError(msg.into()))
}

impl<'a> Loader<'a> {
    pub fn new(src: &'a dyn ResourceSource) -> Self {
        Loader { src, dfs: RefCell::default(), noises: RefCell::default(), loading: RefCell::default() }
    }

    pub fn source(&self) -> &'a dyn ResourceSource {
        self.src
    }

    /// Reads `data/<ns>/<dir>/<path>.json`.
    pub fn read_json(&self, dir: &str, name: &str) -> PResult<Value> {
        let id = normalize_id(name);
        if !valid_id(&id) {
            return err(format!("invalid resource id '{name}'"));
        }
        let (ns, p) = split_id(&id);
        let path = format!("data/{ns}/{dir}/{p}.json");
        let bytes = self.src.read(&path).ok_or_else(|| DfError(format!("missing resource {path}")))?;
        if bytes.len() > 64 * 1024 * 1024 {
            return err(format!("resource {path} too large"));
        }
        serde_json::from_slice(&bytes).map_err(|e| DfError(format!("{path}: {e}")))
    }

    /// `minecraft:worldgen/noise` entry.
    pub fn noise(&self, name: &str) -> PResult<Arc<NormalNoiseDef>> {
        let id = normalize_id(name);
        if let Some(n) = self.noises.borrow().get(&id) {
            return Ok(n.clone());
        }
        let v = self.read_json("worldgen/noise", &id)?;
        let def = Arc::new(parse_noise(&v).map_err(|e| DfError(format!("noise {id}: {}", e.0)))?);
        self.noises.borrow_mut().insert(id, def.clone());
        Ok(def)
    }

    fn noise_ref(&self, v: &Value) -> PResult<NoiseRef> {
        match v {
            Value::String(s) => {
                let key = normalize_id(s);
                Ok(NoiseRef { def: self.noise(&key)?, key: key.into() })
            }
            // vanilla throws when compiling an unregistered (inline) noise holder.
            Value::Object(_) => err("unsupported: inline noise definitions (vanilla requires registry noises)"),
            _ => err("expected noise reference"),
        }
    }

    /// `minecraft:worldgen/density_function` entry.
    pub fn density_function(&self, name: &str) -> PResult<DfArc> {
        let id = normalize_id(name);
        if let Some(d) = self.dfs.borrow().get(&id) {
            return Ok(d.clone());
        }
        if self.loading.borrow().contains(&id) {
            return err(format!("density function reference cycle through {id}"));
        }
        if self.loading.borrow().len() > 256 {
            return err("density function references nested too deeply");
        }
        self.loading.borrow_mut().push(id.clone());
        let r = self
            .read_json("worldgen/density_function", &id)
            .and_then(|v| self.parse_df(&v, 0))
            .map_err(|e| DfError(format!("density function {id}: {}", e.0)));
        self.loading.borrow_mut().pop();
        let d = r?;
        self.dfs.borrow_mut().insert(id, d.clone());
        Ok(d)
    }

    /// vanilla: `DensityFunction.CODEC` (number | registry reference | typed object).
    pub fn parse_df(&self, v: &Value, depth: u32) -> PResult<DfArc> {
        if depth > 512 {
            return err("density function nested too deeply");
        }
        match v {
            Value::Number(_) => Ok(Df::constant(noise_value(v)?)),
            Value::String(s) => {
                let key = normalize_id(s);
                let value = self.density_function(&key)?;
                Ok(Arc::new(Df::Ref(DfRef { key: key.into(), value })))
            }
            Value::Object(o) => {
                let ty = o.get("type").and_then(|t| t.as_str()).ok_or_else(|| DfError("missing type".into()))?;
                let ty = normalize_id(ty);
                let ty = ty.strip_prefix("minecraft:").unwrap_or(&ty).to_string();
                self.parse_typed(&ty, v, depth)
            }
            _ => err("expected density function"),
        }
    }

    fn child(&self, v: &Value, key: &str, depth: u32) -> PResult<DfArc> {
        let c = v.get(key).ok_or_else(|| DfError(format!("missing field '{key}'")))?;
        self.parse_df(c, depth + 1)
    }

    fn opt_child(&self, v: &Value, key: &str, depth: u32, default: DfArc) -> PResult<DfArc> {
        match v.get(key) {
            Some(c) => self.parse_df(c, depth + 1),
            None => Ok(default),
        }
    }

    fn parse_typed(&self, ty: &str, v: &Value, depth: u32) -> PResult<DfArc> {
        let unary = |op| -> PResult<DfArc> { Ok(Arc::new(Df::Unary(op, self.child(v, "input", depth)?))) };
        let binary = |op| -> PResult<DfArc> {
            Ok(Arc::new(Df::Binary(op, self.child(v, "left", depth)?, self.child(v, "right", depth)?)))
        };
        let round = |op| -> PResult<DfArc> {
            Ok(Arc::new(Df::Round(op, self.child(v, "input", depth)?, self.opt_child(v, "multiple", depth, Df::constant(1.0))?)))
        };
        Ok(match ty {
            "constant" => Df::constant(noise_value(field(v, "value")?)?),
            "blend_alpha" => Arc::new(Df::Simple(SimpleKind::BlendAlpha)),
            "blend_offset" => Arc::new(Df::Simple(SimpleKind::BlendOffset)),
            "beardifier" => Arc::new(Df::Simple(SimpleKind::Beardifier)),
            "noise" => Arc::new(Df::Noise {
                noise: self.noise_ref(field(v, "noise")?)?,
                xz_scale: F64(f64_field(v, "xz_scale")?),
                y_scale: F64(f64_field(v, "y_scale")?),
                shift_x: self.opt_child(v, "shift_x", depth, Df::constant(0.0))?,
                shift_y: self.opt_child(v, "shift_y", depth, Df::constant(0.0))?,
                shift_z: self.opt_child(v, "shift_z", depth, Df::constant(0.0))?,
            }),
            "end_outer_islands" => Arc::new(Df::EndIslands),
            "distance_to_point" => {
                let p = field(v, "point")?.as_array().ok_or_else(|| DfError("point must be a list".into()))?;
                if p.len() != 3 {
                    return err("point must have 3 elements");
                }
                let mut point = [0i32; 3];
                for (i, e) in p.iter().enumerate() {
                    point[i] = int_value(e)?;
                }
                let metric = match str_field(v, "metric")? {
                    "euclidean" => Metric::Euclidean,
                    "euclidean_squared" => Metric::EuclideanSquared,
                    "manhattan" => Metric::Manhattan,
                    "chebyshev" => Metric::Chebyshev,
                    m => return err(format!("unknown metric {m}")),
                };
                Arc::new(Df::DistanceToPoint { point, metric })
            }
            "gradient" => {
                let axis = parse_axis(str_field(v, "axis")?)?;
                let tiling = match v.get("tiling").and_then(|t| t.as_str()) {
                    None => Tiling::ClampToEdge,
                    Some("clamp_to_edge") => Tiling::ClampToEdge,
                    Some("repeat") => Tiling::Repeat,
                    Some("mirrored_repeat") => Tiling::MirroredRepeat,
                    Some(t) => return err(format!("unknown tiling {t}")),
                };
                let from = int_value(field(v, "from_coordinate")?)?;
                let to = int_value(field(v, "to_coordinate")?)?;
                if from == to {
                    return err("from_coordinate cannot be equal to to_coordinate");
                }
                Arc::new(Df::Gradient {
                    axis,
                    tiling,
                    from,
                    to,
                    from_value: F32(noise_value(field(v, "from_value")?)?),
                    to_value: F32(noise_value(field(v, "to_value")?)?),
                })
            }
            "shift_a" => Arc::new(Df::ShiftA(self.noise_ref(field(v, "noise")?)?)),
            "shift_b" => Arc::new(Df::ShiftB(self.noise_ref(field(v, "noise")?)?)),
            "shift" => Arc::new(Df::Shift(self.noise_ref(field(v, "noise")?)?)),
            "abs" => unary(UnaryOp::Abs)?,
            "square" => unary(UnaryOp::Square)?,
            "cube" => unary(UnaryOp::Cube)?,
            "sqrt" => unary(UnaryOp::Sqrt)?,
            "half_negative" => unary(UnaryOp::HalfNegative)?,
            "quarter_negative" => unary(UnaryOp::QuarterNegative)?,
            "reciprocal" => unary(UnaryOp::Reciprocal)?,
            "negate" => unary(UnaryOp::Negate)?,
            "squeeze" => unary(UnaryOp::Squeeze)?,
            "log" => unary(UnaryOp::Log)?,
            "sign" => unary(UnaryOp::Sign)?,
            "floor" => round(RoundOp::Floor)?,
            "round" => round(RoundOp::Round)?,
            "ceil" => round(RoundOp::Ceil)?,
            "truncate" => round(RoundOp::Truncate)?,
            "add" => binary(BinaryOp::Add)?,
            "sub" => binary(BinaryOp::Sub)?,
            "mul" => binary(BinaryOp::Mul)?,
            "div" => binary(BinaryOp::Div)?,
            "min" => binary(BinaryOp::Min)?,
            "max" => binary(BinaryOp::Max)?,
            "pow" => Arc::new(Df::Pow(self.child(v, "base", depth)?, self.child(v, "exponent", depth)?)),
            "spline" => Arc::new(Df::Spline(Arc::new(self.parse_spline(field(v, "spline")?, depth + 1)?))),
            "lerp" => Arc::new(Df::Lerp(
                self.child(v, "alpha", depth)?,
                self.child(v, "first", depth)?,
                self.child(v, "second", depth)?,
            )),
            "clamp" => {
                let min = noise_value(field(v, "min")?)?;
                let max = noise_value(field(v, "max")?)?;
                if max < min {
                    return err(format!("min ({min}) must be less than or equal to max ({max})"));
                }
                Arc::new(Df::Clamp(self.child(v, "input", depth)?, F32(min), F32(max)))
            }
            "range_choice" => Arc::new(Df::RangeChoice {
                input: self.child(v, "input", depth)?,
                min_inclusive: F32(noise_value(field(v, "min_inclusive")?)?),
                max_exclusive: F32(noise_value(field(v, "max_exclusive")?)?),
                in_range: self.child(v, "when_in_range", depth)?,
                out_of_range: self.child(v, "when_out_of_range", depth)?,
            }),
            "interval_select" => {
                let thresholds: Vec<F32> = field(v, "thresholds")?
                    .as_array()
                    .ok_or_else(|| DfError("thresholds must be a list".into()))?
                    .iter()
                    .map(|t| noise_value(t).map(F32))
                    .collect::<PResult<_>>()?;
                let fl = field(v, "functions")?.as_array().ok_or_else(|| DfError("functions must be a list".into()))?;
                if fl.len() < 2 {
                    return err("interval_select needs at least 2 functions");
                }
                let functions: Vec<DfArc> = fl.iter().map(|f| self.parse_df(f, depth + 1)).collect::<PResult<_>>()?;
                if thresholds.len() != functions.len() - 1 {
                    return err(format!(
                        "Expected {} thresholds for {} functions, but got {}",
                        functions.len() - 1,
                        functions.len(),
                        thresholds.len()
                    ));
                }
                if thresholds.windows(2).any(|w| w[0].0 > w[1].0) {
                    return err("Threshold values must be ordered from smallest to largest");
                }
                Arc::new(Df::IntervalSelect { input: self.child(v, "input", depth)?, thresholds, functions })
            }
            "cache" => Arc::new(Df::Cache(self.child(v, "input", depth)?)),
            "blend_density" => Arc::new(Df::BlendDensity(self.child(v, "input", depth)?)),
            "interpolated" => {
                let cell_xz = int_value(field(v, "cell_size_xz")?)?;
                let cell_y = int_value(field(v, "cell_size_y")?)?;
                if cell_xz <= 0 || cell_y <= 0 {
                    return err("cell sizes must be positive");
                }
                Arc::new(Df::Interpolated { input: self.child(v, "input", depth)?, cell_xz, cell_y })
            }
            "slice" => Arc::new(Df::Slice {
                axis: parse_axis(str_field(v, "axis")?)?,
                coordinate: int_value(field(v, "coordinate")?)?,
                input: self.child(v, "input", depth)?,
            }),
            "find_top_surface" => {
                let lower_bound = int_value(field(v, "lower_bound")?)?;
                if !(-4064..=4062).contains(&lower_bound) {
                    return err("lower_bound out of range");
                }
                let cell_height = int_value(field(v, "cell_height")?)?;
                if cell_height <= 0 {
                    return err("cell_height must be positive");
                }
                Arc::new(Df::FindTopSurface {
                    density: self.child(v, "density", depth)?,
                    upper_bound: self.child(v, "upper_bound", depth)?,
                    lower_bound,
                    cell_height,
                })
            }
            "old_blended_noise" => {
                let scale = |k: &str| -> PResult<F64> {
                    let d = f64_field(v, k)?;
                    if !(0.001..=1000.0).contains(&d) {
                        return err(format!("{k} out of range [0.001, 1000]"));
                    }
                    Ok(F64(d))
                };
                let smear = f64_field(v, "smear_scale_multiplier")?;
                if !(1.0..=8.0).contains(&smear) {
                    return err("smear_scale_multiplier out of range [1, 8]");
                }
                Arc::new(Df::OldBlendedNoise {
                    xz_scale: scale("xz_scale")?,
                    y_scale: scale("y_scale")?,
                    xz_factor: scale("xz_factor")?,
                    y_factor: scale("y_factor")?,
                    smear: F64(smear),
                })
            }
            other => return err(format!("unknown density function type minecraft:{other}")),
        })
    }

    /// vanilla: `CubicSpline.codec` (float constant | {coordinate, points:[{location,value,derivative}]}).
    fn parse_spline(&self, v: &Value, depth: u32) -> PResult<SplineDef> {
        if depth > 512 {
            return err("spline nested too deeply");
        }
        match v {
            Value::Number(_) => Ok(SplineDef::Constant(F32(float_value(v)?))),
            Value::Object(_) => {
                let coordinate = self.parse_df(field(v, "coordinate")?, depth + 1)?;
                let pts = field(v, "points")?.as_array().ok_or_else(|| DfError("points must be a list".into()))?;
                if pts.is_empty() {
                    return err("Cannot create a multipoint spline with no points");
                }
                let mut locations = Vec::with_capacity(pts.len());
                let mut values = Vec::with_capacity(pts.len());
                let mut derivatives = Vec::with_capacity(pts.len());
                for p in pts {
                    locations.push(float_value(field(p, "location")?)?);
                    values.push(self.parse_spline(field(p, "value")?, depth + 1)?);
                    derivatives.push(float_value(field(p, "derivative")?)?);
                }
                Ok(SplineDef::Multipoint {
                    coordinate,
                    locations: locations.into(),
                    values,
                    derivatives: derivatives.into(),
                })
            }
            _ => err("expected spline"),
        }
    }
}

/// vanilla: `NormalNoise.Parameters.CODEC`.
pub fn parse_noise(v: &Value) -> PResult<NormalNoiseDef> {
    let base_amplitude = match v.get("base_amplitude") {
        Some(x) => x.as_f64().ok_or_else(|| DfError("base_amplitude must be a number".into()))?,
        None => 1.0,
    };
    if !(9.999999747378752E-6..=1_000_000.0).contains(&base_amplitude) {
        return err("base_amplitude out of range");
    }
    let base_octave = int_value(field(v, "base_octave")?)?;
    let octave_count = match v.get("octave_count") {
        Some(x) => int_value(x)?,
        None => 1,
    };
    let normalize = match v.get("normalize") {
        None => Normalization::Enabled,
        Some(Value::Bool(true)) => Normalization::Enabled,
        Some(Value::Bool(false)) => Normalization::Disabled,
        Some(Value::String(s)) if s == "legacy" => Normalization::Legacy,
        Some(o) => return err(format!("Invalid normalization type: {o}")),
    };
    let mods = match v.get("amplitude_modifiers") {
        None => Vec::new(),
        Some(Value::Array(a)) => {
            if a.len() > 32 {
                return err("too many amplitude_modifiers");
            }
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let d = x.as_f64().ok_or_else(|| DfError("amplitude modifier must be a number".into()))?;
                if !(0.0..=1_000_000.0).contains(&d) {
                    return err("amplitude modifier out of range");
                }
                out.push(d);
            }
            out
        }
        Some(_) => return err("amplitude_modifiers must be a list"),
    };
    NormalNoiseDef::new(base_amplitude, base_octave, octave_count, normalize, mods).map_err(DfError)
}

pub fn field<'v>(v: &'v Value, key: &str) -> PResult<&'v Value> {
    v.get(key).ok_or_else(|| DfError(format!("missing field '{key}'")))
}

pub fn str_field<'v>(v: &'v Value, key: &str) -> PResult<&'v str> {
    field(v, key)?.as_str().ok_or_else(|| DfError(format!("field '{key}' must be a string")))
}

pub fn f64_field(v: &Value, key: &str) -> PResult<f64> {
    field(v, key)?.as_f64().ok_or_else(|| DfError(format!("field '{key}' must be a number")))
}

/// `Codec.FLOAT` (JSON number narrowed to float).
pub fn float_value(v: &Value) -> PResult<f32> {
    v.as_f64().map(|d| d as f32).ok_or_else(|| DfError("expected number".into()))
}

/// `DensityFunctions.NOISE_VALUE_CODEC` (float in [-1e6, 1e6]).
pub fn noise_value(v: &Value) -> PResult<f32> {
    let f = float_value(v)?;
    if !(-1_000_000.0..=1_000_000.0).contains(&f) {
        return err(format!("value {f} outside [-1000000, 1000000]"));
    }
    Ok(f)
}

/// `Codec.INT` (`Number.intValue()`).
pub fn int_value(v: &Value) -> PResult<i32> {
    if let Some(i) = v.as_i64() {
        return Ok(i as i32);
    }
    v.as_f64().map(|d| d as i32).ok_or_else(|| DfError("expected integer".into()))
}

fn parse_axis(s: &str) -> PResult<Axis> {
    match s {
        "x" => Ok(Axis::X),
        "y" => Ok(Axis::Y),
        "z" => Ok(Axis::Z),
        _ => err(format!("unknown axis {s}")),
    }
}
