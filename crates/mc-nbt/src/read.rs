use crate::tag::{Compound, List, Tag, TagType};
use crate::{NbtError, Result, decode_mutf8};

/// Limits applied while decoding untrusted NBT.
#[derive(Clone, Copy, Debug)]
pub struct ReadLimits {
    /// Maximum nesting depth (vanilla: 512).
    pub max_depth: usize,
    /// Maximum accounted bytes (vanilla `NbtAccounter`; network default 2 MiB).
    pub max_bytes: usize,
}

impl ReadLimits {
    pub const UNLIMITED: ReadLimits = ReadLimits {
        max_depth: 512,
        max_bytes: usize::MAX,
    };
    pub const NETWORK: ReadLimits = ReadLimits {
        max_depth: 512,
        max_bytes: 2 * 1024 * 1024,
    };
}

impl Default for ReadLimits {
    fn default() -> Self {
        ReadLimits::UNLIMITED
    }
}

/// Cursor-based NBT reader over a byte slice.
pub struct NbtReader<'a> {
    pub buf: &'a [u8],
    pub pos: usize,
    limits: ReadLimits,
    used: usize,
}

macro_rules! read_be {
    ($name:ident, $t:ty, $n:expr) => {
        #[inline]
        fn $name(&mut self) -> Result<$t> {
            let b = self.take($n)?;
            Ok(<$t>::from_be_bytes(b.try_into().unwrap()))
        }
    };
}

impl<'a> NbtReader<'a> {
    pub fn new(buf: &'a [u8], limits: ReadLimits) -> Self {
        NbtReader {
            buf,
            pos: 0,
            limits,
            used: 0,
        }
    }

    #[inline]
    fn account(&mut self, n: usize) -> Result<()> {
        self.used = self.used.saturating_add(n);
        if self.used > self.limits.max_bytes {
            return Err(NbtError::TooLarge(self.limits.max_bytes));
        }
        Ok(())
    }

