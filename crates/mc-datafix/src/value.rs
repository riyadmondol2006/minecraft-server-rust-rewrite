//! In-memory NBT value with the semantics DataFixerUpper sees through `NbtOps` + `Dynamic`.
//!
//! Lists are heterogeneous like 26.3's `ListTag`: on conversion from [`mc_nbt::Tag`] the
//! `{"": value}` wrappers of mixed lists are unwrapped (vanilla `ListTag.addAndUnwrap`), and on
//! conversion back mixed lists are wrapped again (vanilla `ListTag.wrapIfNeeded`).

use indexmap::IndexMap;
use mc_nbt::{Compound, List, Tag};

pub type Map = IndexMap<String, Value>;

#[derive(Clone, Debug)]
pub enum Value {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(Vec<Value>),
    Compound(Map),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

/// A boxed Java number (`NumericTag.box()`), converted with Java's `Number` semantics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

/// Java `(int) double` / `(long) double`: truncate toward zero, NaN -> 0, saturating.
pub fn d2i(v: f64) -> i32 {
    v as i32 // Rust `as` matches Java's narrowing (saturating, NaN -> 0)
}
pub fn d2l(v: f64) -> i64 {
    v as i64
}

impl Number {
    pub fn int_value(self) -> i32 {
        match self {
            Number::Byte(v) => v as i32,
            Number::Short(v) => v as i32,
            Number::Int(v) => v,
            Number::Long(v) => v as i32,
            Number::Float(v) => d2i(v as f64),
            Number::Double(v) => d2i(v),
        }
    }
    pub fn long_value(self) -> i64 {
        match self {
            Number::Byte(v) => v as i64,
            Number::Short(v) => v as i64,
            Number::Int(v) => v as i64,
            Number::Long(v) => v,
            Number::Float(v) => d2l(v as f64),
            Number::Double(v) => d2l(v),
        }
    }
    pub fn byte_value(self) -> i8 {
        match self {
            Number::Float(v) => d2i(v as f64) as i8,
            Number::Double(v) => d2i(v) as i8,
            Number::Long(v) => v as i8,
            other => other.int_value() as i8,
        }
    }
    pub fn short_value(self) -> i16 {
        match self {
            Number::Float(v) => d2i(v as f64) as i16,
            Number::Double(v) => d2i(v) as i16,
            Number::Long(v) => v as i16,
            other => other.int_value() as i16,
        }
    }
    pub fn float_value(self) -> f32 {
        match self {
            Number::Byte(v) => v as f32,
            Number::Short(v) => v as f32,
            Number::Int(v) => v as f32,
            Number::Long(v) => v as f32,
            Number::Float(v) => v,
            Number::Double(v) => v as f32,
        }
    }
    pub fn double_value(self) -> f64 {
        match self {
            Number::Byte(v) => v as f64,
            Number::Short(v) => v as f64,
            Number::Int(v) => v as f64,
            Number::Long(v) => v as f64,
            Number::Float(v) => v as f64,
            Number::Double(v) => v,
        }
    }
}

impl Value {
    pub fn str(s: impl Into<String>) -> Value {
        Value::String(s.into())
    }
    pub fn empty_map() -> Value {
        Value::Compound(Map::new())
    }
    pub fn bool(b: bool) -> Value {
        Value::Byte(b as i8)
    }
    pub fn int_list(v: impl IntoIterator<Item = i32>) -> Value {
        Value::IntArray(v.into_iter().collect())
    }

    pub fn type_id(&self) -> u8 {
        match self {
            Value::Byte(_) => 1,
            Value::Short(_) => 2,
            Value::Int(_) => 3,
            Value::Long(_) => 4,
            Value::Float(_) => 5,
            Value::Double(_) => 6,
            Value::ByteArray(_) => 7,
            Value::String(_) => 8,
            Value::List(_) => 9,
            Value::Compound(_) => 10,
            Value::IntArray(_) => 11,
            Value::LongArray(_) => 12,
        }
    }

