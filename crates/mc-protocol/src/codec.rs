//! Wire primitives (vanilla `FriendlyByteBuf` / `ByteBufCodecs`).
//!
//! Decoding works on a bounded [`Reader`] over one packet body. Every length read from the wire
//! is checked against both a protocol maximum and the bytes actually remaining, so a hostile peer
//! cannot make us allocate more than the frame it sent.

use std::marker::PhantomData;

use uuid::Uuid;

/// Decoding/encoding error. Never panics on hostile input.
#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("unexpected end of packet (needed {needed} more bytes)")]
    Eof { needed: usize },
    #[error("VarInt too big")]
    VarIntTooBig,
    #[error("VarLong too big")]
    VarLongTooBig,
    #[error("{what} length {len} exceeds maximum {max}")]
    TooLong { what: &'static str, len: usize, max: usize },
    #[error("negative length {0}")]
    NegativeLength(i32),
    #[error("invalid UTF-8 string")]
    InvalidUtf8,
    #[error("invalid value for {what}: {value}")]
    InvalidValue { what: &'static str, value: i64 },
    #[error("packet {name} was larger than expected, found {extra} bytes extra")]
    TrailingBytes { name: &'static str, extra: usize },
    #[error("unknown packet id {id:#04x} in {phase}")]
    UnknownPacket { phase: &'static str, id: i32 },
    #[error("NBT: {0}")]
    Nbt(#[from] mc_nbt::NbtError),
    #[error("JSON: {0}")]
    Json(String),
    #[error("frame: {0}")]
    Frame(String),
    #[error("compression: {0}")]
    Compression(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, ProtoError>;

/// Vanilla `FriendlyByteBuf.MAX_STRING_LENGTH`.
pub const MAX_STRING_LENGTH: usize = 32767;
/// Vanilla `ByteBufCodecs.MAX_INITIAL_COLLECTION_SIZE` (only bounds pre-allocation).
pub const MAX_INITIAL_COLLECTION_SIZE: usize = 65536;

/// Cursor over one packet body.
#[derive(Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }
    #[inline]
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }
    #[inline]
    pub fn position(&self) -> usize {
        self.pos
    }
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }
    /// Unread bytes (does not advance).
    pub fn peek_rest(&self) -> &'a [u8] {
        &self.buf[self.pos..]
    }
    #[inline]
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(ProtoError::Eof { needed: n - self.remaining() });
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    #[inline]
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.bytes(N)?);
        Ok(a)
    }
    /// All remaining bytes.
    pub fn rest(&mut self) -> &'a [u8] {
        let s = &self.buf[self.pos..];
        self.pos = self.buf.len();
        s
    }
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.bytes(n).map(|_| ())
    }
    #[inline]
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    #[inline]
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    /// Vanilla `readBoolean`: any non-zero byte is true.
    #[inline]
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    #[inline]
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    #[inline]
    pub fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.array()?))
    }
    #[inline]
    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.array()?))
    }
    #[inline]
    pub fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.array()?))
    }
    #[inline]
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_be_bytes(self.array()?))
    }
    #[inline]
    pub fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }
    /// vanilla: VarInt.read (max 5 bytes)
    pub fn varint(&mut self) -> Result<i32> {
        let mut out: u32 = 0;
        for i in 0..5 {
            let b = self.u8()?;
            out |= ((b & 0x7F) as u32) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(out as i32);
            }
        }
        Err(ProtoError::VarIntTooBig)
    }
    /// vanilla: VarLong.read (max 10 bytes)
    pub fn varlong(&mut self) -> Result<i64> {
        let mut out: u64 = 0;
        for i in 0..10 {
            let b = self.u8()?;
            out |= ((b & 0x7F) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(out as i64);
            }
        }
        Err(ProtoError::VarLongTooBig)
    }
    /// A varint length/count that must be in `0..=max` (vanilla `readCount`), and that cannot
    /// exceed the remaining bytes when each element takes at least `min_elem_size` bytes.
    pub fn count(&mut self, what: &'static str, max: usize, min_elem_size: usize) -> Result<usize> {
        let n = self.varint()?;
        if n < 0 {
            return Err(ProtoError::NegativeLength(n));
        }
        let n = n as usize;
        if n > max {
            return Err(ProtoError::TooLong { what, len: n, max });
        }
        if min_elem_size > 0 && n.saturating_mul(min_elem_size) > self.remaining() {
            return Err(ProtoError::Eof { needed: n * min_elem_size - self.remaining() });
        }
        Ok(n)
    }
    /// vanilla: Utf8String.read(maxLength) — max is in UTF-16 code units, wire max is `3*max`.
    pub fn string(&mut self, max_chars: usize) -> Result<String> {
        let max_bytes = max_chars.saturating_mul(3);
        let len = self.varint()?;
        if len < 0 {
            return Err(ProtoError::NegativeLength(len));
        }
        let len = len as usize;
        if len > max_bytes {
            return Err(ProtoError::TooLong { what: "string bytes", len, max: max_bytes });
        }
        let raw = self.bytes(len)?;
        let s = std::str::from_utf8(raw).map_err(|_| ProtoError::InvalidUtf8)?;
        let chars = utf16_len(s);
        if chars > max_chars {
            return Err(ProtoError::TooLong { what: "string", len: chars, max: max_chars });
        }
        Ok(s.to_owned())
    }
    /// vanilla: FriendlyByteBuf.readByteArray(maxSize)
    pub fn byte_array(&mut self, max: usize) -> Result<Vec<u8>> {
        let n = self.count("byte array", max, 1)?;
        Ok(self.bytes(n)?.to_vec())
    }
    /// vanilla: FriendlyByteBuf.readLongArray (count bounded by remaining/8)
    pub fn long_array(&mut self) -> Result<Vec<i64>> {
        let n = self.count("long array", self.remaining() / 8, 8)?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.i64()?);
        }
        Ok(v)
    }
    pub fn uuid(&mut self) -> Result<Uuid> {
        Ok(Uuid::from_bytes(self.array()?))
    }
    /// Network NBT (nameless root) with vanilla's default accounter quota (2 MiB).
    pub fn nbt(&mut self) -> Result<Option<mc_nbt::Tag>> {
        self.nbt_limited(NBT_DEFAULT_QUOTA)
    }
    pub fn nbt_limited(&mut self, quota: usize) -> Result<Option<mc_nbt::Tag>> {
        let limits = mc_nbt::ReadLimits { max_depth: 512, max_bytes: quota };
        let (tag, used) = mc_nbt::read_network(self.peek_rest(), limits)?;
        self.pos += used;
        Ok(tag)
    }
    /// Fail if bytes remain (vanilla rejects oversized packets).
    pub fn finish(&self, name: &'static str) -> Result<()> {
        if self.remaining() > 0 {
            return Err(ProtoError::TrailingBytes { name, extra: self.remaining() });
        }
        Ok(())
    }
}

