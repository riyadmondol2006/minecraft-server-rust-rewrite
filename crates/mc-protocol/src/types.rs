//! Common wire types shared by many packets.

use crate::codec::{Decode, Encode, FieldCodec, ProtoError, Reader, Result, WriteExt};

/// Block position packed in a long (vanilla `BlockPos.asLong`, 26/12/26 bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }
    pub fn as_long(self) -> i64 {
        ((self.x as i64 & 0x3FF_FFFF) << 38) | ((self.z as i64 & 0x3FF_FFFF) << 12) | (self.y as i64 & 0xFFF)
    }
    pub fn from_long(v: i64) -> Self {
        BlockPos { x: (v >> 38) as i32, y: ((v << 52) >> 52) as i32, z: ((v << 26) >> 38) as i32 }
    }
    /// Neighbour in direction `d` (vanilla `Direction` 3D data value order).
    pub fn relative(self, d: Direction) -> Self {
        let (dx, dy, dz) = d.offset();
        BlockPos::new(self.x + dx, self.y + dy, self.z + dz)
    }
}

impl Encode for BlockPos {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_i64(self.as_long());
    }
}
impl Decode for BlockPos {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(BlockPos::from_long(r.i64()?))
    }
}

/// vanilla: Direction (3D data value order: down, up, north, south, west, east).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

impl Direction {
    pub const ALL: [Direction; 6] =
        [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East];
    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(id).ok()?).copied()
    }
    pub fn offset(self) -> (i32, i32, i32) {
        match self {
            Direction::Down => (0, -1, 0),
            Direction::Up => (0, 1, 0),
            Direction::North => (0, 0, -1),
            Direction::South => (0, 0, 1),
            Direction::West => (-1, 0, 0),
            Direction::East => (1, 0, 0),
        }
    }
    pub fn opposite(self) -> Self {
        match self {
            Direction::Down => Direction::Up,
            Direction::Up => Direction::Down,
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Direction::Down => "down",
            Direction::Up => "up",
            Direction::North => "north",
            Direction::South => "south",
            Direction::West => "west",
            Direction::East => "east",
        }
    }
}

/// `Direction.STREAM_CODEC` (varint id).
impl Encode for Direction {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(*self as i32);
    }
}
impl Decode for Direction {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.varint()?;
        // vanilla ByIdMap.continuous(..., WRAP) for Direction
        Ok(Direction::ALL[id.rem_euclid(6) as usize])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Vec3 { x, y, z }
    }
}

/// `Vec3.STREAM_CODEC`: three doubles.
impl Encode for Vec3 {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_f64(self.x);
        w.put_f64(self.y);
        w.put_f64(self.z);
    }
}
impl Decode for Vec3 {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Vec3::new(r.f64()?, r.f64()?, r.f64()?))
    }
}

/// `Vec3.LP_STREAM_CODEC` (vanilla `LpVec3`): quantized velocity.
pub struct LpVec3;

impl LpVec3 {
    const MAX_Q: f64 = 32766.0;
    const ABS_MAX: f64 = 1.7179869183E10;
    const ABS_MIN: f64 = 3.051944088384301E-5;

    fn sanitize(v: f64) -> f64 {
        if v.is_nan() { 0.0 } else { v.clamp(-Self::ABS_MAX, Self::ABS_MAX) }
    }
    fn pack(v: f64) -> i64 {
        java_round((v * 0.5 + 0.5) * Self::MAX_Q)
    }
    fn unpack(v: i64) -> f64 {
        ((v & 32767) as f64).min(Self::MAX_Q) * 2.0 / Self::MAX_Q - 1.0
    }
}

/// Java `Math.round(double)` (round half up, NaN → 0, saturating).
pub fn java_round(v: f64) -> i64 {
    if v.is_nan() {
        return 0;
    }
    let f = v.floor();
    let r = if v - f >= 0.5 { f + 1.0 } else { f };
    r as i64
}