    /// `NbtOps.getNumberValue`.
    pub fn as_number(&self) -> Option<Number> {
        Some(match self {
            Value::Byte(v) => Number::Byte(*v),
            Value::Short(v) => Number::Short(*v),
            Value::Int(v) => Number::Int(*v),
            Value::Long(v) => Number::Long(*v),
            Value::Float(v) => Number::Float(*v),
            Value::Double(v) => Number::Double(*v),
            _ => return None,
        })
    }
    pub fn is_number(&self) -> bool {
        self.as_number().is_some()
    }
    pub fn as_int(&self) -> Option<i32> {
        self.as_number().map(Number::int_value)
    }
    pub fn as_long(&self) -> Option<i64> {
        self.as_number().map(Number::long_value)
    }
    pub fn as_double(&self) -> Option<f64> {
        self.as_number().map(Number::double_value)
    }
    pub fn as_float(&self) -> Option<f32> {
        self.as_number().map(Number::float_value)
    }
    /// `NbtOps.getBooleanValue`: any number, `!= 0`.
    pub fn as_bool(&self) -> Option<bool> {
        self.as_number().map(|n| n.double_value() != 0.0)
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Compound(m) => Some(m),
            _ => None,
        }
    }
    pub fn as_map_mut(&mut self) -> Option<&mut Map> {
        match self {
            Value::Compound(m) => Some(m),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&Vec<Value>> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn as_list_mut(&mut self) -> Option<&mut Vec<Value>> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn is_map(&self) -> bool {
        matches!(self, Value::Compound(_))
    }
    pub fn is_string(&self) -> bool {
        matches!(self, Value::String(_))
    }

    /// `NbtOps.getStream`: lists and the three array types (`CollectionTag`).
    pub fn stream(&self) -> Option<Vec<Value>> {
        Some(match self {
            Value::List(l) => l.clone(),
            Value::ByteArray(a) => a.iter().map(|v| Value::Byte(*v)).collect(),
            Value::IntArray(a) => a.iter().map(|v| Value::Int(*v)).collect(),
            Value::LongArray(a) => a.iter().map(|v| Value::Long(*v)).collect(),
            _ => return None,
        })
    }
    pub fn is_collection(&self) -> bool {
        matches!(self, Value::List(_) | Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_))
    }
    /// Number of elements of a collection value.
    pub fn collection_len(&self) -> Option<usize> {
        Some(match self {
            Value::List(l) => l.len(),
            Value::ByteArray(a) => a.len(),
            Value::IntArray(a) => a.len(),
            Value::LongArray(a) => a.len(),
            _ => return None,
        })
    }
    /// Mutable visit of every element of a collection (arrays are rebuilt if changed).
    pub fn for_each_element_mut(&mut self, mut f: impl FnMut(&mut Value)) {
        match self {
            Value::List(l) => l.iter_mut().for_each(f),
            Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_) => {
                // Typed walks never change primitive elements' type in practice; rebuild as a list
                // only if an element changed.
                let orig = self.stream().unwrap_or_default();
                let mut els = orig.clone();
                els.iter_mut().for_each(&mut f);
                if els.iter().zip(orig.iter()).any(|(a, b)| !a.same(b)) {
                    *self = Value::List(els);
                }
            }
            _ => {}
        }
    }