/// vanilla: NbtAccounter.defaultQuota() = 2 MiB.
pub const NBT_DEFAULT_QUOTA: usize = 2 * 1024 * 1024;

/// Number of UTF-16 code units (Java `String.length()`).
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// Writing helpers on `Vec<u8>`.
pub trait WriteExt {
    fn put_u8(&mut self, v: u8);
    fn put_bool(&mut self, v: bool);
    fn put_i16(&mut self, v: i16);
    fn put_u16(&mut self, v: u16);
    fn put_i32(&mut self, v: i32);
    fn put_i64(&mut self, v: i64);
    fn put_f32(&mut self, v: f32);
    fn put_f64(&mut self, v: f64);
    fn put_varint(&mut self, v: i32);
    fn put_varlong(&mut self, v: i64);
    fn put_str(&mut self, s: &str);
    fn put_byte_array(&mut self, b: &[u8]);
    fn put_long_array(&mut self, v: &[i64]);
    fn put_uuid(&mut self, u: &Uuid);
    fn put_nbt(&mut self, tag: &mc_nbt::Tag);
}

impl WriteExt for Vec<u8> {
    #[inline]
    fn put_u8(&mut self, v: u8) {
        self.push(v);
    }
    #[inline]
    fn put_bool(&mut self, v: bool) {
        self.push(v as u8);
    }
    #[inline]
    fn put_i16(&mut self, v: i16) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    #[inline]
    fn put_u16(&mut self, v: u16) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    #[inline]
    fn put_i32(&mut self, v: i32) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    #[inline]
    fn put_i64(&mut self, v: i64) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    #[inline]
    fn put_f32(&mut self, v: f32) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    #[inline]
    fn put_f64(&mut self, v: f64) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    /// vanilla: VarInt.write
    #[inline]
    fn put_varint(&mut self, v: i32) {
        let mut v = v as u32;
        while v & !0x7F != 0 {
            self.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        self.push(v as u8);
    }
    /// vanilla: VarLong.write
    #[inline]
    fn put_varlong(&mut self, v: i64) {
        let mut v = v as u64;
        while v & !0x7F != 0 {
            self.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        self.push(v as u8);
    }
    fn put_str(&mut self, s: &str) {
        self.put_varint(s.len() as i32);
        self.extend_from_slice(s.as_bytes());
    }
    fn put_byte_array(&mut self, b: &[u8]) {
        self.put_varint(b.len() as i32);
        self.extend_from_slice(b);
    }
    fn put_long_array(&mut self, v: &[i64]) {
        self.put_varint(v.len() as i32);
        for x in v {
            self.put_i64(*x);
        }
    }
    fn put_uuid(&mut self, u: &Uuid) {
        self.extend_from_slice(u.as_bytes());
    }
    fn put_nbt(&mut self, tag: &mc_nbt::Tag) {
        mc_nbt::write_network(self, tag);
    }
}

/// vanilla: VarInt.getByteSize
pub fn varint_len(v: i32) -> usize {
    let v = v as u32;
    for i in 1..5 {
        if v & (u32::MAX << (i * 7)) == 0 {
            return i;
        }
    }
    5
}

/// A value with a canonical wire encoding.
pub trait Encode {
    fn encode(&self, w: &mut Vec<u8>);
}

pub trait Decode: Sized {
    fn decode(r: &mut Reader<'_>) -> Result<Self>;
}

/// An alternative wire encoding for a field type (e.g. `i32` as VarInt).
pub trait FieldCodec<T> {
    fn enc(v: &T, w: &mut Vec<u8>);
    fn dec(r: &mut Reader<'_>) -> Result<T>;
}

macro_rules! prim {
    ($t:ty, $put:ident, $get:ident) => {
        impl Encode for $t {
            #[inline]
            fn encode(&self, w: &mut Vec<u8>) {
                w.$put(*self);
            }
        }
        impl Decode for $t {
            #[inline]
            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                r.$get()
            }
        }
    };
}
prim!(bool, put_bool, bool);
prim!(u8, put_u8, u8);
prim!(i16, put_i16, i16);
prim!(u16, put_u16, u16);
prim!(i32, put_i32, i32);
prim!(i64, put_i64, i64);
prim!(f32, put_f32, f32);
prim!(f64, put_f64, f64);

impl Encode for i8 {
    fn encode(&self, w: &mut Vec<u8>) {
        w.push(*self as u8);
    }
}
impl Decode for i8 {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.i8()
    }
}

impl Encode for Uuid {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_uuid(self);
    }
}
impl Decode for Uuid {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.uuid()
    }
}