    #[inline]
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(NbtError::Eof)?;
        let s = self.buf.get(self.pos..end).ok_or(NbtError::Eof)?;
        self.pos = end;
        Ok(s)
    }

    read_be!(u8_, u8, 1);
    read_be!(i16_, i16, 2);
    read_be!(u16_, u16, 2);
    read_be!(i32_, i32, 4);
    read_be!(i64_, i64, 8);
    read_be!(f32_, f32, 4);
    read_be!(f64_, f64, 8);

    fn len(&mut self) -> Result<usize> {
        let n = self.i32_()?;
        if n < 0 {
            return Err(NbtError::NegativeLength(n));
        }
        Ok(n as usize)
    }

    pub fn string(&mut self) -> Result<String> {
        let n = self.u16_()? as usize;
        self.account(36 + 2 * n)?;
        let b = self.take(n)?;
        decode_mutf8(b)
            .map(|c| c.into_owned())
            .ok_or(NbtError::InvalidString)
    }

    pub fn tag_type(&mut self) -> Result<TagType> {
        let t = self.u8_()?;
        TagType::from_u8(t).ok_or(NbtError::InvalidTagType(t))
    }

    pub fn payload(&mut self, ty: TagType, depth: usize) -> Result<Tag> {
        if depth > self.limits.max_depth {
            return Err(NbtError::TooDeep(self.limits.max_depth));
        }
        Ok(match ty {
            TagType::End => return Err(NbtError::InvalidTagType(0)),
            TagType::Byte => {
                self.account(9)?;
                Tag::Byte(self.u8_()? as i8)
            }
            TagType::Short => {
                self.account(10)?;
                Tag::Short(self.i16_()?)
            }
            TagType::Int => {
                self.account(12)?;
                Tag::Int(self.i32_()?)
            }
            TagType::Long => {
                self.account(16)?;
                Tag::Long(self.i64_()?)
            }
            TagType::Float => {
                self.account(12)?;
                Tag::Float(self.f32_()?)
            }
            TagType::Double => {
                self.account(16)?;
                Tag::Double(self.f64_()?)
            }
            TagType::ByteArray => {
                let n = self.len()?;
                self.account(24 + n)?;
                Tag::ByteArray(self.take(n)?.iter().map(|&b| b as i8).collect())
            }
            TagType::String => Tag::String(self.string()?),
            TagType::IntArray => Tag::IntArray(self.int_array()?),
            TagType::LongArray => Tag::LongArray(self.long_array()?),
            TagType::List => Tag::List(self.list(depth)?),
            TagType::Compound => Tag::Compound(self.compound(depth)?),
        })
    }

    fn int_array(&mut self) -> Result<Vec<i32>> {
        let n = self.len()?;
        self.account(24 + 4 * n)?;
        let b = self.take(n.checked_mul(4).ok_or(NbtError::Eof)?)?;
        Ok(b.chunks_exact(4)
            .map(|c| i32::from_be_bytes(c.try_into().unwrap()))
            .collect())
    }

    fn long_array(&mut self) -> Result<Vec<i64>> {
        let n = self.len()?;
        self.account(24 + 8 * n)?;
        let b = self.take(n.checked_mul(8).ok_or(NbtError::Eof)?)?;
        Ok(b.chunks_exact(8)
            .map(|c| i64::from_be_bytes(c.try_into().unwrap()))
            .collect())
    }

    pub fn compound(&mut self, depth: usize) -> Result<Compound> {
        self.account(48)?;
        let mut c = Compound::new();
        loop {
            let ty = self.tag_type()?;
            if ty == TagType::End {
                break;
            }
            let name = self.string()?;
            self.account(36)?;
            let v = self.payload(ty, depth + 1)?;
            c.insert(name, v);
        }
        Ok(c)
    }

    fn list(&mut self, depth: usize) -> Result<List> {
        let ety = self.tag_type()?;
        let n = self.len()?;
        self.account(37 + 4 * n)?;
        if n == 0 {
            return Ok(List::Empty);
        }
        if ety == TagType::End {
            return Err(NbtError::InvalidTagType(0));
        }
        // Guard against huge declared lengths with tiny remaining input.
        let cap = n.min(self.buf.len() - self.pos);
        macro_rules! prim {
            ($var:ident, $f:ident, $sz:expr) => {{
                self.account($sz * n)?;
                let mut v = Vec::with_capacity(cap);
                for _ in 0..n {
                    v.push(self.$f()?);
                }
                List::$var(v)
            }};
        }
        Ok(match ety {
            TagType::End => unreachable!(),
            TagType::Byte => prim!(Byte, i8_, 1),
            TagType::Short => prim!(Short, i16_, 2),
            TagType::Int => prim!(Int, i32_, 4),
            TagType::Long => prim!(Long, i64_, 8),
            TagType::Float => prim!(Float, f32_, 4),
            TagType::Double => prim!(Double, f64_, 8),
            _ => {
                let mut tags = Vec::with_capacity(cap);
                for _ in 0..n {
                    tags.push(self.payload(ety, depth + 1)?);
                }
                macro_rules! unwrap_all {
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
                match ety {
                    TagType::ByteArray => unwrap_all!(ByteArray),
                    TagType::String => unwrap_all!(String),
                    TagType::List => unwrap_all!(List),
                    TagType::Compound => unwrap_all!(Compound),
                    TagType::IntArray => unwrap_all!(IntArray),
                    TagType::LongArray => unwrap_all!(LongArray),
                    _ => unreachable!(),
                }
            }
        })
    }

    #[inline]
    fn i8_(&mut self) -> Result<i8> {
        Ok(self.u8_()? as i8)
    }
}

/// Read a named root tag (file format). Returns `(name, tag)`.
pub fn read_named(buf: &[u8], limits: ReadLimits) -> Result<(String, Tag, usize)> {
    let mut r = NbtReader::new(buf, limits);
    let ty = r.tag_type()?;
    if ty == TagType::End {
        return Ok((String::new(), Tag::Compound(Compound::new()), r.pos));
    }
    let name = r.string()?;
    let tag = r.payload(ty, 0)?;
    Ok((name, tag, r.pos))
}

/// Read a network (nameless root) tag. Returns `(tag, bytes_consumed)`; `None` for TAG_End.
pub fn read_network(buf: &[u8], limits: ReadLimits) -> Result<(Option<Tag>, usize)> {
    let mut r = NbtReader::new(buf, limits);
    let ty = r.tag_type()?;
    if ty == TagType::End {
        return Ok((None, r.pos));
    }
    let tag = r.payload(ty, 0)?;
    Ok((Some(tag), r.pos))
}

/// Read a tag payload of known type.
pub fn read_tag_payload(buf: &[u8], ty: TagType, limits: ReadLimits) -> Result<(Tag, usize)> {
    let mut r = NbtReader::new(buf, limits);
    let t = r.payload(ty, 0)?;
    Ok((t, r.pos))
}