    /// `asIntStream`-like: ints of a collection of numbers.
    pub fn as_int_vec(&self) -> Option<Vec<i32>> {
        match self {
            Value::IntArray(a) => Some(a.clone()),
            _ => self.stream()?.iter().map(|v| v.as_int()).collect(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_map()?.get(key)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.as_map_mut()?.get_mut(key)
    }
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }
    pub fn get_int(&self, key: &str) -> Option<i32> {
        self.get(key)?.as_int()
    }
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// `Dynamic.set`: on a map, insert; on a non-map (NbtOps.mergeToMap fails) unchanged except
    /// that an empty value becomes a map. Our values are never `EndTag`, so non-maps stay.
    pub fn set(&mut self, key: &str, v: Value) {
        if let Value::Compound(m) = self {
            m.insert(key.to_owned(), v);
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        match self {
            Value::Compound(m) => m.shift_remove(key),
            _ => None,
        }
    }
    /// `Dynamic.renameField`.
    pub fn rename_field(&mut self, from: &str, to: &str) {
        if let Value::Compound(m) = self
            && let Some(v) = m.shift_remove(from)
        {
            m.insert(to.to_owned(), v);
        }
    }
    /// `Dynamic.update(key, f)`: only if present.
    pub fn update(&mut self, key: &str, f: impl FnOnce(&mut Value)) {
        if let Some(v) = self.get_mut(key) {
            f(v);
        }
    }

    /// Structural equality like vanilla `Tag.equals` (compound order ignored; floats compared
    /// like `Float.equals`, i.e. by bits).
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Byte(a), Value::Byte(b)) => a == b,
            (Value::Short(a), Value::Short(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Long(a), Value::Long(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::Double(a), Value::Double(b)) => a.to_bits() == b.to_bits(),
            (Value::ByteArray(a), Value::ByteArray(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::IntArray(a), Value::IntArray(b)) => a == b,
            (Value::LongArray(a), Value::LongArray(b)) => a == b,
            (Value::List(a), Value::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y)),
            (Value::Compound(a), Value::Compound(b)) => {
                a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| v.same(w)))
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------------ mc_nbt conversion
    pub fn from_tag(tag: Tag) -> Value {
        match tag {
            Tag::Byte(v) => Value::Byte(v),
            Tag::Short(v) => Value::Short(v),
            Tag::Int(v) => Value::Int(v),
            Tag::Long(v) => Value::Long(v),
            Tag::Float(v) => Value::Float(v),
            Tag::Double(v) => Value::Double(v),
            Tag::ByteArray(v) => Value::ByteArray(v),
            Tag::String(v) => Value::String(v),
            Tag::IntArray(v) => Value::IntArray(v),
            Tag::LongArray(v) => Value::LongArray(v),
            Tag::Compound(c) => Value::Compound(Self::from_compound(c)),
            Tag::List(l) => Value::List(Self::from_list(l)),
        }
    }
    pub fn from_compound(c: Compound) -> Map {
        c.into_iter().map(|(k, v)| (k, Value::from_tag(v))).collect()
    }
    fn from_list(l: List) -> Vec<Value> {
        match l {
            List::Empty => Vec::new(),
            List::Byte(v) => v.into_iter().map(Value::Byte).collect(),
            List::Short(v) => v.into_iter().map(Value::Short).collect(),
            List::Int(v) => v.into_iter().map(Value::Int).collect(),
            List::Long(v) => v.into_iter().map(Value::Long).collect(),
            List::Float(v) => v.into_iter().map(Value::Float).collect(),
            List::Double(v) => v.into_iter().map(Value::Double).collect(),
            List::ByteArray(v) => v.into_iter().map(Value::ByteArray).collect(),
            List::String(v) => v.into_iter().map(Value::String).collect(),
            List::IntArray(v) => v.into_iter().map(Value::IntArray).collect(),
            List::LongArray(v) => v.into_iter().map(Value::LongArray).collect(),
            List::List(v) => v.into_iter().map(|l| Value::List(Self::from_list(l))).collect(),
            // vanilla ListTag.tryUnwrap: a compound whose only key is "" is a wrapper
            List::Compound(v) => v
                .into_iter()
                .map(|c| {
                    if c.len() == 1
                        && let Some(inner) = c.get("")
                    {
                        return Value::from_tag(inner.clone());
                    }
                    Value::Compound(Self::from_compound(c))
                })
                .collect(),
        }
    }

    pub fn to_tag(&self) -> Tag {
        match self {
            Value::Byte(v) => Tag::Byte(*v),
            Value::Short(v) => Tag::Short(*v),
            Value::Int(v) => Tag::Int(*v),
            Value::Long(v) => Tag::Long(*v),
            Value::Float(v) => Tag::Float(*v),
            Value::Double(v) => Tag::Double(*v),
            Value::ByteArray(v) => Tag::ByteArray(v.clone()),
            Value::String(v) => Tag::String(v.clone()),
            Value::IntArray(v) => Tag::IntArray(v.clone()),
            Value::LongArray(v) => Tag::LongArray(v.clone()),
            Value::Compound(m) => Tag::Compound(Self::to_compound(m)),
            Value::List(l) => Tag::List(Self::to_list(l)),
        }
    }
    pub fn to_compound(m: &Map) -> Compound {
        m.iter().map(|(k, v)| (k.clone(), v.to_tag())).collect()
    }
    fn is_wrapper(m: &Map) -> bool {
        m.len() == 1 && m.contains_key("")
    }
    fn to_list(l: &[Value]) -> List {
        let Some(first) = l.first() else {
            return List::Empty;
        };
        let ty = first.type_id();
        if l.iter().all(|v| v.type_id() == ty) {
            // homogeneous; compound wrappers-lookalikes must still be wrapped (vanilla wrapIfNeeded)
            if ty == 10 && l.iter().any(|v| matches!(v, Value::Compound(m) if Self::is_wrapper(m))) {
                return Self::wrapped(l);
            }
            return List::from_tags(l.iter().map(Value::to_tag).collect());
        }
        Self::wrapped(l)
    }
    fn wrapped(l: &[Value]) -> List {
        List::Compound(
            l.iter()
                .map(|v| match v {
                    Value::Compound(m) if !Self::is_wrapper(m) => Self::to_compound(m),
                    other => {
                        let mut c = Compound::new();
                        c.insert(String::new(), other.to_tag());
                        c
                    }
                })
                .collect(),
        )
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::String(s.to_owned())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::String(s)
    }
}
impl From<Map> for Value {
    fn from(m: Map) -> Value {
        Value::Compound(m)
    }
}

/// Builds a compound from `(key, value)` pairs.
#[macro_export]
macro_rules! map {
    () => { $crate::value::Value::Compound($crate::value::Map::new()) };
    ($($k:expr => $v:expr),+ $(,)?) => {{
        let mut m = $crate::value::Map::new();
        $( m.insert(($k).to_string(), $crate::value::Value::from($v)); )+
        $crate::value::Value::Compound(m)
    }};
}

impl From<i32> for Value {
    fn from(v: i32) -> Value {
        Value::Int(v)
    }
}
impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Value {
        Value::List(v)
    }
}