/// Strings default to vanilla's `MAX_STRING_LENGTH` (32767).
impl Encode for String {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_str(self);
    }
}
impl Decode for String {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.string(MAX_STRING_LENGTH)
    }
}

/// `Optional<T>`: boolean presence prefix (vanilla `ByteBufCodecs.optional`).
impl<T: Encode> Encode for Option<T> {
    fn encode(&self, w: &mut Vec<u8>) {
        match self {
            Some(v) => {
                w.put_bool(true);
                v.encode(w);
            }
            None => w.put_bool(false),
        }
    }
}
impl<T: Decode> Decode for Option<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(if r.bool()? { Some(T::decode(r)?) } else { None })
    }
}

/// Lists: varint count (vanilla `ByteBufCodecs.list()` — unbounded count, so we bound by bytes).
impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.len() as i32);
        for v in self {
            v.encode(w);
        }
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.count("list", i32::MAX as usize, 1)?;
        let mut v = Vec::with_capacity(n.min(MAX_INITIAL_COLLECTION_SIZE));
        for _ in 0..n {
            v.push(T::decode(r)?);
        }
        Ok(v)
    }
}

impl Encode for mc_nbt::Tag {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_nbt(self);
    }
}

// ---- field codecs -------------------------------------------------------------------------

/// `int` as VarInt.
pub struct VarInt;
impl FieldCodec<i32> for VarInt {
    #[inline]
    fn enc(v: &i32, w: &mut Vec<u8>) {
        w.put_varint(*v);
    }
    #[inline]
    fn dec(r: &mut Reader<'_>) -> Result<i32> {
        r.varint()
    }
}

