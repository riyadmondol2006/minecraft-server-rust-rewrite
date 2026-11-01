//! vanilla: `DensityVolume` — a regular 3D grid of block positions (y fastest, then x, then z).

use crate::mth;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DensityVolume {
    pub size_x: i32,
    pub size_y: i32,
    pub size_z: i32,
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub step_x: i32,
    pub step_y: i32,
    pub step_z: i32,
}

impl DensityVolume {
    /// Panics (debug) on non-positive sizes/steps; callers construct volumes from trusted values.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn new(
        size_x: i32,
        size_y: i32,
        size_z: i32,
        min_x: i32,
        min_y: i32,
        min_z: i32,
        step_x: i32,
        step_y: i32,
        step_z: i32,
    ) -> Self {
        debug_assert!(size_x > 0 && size_y > 0 && size_z > 0, "bad volume size");
        debug_assert!(step_x > 0 && step_y > 0 && step_z > 0, "bad volume step");
        DensityVolume { size_x, size_y, size_z, min_x, min_y, min_z, step_x, step_y, step_z }
    }
    #[inline]
    pub fn unit(size_x: i32, size_y: i32, size_z: i32, min_x: i32, min_y: i32, min_z: i32) -> Self {
        Self::new(size_x, size_y, size_z, min_x, min_y, min_z, 1, 1, 1)
    }
    #[inline(always)]
    pub fn index_unchecked(&self, ix: i32, iy: i32, iz: i32) -> usize {
        (iy + (ix + iz * self.size_x) * self.size_y) as usize
    }
    #[inline(always)]
    pub fn block_x(&self, i: i32) -> i32 {
        self.min_x + i * self.step_x
    }
    #[inline(always)]
    pub fn block_y(&self, i: i32) -> i32 {
        self.min_y + i * self.step_y
    }
    #[inline(always)]
    pub fn block_z(&self, i: i32) -> i32 {
        self.min_z + i * self.step_z
    }
    #[inline]
    pub fn max_block_x(&self) -> i32 {
        self.min_x + self.size_x * self.step_x - 1
    }
    #[inline]
    pub fn max_block_y(&self) -> i32 {
        self.min_y + self.size_y * self.step_y - 1
    }
    #[inline]
    pub fn max_block_z(&self) -> i32 {
        self.min_z + self.size_z * self.step_z - 1
    }
    #[inline(always)]
    pub fn size(&self) -> usize {
        (self.size_x * self.size_y * self.size_z) as usize
    }
    fn contains_relative(&self, rx: i32, ry: i32, rz: i32) -> bool {
        rx >= 0
            && ry >= 0
            && rz >= 0
            && rx < self.size_x * self.step_x
            && ry < self.size_y * self.step_y
            && rz < self.size_z * self.step_z
            && mth::floor_mod(rx, self.step_x) == 0
            && mth::floor_mod(ry, self.step_y) == 0
            && mth::floor_mod(rz, self.step_z) == 0
    }
    /// vanilla: `DensityVolume.indexOfBlock` (`None` = `NO_BLOCK`).
    #[inline]
    pub fn index_of_block(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let rx = x.wrapping_sub(self.min_x);
        let ry = y.wrapping_sub(self.min_y);
        let rz = z.wrapping_sub(self.min_z);
        if self.step_x == 1 && self.step_y == 1 && self.step_z == 1 {
            if rx >= 0 && ry >= 0 && rz >= 0 && rx < self.size_x && ry < self.size_y && rz < self.size_z {
                return Some(self.index_unchecked(rx, ry, rz));
            }
            return None;
        }
        if self.contains_relative(rx, ry, rz) {
            Some(self.index_unchecked(
                mth::floor_div(rx, self.step_x),
                mth::floor_div(ry, self.step_y),
                mth::floor_div(rz, self.step_z),
            ))
        } else {
            None
        }
    }
    /// vanilla: `DensityVolume.intersects(BoundingBox)`.
    pub fn intersects(&self, min: [i32; 3], max: [i32; 3]) -> bool {
        self.max_block_x() >= min[0]
            && self.min_x <= max[0]
            && self.max_block_z() >= min[2]
            && self.min_z <= max[2]
            && self.max_block_y() >= min[1]
            && self.min_y <= max[1]
    }
}
