use indexmap::IndexMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TagType {
    End = 0,
    Byte = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Double = 6,
    ByteArray = 7,
    String = 8,
    List = 9,
    Compound = 10,
    IntArray = 11,
    LongArray = 12,
}

impl TagType {
    pub fn from_u8(v: u8) -> Option<TagType> {
        use TagType::*;
        Some(match v {
            0 => End,
            1 => Byte,
            2 => Short,
            3 => Int,
            4 => Long,
            5 => Float,
            6 => Double,
            7 => ByteArray,
            8 => String,
            9 => List,
            10 => Compound,
            11 => IntArray,
            12 => LongArray,
            _ => return None,
        })
    }
}

/// An NBT compound. Insertion order is preserved so re-serialization is stable.
pub type Compound = IndexMap<String, Tag>;

/// A homogeneous NBT list.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum List {
    #[default]
    Empty,
    Byte(Vec<i8>),
    Short(Vec<i16>),
    Int(Vec<i32>),
    Long(Vec<i64>),
    Float(Vec<f32>),
    Double(Vec<f64>),
    ByteArray(Vec<Vec<i8>>),
    String(Vec<String>),
    List(Vec<List>),
    Compound(Vec<Compound>),
    IntArray(Vec<Vec<i32>>),
    LongArray(Vec<Vec<i64>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(List),
    Compound(Compound),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl List {
    pub fn len(&self) -> usize {
        match self {
            List::Empty => 0,
            List::Byte(v) => v.len(),
            List::Short(v) => v.len(),
            List::Int(v) => v.len(),
            List::Long(v) => v.len(),
            List::Float(v) => v.len(),
            List::Double(v) => v.len(),
            List::ByteArray(v) => v.len(),
            List::String(v) => v.len(),
            List::List(v) => v.len(),
            List::Compound(v) => v.len(),
            List::IntArray(v) => v.len(),
            List::LongArray(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn element_type(&self) -> TagType {
        match self {
            List::Empty => TagType::End,
            List::Byte(_) => TagType::Byte,
            List::Short(_) => TagType::Short,
            List::Int(_) => TagType::Int,
            List::Long(_) => TagType::Long,
            List::Float(_) => TagType::Float,
            List::Double(_) => TagType::Double,
            List::ByteArray(_) => TagType::ByteArray,
            List::String(_) => TagType::String,
            List::List(_) => TagType::List,
            List::Compound(_) => TagType::Compound,
            List::IntArray(_) => TagType::IntArray,
            List::LongArray(_) => TagType::LongArray,
        }
    }
    /// Element `i` as an owned [`Tag`].
    pub fn get(&self, i: usize) -> Option<Tag> {
        Some(match self {
            List::Empty => return None,
            List::Byte(v) => Tag::Byte(*v.get(i)?),
            List::Short(v) => Tag::Short(*v.get(i)?),
            List::Int(v) => Tag::Int(*v.get(i)?),
            List::Long(v) => Tag::Long(*v.get(i)?),
            List::Float(v) => Tag::Float(*v.get(i)?),
            List::Double(v) => Tag::Double(*v.get(i)?),
            List::ByteArray(v) => Tag::ByteArray(v.get(i)?.clone()),
            List::String(v) => Tag::String(v.get(i)?.clone()),
            List::List(v) => Tag::List(v.get(i)?.clone()),
            List::Compound(v) => Tag::Compound(v.get(i)?.clone()),
            List::IntArray(v) => Tag::IntArray(v.get(i)?.clone()),
            List::LongArray(v) => Tag::LongArray(v.get(i)?.clone()),
        })
    }
    pub fn iter(&self) -> impl Iterator<Item = Tag> + '_ {
        (0..self.len()).filter_map(|i| self.get(i))
    }
    pub fn as_compounds(&self) -> &[Compound] {
        match self {
            List::Compound(v) => v,
            _ => &[],
        }
    }
    /// Build a list from heterogeneous tags. If types differ, they are wrapped the way vanilla
    /// 1.21.5+ does for mixed lists: each element becomes a compound `{"": value}`.
    pub fn from_tags(tags: Vec<Tag>) -> List {
        let Some(first) = tags.first() else {
            return List::Empty;
        };
        let ty = first.tag_type();
        if tags.iter().all(|t| t.tag_type() == ty) {
            macro_rules! collect {
                ($var:ident) => {
                    List::$var(
                        tags.into_iter()
                            .map(|t| match t {
                                Tag::$var(x) => x,
                                _ => unreachable!(),
                            })
                            .collect(),
                    )
                };
            }
            match ty {
                TagType::Byte => collect!(Byte),
                TagType::Short => collect!(Short),
                TagType::Int => collect!(Int),
                TagType::Long => collect!(Long),
                TagType::Float => collect!(Float),
                TagType::Double => collect!(Double),
                TagType::ByteArray => collect!(ByteArray),
                TagType::String => collect!(String),
                TagType::List => collect!(List),
                TagType::Compound => collect!(Compound),
                TagType::IntArray => collect!(IntArray),
                TagType::LongArray => collect!(LongArray),
                TagType::End => List::Empty,
            }
        } else {
            List::Compound(
                tags.into_iter()
                    .map(|t| match t {
                        Tag::Compound(c) if !c.is_empty() => c,
                        other => {
                            let mut c = Compound::new();
                            c.insert(String::new(), other);
                            c
                        }
                    })
                    .collect(),
            )
        }
    }
}

impl Tag {
    pub fn tag_type(&self) -> TagType {
        match self {
            Tag::Byte(_) => TagType::Byte,
            Tag::Short(_) => TagType::Short,
            Tag::Int(_) => TagType::Int,
            Tag::Long(_) => TagType::Long,
            Tag::Float(_) => TagType::Float,
            Tag::Double(_) => TagType::Double,
            Tag::ByteArray(_) => TagType::ByteArray,
            Tag::String(_) => TagType::String,
            Tag::List(_) => TagType::List,
            Tag::Compound(_) => TagType::Compound,
            Tag::IntArray(_) => TagType::IntArray,
            Tag::LongArray(_) => TagType::LongArray,
        }
    }
    /// Numeric value as i64 (vanilla `NumericTag` semantics; booleans are bytes).
    pub fn as_i64(&self) -> Option<i64> {
        Some(match self {
            Tag::Byte(v) => *v as i64,
            Tag::Short(v) => *v as i64,
            Tag::Int(v) => *v as i64,
            Tag::Long(v) => *v,
            Tag::Float(v) => *v as i64,
            Tag::Double(v) => *v as i64,
            _ => return None,
        })
    }
    pub fn as_i32(&self) -> Option<i32> {
        self.as_i64().map(|v| v as i32)
    }
    pub fn as_f64(&self) -> Option<f64> {
        Some(match self {
            Tag::Byte(v) => *v as f64,
            Tag::Short(v) => *v as f64,
            Tag::Int(v) => *v as f64,
            Tag::Long(v) => *v as f64,
            Tag::Float(v) => *v as f64,
            Tag::Double(v) => *v,
            _ => return None,
        })
    }
    pub fn as_bool(&self) -> Option<bool> {
        self.as_i64().map(|v| v != 0)
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_compound(&self) -> Option<&Compound> {
        match self {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }
    pub fn as_compound_mut(&mut self) -> Option<&mut Compound> {
        match self {
            Tag::Compound(c) => Some(c),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&List> {
        match self {
            Tag::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn as_long_array(&self) -> Option<&[i64]> {
        match self {
            Tag::LongArray(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_int_array(&self) -> Option<&[i32]> {
        match self {
            Tag::IntArray(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_byte_array(&self) -> Option<&[i8]> {
        match self {
            Tag::ByteArray(v) => Some(v),
            _ => None,
        }
    }
}

macro_rules! from_impl {
    ($t:ty, $var:ident) => {
        impl From<$t> for Tag {
            fn from(v: $t) -> Tag {
                Tag::$var(v)
            }
        }
    };
}
from_impl!(i8, Byte);
from_impl!(i16, Short);
from_impl!(i32, Int);
from_impl!(i64, Long);
from_impl!(f32, Float);
from_impl!(f64, Double);
from_impl!(String, String);
from_impl!(List, List);
from_impl!(Compound, Compound);
from_impl!(Vec<i8>, ByteArray);
from_impl!(Vec<i32>, IntArray);
from_impl!(Vec<i64>, LongArray);
impl From<bool> for Tag {
    fn from(v: bool) -> Tag {
        Tag::Byte(v as i8)
    }
}
impl From<&str> for Tag {
    fn from(v: &str) -> Tag {
        Tag::String(v.to_owned())
    }
}

/// Convenience accessors on compounds.
pub trait CompoundExt {
    fn get_i32(&self, k: &str) -> Option<i32>;
    fn get_i64(&self, k: &str) -> Option<i64>;
    fn get_f64(&self, k: &str) -> Option<f64>;
    fn get_bool(&self, k: &str) -> Option<bool>;
    fn get_str(&self, k: &str) -> Option<&str>;
    fn get_compound(&self, k: &str) -> Option<&Compound>;
    fn get_list(&self, k: &str) -> Option<&List>;
}

impl CompoundExt for Compound {
    fn get_i32(&self, k: &str) -> Option<i32> {
        self.get(k)?.as_i32()
    }
    fn get_i64(&self, k: &str) -> Option<i64> {
        self.get(k)?.as_i64()
    }
    fn get_f64(&self, k: &str) -> Option<f64> {
        self.get(k)?.as_f64()
    }
    fn get_bool(&self, k: &str) -> Option<bool> {
        self.get(k)?.as_bool()
    }
    fn get_str(&self, k: &str) -> Option<&str> {
        self.get(k)?.as_str()
    }
    fn get_compound(&self, k: &str) -> Option<&Compound> {
        self.get(k)?.as_compound()
    }
    fn get_list(&self, k: &str) -> Option<&List> {
        self.get(k)?.as_list()
    }
}