/// `long` as VarLong.
pub struct VarLong;
impl FieldCodec<i64> for VarLong {
    fn enc(v: &i64, w: &mut Vec<u8>) {
        w.put_varlong(*v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<i64> {
        r.varlong()
    }
}

/// String with a maximum length in UTF-16 units.
pub struct Str<const MAX: usize>;
impl<const MAX: usize> FieldCodec<String> for Str<MAX> {
    fn enc(v: &String, w: &mut Vec<u8>) {
        w.put_str(v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<String> {
        r.string(MAX)
    }
}

/// Varint-prefixed byte array with a maximum length.
pub struct ByteArray<const MAX: usize>;
impl<const MAX: usize> FieldCodec<Vec<u8>> for ByteArray<MAX> {
    fn enc(v: &Vec<u8>, w: &mut Vec<u8>) {
        w.put_byte_array(v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<u8>> {
        r.byte_array(MAX)
    }
}

/// All remaining bytes (custom payloads), bounded.
pub struct RestBytes<const MAX: usize>;
impl<const MAX: usize> FieldCodec<Vec<u8>> for RestBytes<MAX> {
    fn enc(v: &Vec<u8>, w: &mut Vec<u8>) {
        w.extend_from_slice(v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<u8>> {
        if r.remaining() > MAX {
            return Err(ProtoError::TooLong { what: "payload", len: r.remaining(), max: MAX });
        }
        Ok(r.rest().to_vec())
    }
}

/// `OptionalInt` as varint: 0 = empty, otherwise value+1 (vanilla `OPTIONAL_VAR_INT`).
pub struct OptVarInt;
impl FieldCodec<Option<i32>> for OptVarInt {
    fn enc(v: &Option<i32>, w: &mut Vec<u8>) {
        w.put_varint(match v {
            Some(x) => x.wrapping_add(1),
            None => 0,
        });
    }
    fn dec(r: &mut Reader<'_>) -> Result<Option<i32>> {
        let v = r.varint()?;
        Ok(if v == 0 { None } else { Some(v - 1) })
    }
}

/// List of elements encoded with codec `C`.
pub struct ListOf<C>(PhantomData<C>);
impl<T, C: FieldCodec<T>> FieldCodec<Vec<T>> for ListOf<C> {
    fn enc(v: &Vec<T>, w: &mut Vec<u8>) {
        w.put_varint(v.len() as i32);
        for x in v {
            C::enc(x, w);
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<T>> {
        let n = r.count("list", i32::MAX as usize, 1)?;
        let mut v = Vec::with_capacity(n.min(MAX_INITIAL_COLLECTION_SIZE));
        for _ in 0..n {
            v.push(C::dec(r)?);
        }
        Ok(v)
    }
}

/// Optional element encoded with codec `C` (boolean prefix).
pub struct OptionOf<C>(PhantomData<C>);
impl<T, C: FieldCodec<T>> FieldCodec<Option<T>> for OptionOf<C> {
    fn enc(v: &Option<T>, w: &mut Vec<u8>) {
        match v {
            Some(x) => {
                w.put_bool(true);
                C::enc(x, w);
            }
            None => w.put_bool(false),
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<Option<T>> {
        Ok(if r.bool()? { Some(C::dec(r)?) } else { None })
    }
}

/// `long[]` (varint count + longs).
pub struct LongArray;
impl FieldCodec<Vec<i64>> for LongArray {
    fn enc(v: &Vec<i64>, w: &mut Vec<u8>) {
        w.put_long_array(v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<i64>> {
        r.long_array()
    }
}

/// Packed degrees in one byte (vanilla `Mth.packDegrees`).
pub fn pack_degrees(deg: f32) -> i8 {
    // vanilla: (byte) Mth.floor(degrees * 256.0F / 360.0F)
    let v = (deg * 256.0f32 / 360.0f32).floor();
    java_f32_to_int(v) as i8
}

pub fn unpack_degrees(b: i8) -> f32 {
    b as f32 * 360.0f32 / 256.0f32
}

/// Java `(int)` cast from float: truncate toward zero, NaN → 0, saturating.
pub fn java_f32_to_int(v: f32) -> i32 {
    if v.is_nan() { 0 } else { v as i32 }
}

/// Java `(int)` cast from double.
pub fn java_f64_to_int(v: f64) -> i32 {
    if v.is_nan() { 0 } else { v as i32 }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __field_enc {
    ($w:expr, $v:expr) => {
        $crate::codec::Encode::encode($v, $w)
    };
    ($w:expr, $v:expr, $c:ty) => {
        <$c as $crate::codec::FieldCodec<_>>::enc($v, $w)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __field_dec {
    ($r:expr, $t:ty) => {
        <$t as $crate::codec::Decode>::decode($r)?
    };
    ($r:expr, $t:ty, $c:ty) => {
        <$c as $crate::codec::FieldCodec<$t>>::dec($r)?
    };
}

/// Declare a struct with a field-by-field wire encoding (used for packets and sub-records).
///
/// ```ignore
/// wire_struct! { pub struct Foo { a: i32 as VarInt, b: String as Str<16>, c: bool } }
/// ```
#[macro_export]
macro_rules! wire_struct {
    ($(#[$m:meta])* $vis:vis struct $name:ident { $($(#[$fm:meta])* $f:ident : $t:ty $(as $c:ty)?),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq)]
        $vis struct $name { $($(#[$fm])* pub $f: $t),* }
        impl $crate::codec::Encode for $name {
            #[allow(unused_variables)]
            fn encode(&self, w: &mut Vec<u8>) {
                $( $crate::__field_enc!(w, &self.$f $(, $c)?); )*
            }
        }
        impl $crate::codec::Decode for $name {
            #[allow(unused_variables)]
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::Result<Self> {
                Ok($name { $( $f: $crate::__field_dec!(r, $t $(, $c)?) ),* })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_known_vectors() {
        // Values from the protocol documentation / vanilla VarInt.write.
        let cases: &[(i32, &[u8])] = &[
            (0, &[0x00]),
            (1, &[0x01]),
            (127, &[0x7f]),
            (128, &[0x80, 0x01]),
            (255, &[0xff, 0x01]),
            (25565, &[0xdd, 0xc7, 0x01]),
            (2097151, &[0xff, 0xff, 0x7f]),
            (i32::MAX, &[0xff, 0xff, 0xff, 0xff, 0x07]),
            (-1, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            (i32::MIN, &[0x80, 0x80, 0x80, 0x80, 0x08]),
        ];
        for &(v, bytes) in cases {
            let mut w = Vec::new();
            w.put_varint(v);
            assert_eq!(w, bytes, "encode {v}");
            assert_eq!(varint_len(v), bytes.len());
            assert_eq!(Reader::new(bytes).varint().unwrap(), v);
        }
        assert!(matches!(
            Reader::new(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x01]).varint(),
            Err(ProtoError::VarIntTooBig)
        ));
        assert!(matches!(Reader::new(&[0x80]).varint(), Err(ProtoError::Eof { .. })));
    }

    #[test]
    fn varlong_known_vectors() {
        let cases: &[(i64, &[u8])] = &[
            (0, &[0x00]),
            (2147483647, &[0xff, 0xff, 0xff, 0xff, 0x07]),
            (-1, &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]),
            (i64::MIN, &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]),
        ];
        for &(v, bytes) in cases {
            let mut w = Vec::new();
            w.put_varlong(v);
            assert_eq!(w, bytes);
            assert_eq!(Reader::new(bytes).varlong().unwrap(), v);
        }
    }

    #[test]
    fn string_bounds() {
        let mut w = Vec::new();
        w.put_str("héllo");
        assert_eq!(Reader::new(&w).string(5).unwrap(), "héllo");
        assert!(Reader::new(&w).string(4).is_err());
        // Declared length far beyond the buffer must not allocate or panic.
        let mut bad = Vec::new();
        bad.put_varint(90000);
        assert!(Reader::new(&bad).string(32767).is_err());
        // Supplementary characters count as 2 UTF-16 units like Java.
        let mut w = Vec::new();
        w.put_str("😀");
        assert!(Reader::new(&w).string(1).is_err());
        assert!(Reader::new(&w).string(2).is_ok());
    }

    #[test]
    fn hostile_counts() {
        let mut w = Vec::new();
        w.put_varint(i32::MAX);
        assert!(Vec::<i64>::decode(&mut Reader::new(&w)).is_err());
        assert!(Reader::new(&w).long_array().is_err());
        let mut w = Vec::new();
        w.put_varint(-5);
        assert!(Reader::new(&w).byte_array(100).is_err());
    }

    #[test]
    fn degrees() {
        assert_eq!(pack_degrees(0.0), 0);
        assert_eq!(pack_degrees(90.0), 64);
        assert_eq!(pack_degrees(-90.0), -64);
        assert_eq!(pack_degrees(180.0), -128);
        assert_eq!(pack_degrees(359.0), -1);
        assert_eq!(pack_degrees(f32::NAN), 0);
    }
}
