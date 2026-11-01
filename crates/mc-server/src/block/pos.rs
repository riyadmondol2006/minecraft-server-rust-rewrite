//! vanilla `BlockPos` helpers missing on the protocol type (`above`, `below`, `north`, ...,
//! `offset`, `relative(dir, n)`).
//!
//! OWNERSHIP: agent B.

use mc_protocol::types::{BlockPos, Direction};

pub trait PosExt: Sized + Copy {
    fn above(self) -> Self;
    fn below(self) -> Self;
    fn north(self) -> Self;
    fn south(self) -> Self;
    fn west(self) -> Self;
    fn east(self) -> Self;
    fn above_n(self, n: i32) -> Self;
    fn below_n(self, n: i32) -> Self;
    fn offset(self, dx: i32, dy: i32, dz: i32) -> Self;
    /// vanilla `relative(direction, n)`
    fn relative_n(self, d: Direction, n: i32) -> Self;
    /// vanilla `distManhattan`
    fn dist_manhattan(self, o: Self) -> i32;
    /// vanilla `distSqr` (block corners, as doubles)
    fn dist_sqr(self, o: Self) -> f64;
}

impl PosExt for BlockPos {
    #[inline]
    fn above(self) -> Self {
        BlockPos::new(self.x, self.y + 1, self.z)
    }
    #[inline]
    fn below(self) -> Self {
        BlockPos::new(self.x, self.y - 1, self.z)
    }
    #[inline]
    fn north(self) -> Self {
        BlockPos::new(self.x, self.y, self.z - 1)
    }
    #[inline]
    fn south(self) -> Self {
        BlockPos::new(self.x, self.y, self.z + 1)
    }
    #[inline]
    fn west(self) -> Self {
        BlockPos::new(self.x - 1, self.y, self.z)
    }
    #[inline]
    fn east(self) -> Self {
        BlockPos::new(self.x + 1, self.y, self.z)
    }
    #[inline]
    fn above_n(self, n: i32) -> Self {
        BlockPos::new(self.x, self.y + n, self.z)
    }
    #[inline]
    fn below_n(self, n: i32) -> Self {
        BlockPos::new(self.x, self.y - n, self.z)
    }
    #[inline]
    fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        BlockPos::new(self.x + dx, self.y + dy, self.z + dz)
    }
    #[inline]
    fn relative_n(self, d: Direction, n: i32) -> Self {
        let (dx, dy, dz) = d.offset();
        BlockPos::new(self.x + dx * n, self.y + dy * n, self.z + dz * n)
    }
    #[inline]
    fn dist_manhattan(self, o: Self) -> i32 {
        (self.x - o.x).abs() + (self.y - o.y).abs() + (self.z - o.z).abs()
    }
    #[inline]
    fn dist_sqr(self, o: Self) -> f64 {
        let (dx, dy, dz) = ((self.x - o.x) as f64, (self.y - o.y) as f64, (self.z - o.z) as f64);
        dx * dx + dy * dy + dz * dz
    }
}
