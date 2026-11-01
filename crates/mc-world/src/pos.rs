use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const ZERO: BlockPos = BlockPos { x: 0, y: 0, z: 0 };
    #[inline]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }
    #[inline]
    pub const fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        BlockPos {
            x: self.x + dx,
            y: self.y + dy,
            z: self.z + dz,
        }
    }
    #[inline]
    pub const fn above(self) -> Self {
        self.offset(0, 1, 0)
    }
    #[inline]
    pub const fn below(self) -> Self {
        self.offset(0, -1, 0)
    }
    #[inline]
    pub const fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x >> 4,
            z: self.z >> 4,
        }
    }
    #[inline]
    pub const fn section(self) -> SectionPos {
        SectionPos {
            x: self.x >> 4,
            y: self.y >> 4,
            z: self.z >> 4,
        }
    }
    /// Vanilla `BlockPos.asLong` packing (26 bits X, 26 bits Z, 12 bits Y).
    #[inline]
    pub const fn as_long(self) -> i64 {
        ((self.x as i64 & 0x3FF_FFFF) << 38)
            | ((self.z as i64 & 0x3FF_FFFF) << 12)
            | (self.y as i64 & 0xFFF)
    }
    #[inline]
    pub const fn from_long(v: i64) -> Self {
        BlockPos {
            x: (v >> 38) as i32,
            y: ((v << 52) >> 52) as i32,
            z: ((v << 26) >> 38) as i32,
        }
    }
    pub fn dist_sqr(self, o: BlockPos) -> i64 {
        let dx = (self.x - o.x) as i64;
        let dy = (self.y - o.y) as i64;
        let dz = (self.z - o.z) as i64;
        dx * dx + dy * dy + dz * dz
    }
}

impl fmt::Display for BlockPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}, {}", self.x, self.y, self.z)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    #[inline]
    pub const fn new(x: i32, z: i32) -> Self {
        ChunkPos { x, z }
    }
    /// Vanilla `ChunkPos.toLong`: x in low 32 bits, z in high 32 bits.
    #[inline]
    pub const fn as_long(self) -> i64 {
        (self.x as u32 as i64) | ((self.z as u32 as i64) << 32)
    }
    #[inline]
    pub const fn from_long(v: i64) -> Self {
        ChunkPos {
            x: v as i32,
            z: (v >> 32) as i32,
        }
    }
    #[inline]
    pub const fn min_block_x(self) -> i32 {
        self.x << 4
    }
    #[inline]
    pub const fn min_block_z(self) -> i32 {
        self.z << 4
    }
    #[inline]
    pub const fn region(self) -> (i32, i32) {
        (self.x >> 5, self.z >> 5)
    }
    /// Chebyshev distance in chunks.
    #[inline]
    pub fn chebyshev(self, o: ChunkPos) -> i32 {
        (self.x - o.x).abs().max((self.z - o.z).abs())
    }
}

impl fmt::Display for ChunkPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}, {}]", self.x, self.z)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct SectionPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl SectionPos {
    /// Vanilla `SectionPos.asLong` (22 bits X, 22 bits Z, 20 bits Y).
    #[inline]
    pub const fn as_long(self) -> i64 {
        ((self.x as i64 & 0x3F_FFFF) << 42)
            | ((self.z as i64 & 0x3F_FFFF) << 20)
            | (self.y as i64 & 0xF_FFFF)
    }
    #[inline]
    pub const fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x,
            z: self.z,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packing() {
        for p in [
            BlockPos::new(-30_000_000, -64, 29_999_999),
            BlockPos::new(1, 2047, -1),
            BlockPos::new(0, -2048, 0),
        ] {
            assert_eq!(BlockPos::from_long(p.as_long()), p);
        }
        let c = ChunkPos::new(-5, 7);
        assert_eq!(ChunkPos::from_long(c.as_long()), c);
    }
}