impl FieldCodec<Vec3> for LpVec3 {
    fn enc(v: &Vec3, w: &mut Vec<u8>) {
        let x = Self::sanitize(v.x);
        let y = Self::sanitize(v.y);
        let z = Self::sanitize(v.z);
        let len = x.abs().max(y.abs().max(z.abs()));
        if len < Self::ABS_MIN {
            w.put_u8(0);
            return;
        }
        let scale = len.ceil() as i64;
        let partial = (scale & 3) != scale;
        let markers = if partial { (scale & 3) | 4 } else { scale };
        let sf = scale as f64;
        let buf = markers | (Self::pack(x / sf) << 3) | (Self::pack(y / sf) << 18) | (Self::pack(z / sf) << 33);
        w.put_u8(buf as u8);
        w.put_u8((buf >> 8) as u8);
        w.put_i32((buf >> 16) as i32);
        if partial {
            w.put_varint((scale >> 2) as i32);
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec3> {
        let lowest = r.u8()? as i64;
        if lowest == 0 {
            return Ok(Vec3::ZERO);
        }
        let middle = r.u8()? as i64;
        let highest = r.i32()? as u32 as i64;
        let buf = (highest << 16) | (middle << 8) | lowest;
        let mut scale = lowest & 3;
        if lowest & 4 == 4 {
            scale |= ((r.varint()? as i64) & 0xFFFF_FFFF) << 2;
        }
        let s = scale as f64;
        Ok(Vec3::new(Self::unpack(buf >> 3) * s, Self::unpack(buf >> 18) * s, Self::unpack(buf >> 33) * s))
    }
}

/// `java.util.BitSet` as a varint-prefixed byte array (vanilla 26.3 `ByteBufCodecs.BIT_SET`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BitSet(pub Vec<u64>);

impl BitSet {
    pub fn new() -> Self {
        BitSet(Vec::new())
    }
    pub fn set(&mut self, i: usize) {
        let w = i / 64;
        if self.0.len() <= w {
            self.0.resize(w + 1, 0);
        }
        self.0[w] |= 1 << (i % 64);
    }
    pub fn get(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w & (1 << (i % 64)) != 0)
    }
    /// `BitSet.toByteArray()` — little-endian, trailing zero bytes trimmed.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v: Vec<u8> = self.0.iter().flat_map(|w| w.to_le_bytes()).collect();
        while v.last() == Some(&0) {
            v.pop();
        }
        v
    }
    pub fn from_bytes(b: &[u8]) -> Self {
        let mut words = vec![0u64; b.len().div_ceil(8)];
        for (i, &x) in b.iter().enumerate() {
            words[i / 8] |= (x as u64) << ((i % 8) * 8);
        }
        BitSet(words)
    }
}

impl Encode for BitSet {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_byte_array(&self.to_bytes());
    }
}
impl Decode for BitSet {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.count("bitset", r.remaining(), 1)?;
        Ok(BitSet::from_bytes(r.bytes(n)?))
    }
}

/// vanilla `FriendlyByteBuf.writeFixedBitSet(bits, size)`: exactly ceil(size/8) bytes.
pub fn write_fixed_bitset(w: &mut Vec<u8>, bits: u64, size: usize) {
    let n = size.div_ceil(8);
    for i in 0..n {
        w.put_u8((bits >> (i * 8)) as u8);
    }
}

pub fn read_fixed_bitset(r: &mut Reader<'_>, size: usize) -> Result<u64> {
    let n = size.div_ceil(8);
    if n > 8 {
        return Err(ProtoError::Other("fixed bitset too wide".into()));
    }
    let mut v = 0u64;
    for i in 0..n {
        v |= (r.u8()? as u64) << (i * 8);
    }
    Ok(v)
}

/// One data component value inside an item patch, kept as its raw stream encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawComponent {
    pub type_id: i32,
    pub data: Vec<u8>,
}

/// `ItemStack` as sent on the wire. Component values are opaque bytes so stacks can be stored
/// and echoed back without knowing every component codec.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ItemStack {
    /// `minecraft:item` registry id; meaningless when `count <= 0`.
    pub item: i32,
    pub count: i32,
    pub added: Vec<RawComponent>,
    pub removed: Vec<i32>,
}

impl ItemStack {
    pub const EMPTY: ItemStack = ItemStack { item: 0, count: 0, added: Vec::new(), removed: Vec::new() };
    pub fn new(item: i32, count: i32) -> Self {
        ItemStack { item, count, added: Vec::new(), removed: Vec::new() }
    }
    pub fn is_empty(&self) -> bool {
        self.count <= 0 || self.item == 0
    }
}

