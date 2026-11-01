//! JSON -> NBT conversion that follows the vanilla *network* codecs of the synchronized
//! registries (`RegistryDataLoader.SYNCHRONIZED_REGISTRIES`, encoded with `NbtOps` through
//! `RegistrySynchronization.packRegistry`).
//!
//! A [`C`] value describes one DFU codec; [`encode`] mirrors the decode (JSON) + encode (NBT) round
//! trip: numbers get the codec's tag type, `optionalFieldOf(.., default)` fields equal to their
//! default are omitted, unknown JSON fields are dropped, identifiers are normalized, compact
//! lists collapse, text components use `ComponentSerialization`.
//! Differentially verified against the official server (see `tests/netcodec.rs`).
use crate::data::{Error, Result};
use mc_nbt::{Compound, List, Tag};
use serde_json::Value;

mod attributes;
mod defs;
mod enchant;
mod text;
pub use defs::{codec_for, network_codec};
pub use text::encode_component;

pub(crate) fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error(msg.into()))
}

/// One codec. Cheap to build; recursion goes through [`C::Lazy`].
#[derive(Clone)]
pub enum C {
    Bool,
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    IntRange(i32, i32),
    FloatMin { min: f32, inclusive: bool },
    Str,
    /// `Identifier.CODEC`: normalized `namespace:path`.
    Id,
    /// `ComponentSerialization.CODEC`
    Text,
    /// String restricted to the listed values (`StringRepresentable` enums).
    Enum(&'static [&'static str]),
    Rec(Vec<F>),
    /// `listOf()`
    List(Box<C>),
    /// `ExtraCodecs.compactListCodec`: a one-element list is written as the bare element.
    Compact(Box<C>),
    /// Registry holder: an id (string) or an inline definition encoded with the inner codec.
    Holder(Option<Box<C>>),
    /// `HolderSet`: `#tag`, a bare id or a list of ids.
    HolderSet,
    /// `Codec.dispatch("<key>", ..)`: the variant's record fields are merged next to the key.
    Dispatch(&'static str, fn(&str) -> Option<C>),
    Lazy(fn() -> C),
    /// `Codec.unboundedMap(Identifier/String keys, value)`
    Map(Box<C>),
    /// `Codec.either`: first alternative that encodes wins.
    Either(Vec<C>),
    /// Custom conversion for codecs that need bespoke handling.
    Custom(fn(&Value) -> Result<Tag>),
}

/// Field presence rules.
#[derive(Clone)]
pub enum M {
    Required,
    /// `optionalFieldOf(name)` with `Optional` value: absent -> omitted.
    Optional,
    /// `optionalFieldOf(name, default)`: omitted when equal to the default.
    Default(Value),
    /// `ExtraCodecs.optionalAlwaysPresentFieldOf`: written even when default.
    Always(Value),
    /// Like `Default`, but compares the decoded *source* with the default (for codecs whose
    /// encoder transforms the value, e.g. `EnvironmentAttributeMap.NETWORK_CODEC` filtering).
    DefaultSource(Value),
}

#[derive(Clone)]
pub struct F {
    pub name: &'static str,
    pub c: C,
    pub m: M,
}

pub fn req(name: &'static str, c: C) -> F {
    F { name, c, m: M::Required }
}
pub fn opt(name: &'static str, c: C) -> F {
    F { name, c, m: M::Optional }
}
pub fn def(name: &'static str, c: C, d: Value) -> F {
    F { name, c, m: M::Default(d) }
}
pub fn default_source(name: &'static str, c: C, d: Value) -> F {
    F { name, c, m: M::DefaultSource(d) }
}
pub fn always(name: &'static str, c: C, d: Value) -> F {
    F { name, c, m: M::Always(d) }
}
pub fn list(c: C) -> C {
    C::List(Box::new(c))
}
pub fn compact(c: C) -> C {
    C::Compact(Box::new(c))
}
pub fn map(c: C) -> C {
    C::Map(Box::new(c))
}
pub fn holder() -> C {
    C::Holder(None)
}
pub fn holder_or(c: C) -> C {
    C::Holder(Some(Box::new(c)))
}

pub fn normalize_id(s: &str) -> Result<String> {
    let (ns, path) = match s.split_once(':') {
        Some((n, p)) => (if n.is_empty() { "minecraft" } else { n }, p),
        None => ("minecraft", s),
    };
    let ns_ok = !ns.is_empty() && ns.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
    let path_ok = !path.is_empty()
        && path.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'));
    if ns_ok && path_ok {
        Ok(format!("{ns}:{path}"))
    } else {
        err(format!("invalid identifier {s:?}"))
    }
}