/// vanilla `ItemStack.OPTIONAL_STREAM_CODEC` (component values not length-prefixed).
/// Only round-trips stacks whose components came from the delimited codec (values are raw).
pub struct OptionalItem;
impl FieldCodec<ItemStack> for OptionalItem {
    fn enc(v: &ItemStack, w: &mut Vec<u8>) {
        if v.is_empty() {
            w.put_varint(0);
            return;
        }
        w.put_varint(v.count);
        w.put_varint(v.item);
        w.put_varint(v.added.len() as i32);
        w.put_varint(v.removed.len() as i32);
        for c in &v.added {
            w.put_varint(c.type_id);
            w.extend_from_slice(&c.data);
        }
        for r in &v.removed {
            w.put_varint(*r);
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<ItemStack> {
        let count = r.varint()?;
        if count <= 0 {
            return Ok(ItemStack::EMPTY);
        }
        let item = r.varint()?;
        let added = r.count("component patch", 256, 0)?;
        let removed = r.count("component patch", 256, 0)?;
        if added > 0 {
            // Non-delimited values cannot be skipped without each component's codec.
            return Err(ProtoError::Other("unimplemented: decoding non-delimited item components".into()));
        }
        let mut rem = Vec::with_capacity(removed);
        for _ in 0..removed {
            rem.push(r.varint()?);
        }
        Ok(ItemStack { item, count, added: Vec::new(), removed: rem })
    }
}

/// vanilla `ItemStack.OPTIONAL_UNTRUSTED_STREAM_CODEC` (each component value length-prefixed).
pub struct UntrustedItem;
impl FieldCodec<ItemStack> for UntrustedItem {
    fn enc(v: &ItemStack, w: &mut Vec<u8>) {
        if v.is_empty() {
            w.put_varint(0);
            return;
        }
        w.put_varint(v.count);
        w.put_varint(v.item);
        w.put_varint(v.added.len() as i32);
        w.put_varint(v.removed.len() as i32);
        for c in &v.added {
            w.put_varint(c.type_id);
            w.put_byte_array(&c.data);
        }
        for r in &v.removed {
            w.put_varint(*r);
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<ItemStack> {
        let count = r.varint()?;
        if count <= 0 {
            return Ok(ItemStack::EMPTY);
        }
        let item = r.varint()?;
        if item < 0 || item as usize >= mc_data::registries::ITEM.len() {
            return Err(ProtoError::InvalidValue { what: "item id", value: item as i64 });
        }
        let n_add = r.count("component patch", 256, 1)?;
        let n_rem = r.count("component patch", 256, 0)?;
        let mut added = Vec::with_capacity(n_add);
        for _ in 0..n_add {
            let type_id = r.varint()?;
            let len = r.count("component value", r.remaining(), 1)?;
            added.push(RawComponent { type_id, data: r.bytes(len)?.to_vec() });
        }
        let mut removed = Vec::with_capacity(n_rem);
        for _ in 0..n_rem {
            removed.push(r.varint()?);
        }
        Ok(ItemStack { item, count, added, removed })
    }
}

/// `InteractionHand` (varint id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Main = 0,
    Off = 1,
}

impl Encode for Hand {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(*self as i32);
    }
}
impl Decode for Hand {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(match r.varint()? {
            1 => Hand::Off,
            _ => Hand::Main, // ByIdMap ZERO strategy
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lpvec3_round_trip() {
        for v in [
            Vec3::ZERO,
            Vec3::new(0.1, -0.5, 0.25),
            Vec3::new(3.9, 0.0, -2.0),
            Vec3::new(100.0, -1000.0, 5.5),
        ] {
            let mut w = Vec::new();
            LpVec3::enc(&v, &mut w);
            let d = LpVec3::dec(&mut Reader::new(&w)).unwrap();
            let len = v.x.abs().max(v.y.abs()).max(v.z.abs()).ceil().max(1.0);
            let tol = len * 2.0 / 32766.0;
            assert!((d.x - v.x).abs() <= tol && (d.y - v.y).abs() <= tol && (d.z - v.z).abs() <= tol, "{v:?} -> {d:?}");
        }
    }

    #[test]
    fn bitset_bytes() {
        let mut b = BitSet::new();
        b.set(0);
        b.set(9);
        assert_eq!(b.to_bytes(), vec![0x01, 0x02]);
        assert_eq!(BitSet::from_bytes(&[0x01, 0x02]).0, b.0);
        assert!(BitSet::new().to_bytes().is_empty());
    }

    #[test]
    fn java_round_matches() {
        assert_eq!(java_round(0.49999999999999994), 0);
        assert_eq!(java_round(2.5), 3);
        assert_eq!(java_round(-2.5), -2);
        assert_eq!(java_round(f64::NAN), 0);
    }

    #[test]
    fn untrusted_item_round_trip() {
        let it = ItemStack {
            item: 1,
            count: 64,
            added: vec![RawComponent { type_id: 5, data: vec![1, 2, 3] }],
            removed: vec![7],
        };
        let mut w = Vec::new();
        UntrustedItem::enc(&it, &mut w);
        assert_eq!(UntrustedItem::dec(&mut Reader::new(&w)).unwrap(), it);
        let mut w = Vec::new();
        UntrustedItem::enc(&ItemStack::EMPTY, &mut w);
        assert_eq!(w, vec![0]);
    }
}