fn num(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| Error("number out of range".into())),
        // DFU/JsonOps: booleans are not numbers, but a numeric string is not accepted either
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        _ => err(format!("expected number, found {v}")),
    }
}

fn to_i64(v: &Value) -> Result<i64> {
    if let Value::Number(n) = v {
        if let Some(i) = n.as_i64() {
            return Ok(i);
        }
        if let Some(u) = n.as_u64() {
            return Ok(u as i64);
        }
    }
    // Java Number.longValue(): truncation toward zero, saturating for doubles
    Ok(num(v)? as i64)
}

fn to_i32(v: &Value) -> Result<i32> {
    // Number.intValue(): for integral JSON values this wraps like (int)long; doubles saturate
    if let Value::Number(n) = v
        && let Some(i) = n.as_i64() {
            return Ok(i as i32);
        }
    Ok(num(v)? as i32)
}

fn bool_of(v: &Value) -> Result<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        // NbtOps/JsonOps accept numbers as booleans (`!= 0`)
        Value::Number(_) => Ok(num(v)? != 0.0),
        _ => err(format!("expected boolean, found {v}")),
    }
}

fn string_of(v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        _ => err(format!("expected string, found {v}")),
    }
}

/// Encode `v` with codec `c`.
pub fn encode(c: &C, v: &Value) -> Result<Tag> {
    Ok(match c {
        C::Bool => Tag::Byte(bool_of(v)? as i8),
        C::Byte => Tag::Byte(to_i32(v)? as i8),
        C::Short => Tag::Short(to_i32(v)? as i16),
        C::Int => Tag::Int(to_i32(v)?),
        C::Long => Tag::Long(to_i64(v)?),
        C::Float => Tag::Float(num(v)? as f32),
        C::Double => Tag::Double(num(v)?),
        C::IntRange(lo, hi) => {
            let n = to_i32(v)?;
            if n < *lo || n > *hi {
                return err(format!("value {n} outside {lo}..={hi}"));
            }
            Tag::Int(n)
        }
        C::FloatMin { min, inclusive } => {
            let f = num(v)? as f32;
            if f < *min || (!*inclusive && f <= *min) {
                return err(format!("float {f} below minimum {min}"));
            }
            Tag::Float(f)
        }
        C::Str => Tag::String(string_of(v)?),
        C::Id => Tag::String(normalize_id(&string_of(v)?)?),
        C::Text => text::encode_component(v)?,
        C::Enum(allowed) => {
            let s = string_of(v)?;
            if !allowed.contains(&s.as_str()) {
                return err(format!("{s:?} is not one of {allowed:?}"));
            }
            Tag::String(s)
        }
        C::Rec(fields) => Tag::Compound(encode_fields(fields, v)?),
        C::List(inner) => {
            // JsonOps lists only; a bare value is not a list for plain listOf()
            let arr = v.as_array().ok_or_else(|| Error(format!("expected list, found {v}")))?;
            list_tag(arr.iter().map(|e| encode(inner, e)).collect::<Result<Vec<_>>>()?)
        }
        C::Compact(inner) => match v {
            Value::Array(arr) if arr.len() != 1 => {
                list_tag(arr.iter().map(|e| encode(inner, e)).collect::<Result<Vec<_>>>()?)
            }
            Value::Array(arr) => encode(inner, &arr[0])?,
            other => encode(inner, other)?,
        },
        C::Holder(direct) => match (v, direct) {
            (Value::String(s), _) => Tag::String(normalize_id(s)?),
            (Value::Object(_), Some(d)) => encode(d, v)?,
            _ => return err("holder must be an id or an inline definition"),
        },
        C::HolderSet => match v {
            Value::String(s) => match s.strip_prefix('#') {
                Some(t) => Tag::String(format!("#{}", normalize_id(t)?)),
                None => Tag::String(normalize_id(s)?),
            },
            Value::Array(arr) => {
                let ids = arr
                    .iter()
                    .map(|e| match e {
                        Value::String(s) => normalize_id(s),
                        _ => err("holder set elements must be ids"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                match <[String; 1]>::try_from(ids) {
                    Ok([one]) => Tag::String(one),
                    Err(ids) => list_tag(ids.into_iter().map(Tag::String).collect()),
                }
            }
            _ => return err("holder set must be a string or list"),
        },
        C::Dispatch(key, table) => {
            let o = v.as_object().ok_or_else(|| Error("dispatch value must be an object".into()))?;
            let ty = o.get(*key).and_then(Value::as_str).ok_or_else(|| Error(format!("missing {key}")))?;
            let ty = normalize_id(ty)?;
            let variant = table(&ty).ok_or_else(|| Error(format!("unknown {key} {ty}")))?;
            let mut out = match &variant {
                C::Rec(fields) => encode_fields(fields, v)?,
                C::Custom(f) => match f(v)? {
                    Tag::Compound(c) => c,
                    _ => return err("custom variant must produce a compound"),
                },
                other => match encode(other, v)? {
                    Tag::Compound(c) => c,
                    _ => return err("dispatch variant must be a record"),
                },
            };
            out.insert((*key).to_string(), Tag::String(ty));
            Tag::Compound(out)
        }
        C::Lazy(f) => encode(&f(), v)?,
        C::Map(inner) => {
            let o = v.as_object().ok_or_else(|| Error("expected map".into()))?;
            let mut out = Compound::new();
            for (k, e) in o {
                out.insert(k.clone(), encode(inner, e)?);
            }
            Tag::Compound(out)
        }
        C::Either(alts) => {
            let mut last = Error("no alternative".into());
            for a in alts {
                match encode(a, v) {
                    Ok(t) => return Ok(t),
                    Err(e) => last = e,
                }
            }
            return Err(last);
        }
        C::Custom(f) => f(v)?,
    })
}

/// Encode the record fields of `v` (a JSON object) into a compound.
pub fn encode_fields(fields: &[F], v: &Value) -> Result<Compound> {
    let o = v.as_object().ok_or_else(|| Error(format!("expected object, found {v}")))?;
    let mut out = Compound::new();
    for f in fields {
        let present = o.get(f.name).filter(|x| !x.is_null());
        match (&f.m, present) {
            (M::Required, None) => return err(format!("missing required field {}", f.name)),
            (M::Required, Some(x)) | (M::Optional, Some(x)) => {
                out.insert(f.name.to_string(), encode(&f.c, x).map_err(|e| Error(format!("{}: {}", f.name, e.0)))?);
            }
            (M::Optional, None) => {}
            (M::Default(d), x) => {
                let t = encode(&f.c, x.unwrap_or(d)).map_err(|e| Error(format!("{}: {}", f.name, e.0)))?;
                let dt = encode(&f.c, d)?;
                if t != dt {
                    out.insert(f.name.to_string(), t);
                }
            }
            (M::DefaultSource(d), Some(x)) if x != d => {
                out.insert(f.name.to_string(), encode(&f.c, x).map_err(|e| Error(format!("{}: {}", f.name, e.0)))?);
            }
            (M::DefaultSource(_), _) => {}
            (M::Always(d), x) => {
                out.insert(
                    f.name.to_string(),
                    encode(&f.c, x.unwrap_or(d)).map_err(|e| Error(format!("{}: {}", f.name, e.0)))?,
                );
            }
        }
    }
    Ok(out)
}

/// `JsonOps.convertTo(NbtOps, json)`: booleans -> byte, integral numbers narrow to
/// byte/short/int/long, other numbers become float when exactly representable else double,
/// lists use `NbtOps.createList` (mixed element types are wrapped).
pub fn json_to_nbt(v: &Value) -> Result<Tag> {
    Ok(match v {
        Value::Null => return err("null in NBT"),
        Value::Bool(b) => Tag::Byte(*b as i8),
        Value::String(s) => Tag::String(s.clone()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                narrow_long(i)
            } else if let Some(u) = n.as_u64() {
                // above i64::MAX: BigDecimal.longValueExact fails -> double
                Tag::Double(u as f64)
            } else {
                let d = n.as_f64().unwrap_or(0.0);
                if d.fract() == 0.0 && d.abs() < 9.223_372_036_854_776e18 {
                    narrow_long(d as i64)
                } else if (d as f32) as f64 == d {
                    Tag::Float(d as f32)
                } else {
                    Tag::Double(d)
                }
            }
        }
        Value::Array(a) => list_tag(a.iter().map(json_to_nbt).collect::<Result<Vec<_>>>()?),
        Value::Object(o) => {
            let mut c = Compound::new();
            for (k, e) in o {
                c.insert(k.clone(), json_to_nbt(e)?);
            }
            Tag::Compound(c)
        }
    })
}
fn narrow_long(l: i64) -> Tag {
    if (l as i8) as i64 == l {
        Tag::Byte(l as i8)
    } else if (l as i16) as i64 == l {
        Tag::Short(l as i16)
    } else if (l as i32) as i64 == l {
        Tag::Int(l as i32)
    } else {
        Tag::Long(l)
    }
}

/// Build an NBT list tag with the common element type (`ListTag` rules; mixed types become a
/// list of single-element-wrapped compounds only in `NbtOps.createList`, which vanilla codecs
/// never trigger for homogeneous data).
pub(crate) fn list_tag(items: Vec<Tag>) -> Tag {
    Tag::List(List::from_tags(items))
}
