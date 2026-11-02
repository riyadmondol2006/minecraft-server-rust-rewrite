//! vanilla: `BoundingBox` (inclusive integer box). Shared with the structure module.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl BoundingBox {
    pub fn new(min_x: i32, min_y: i32, min_z: i32, max_x: i32, max_y: i32, max_z: i32) -> Self {
        BoundingBox { min_x, min_y, min_z, max_x, max_y, max_z }
    }
    /// vanilla: `BoundingBox.isInside(x, y, z)`.
    #[inline]
    pub fn is_inside(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x && x <= self.max_x && z >= self.min_z && z <= self.max_z && y >= self.min_y && y <= self.max_y
    }
    /// vanilla: `BoundingBox.intersects`.
    pub fn intersects(&self, o: &BoundingBox) -> bool {
        self.max_x >= o.min_x
            && self.min_x <= o.max_x
            && self.max_z >= o.min_z
            && self.min_z <= o.max_z
            && self.max_y >= o.min_y
            && self.min_y <= o.max_y
    }
    /// vanilla: `BoundingBox.encapsulate(pos)` (returns the grown box).
    pub fn encapsulate(&self, x: i32, y: i32, z: i32) -> BoundingBox {
        BoundingBox {
            min_x: self.min_x.min(x),
            min_y: self.min_y.min(y),
            min_z: self.min_z.min(z),
            max_x: self.max_x.max(x),
            max_y: self.max_y.max(y),
            max_z: self.max_z.max(z),
        }
    }
    pub fn x_span(&self) -> i32 {
        self.max_x - self.min_x + 1
    }
    pub fn y_span(&self) -> i32 {
        self.max_y - self.min_y + 1
    }
    pub fn z_span(&self) -> i32 {
        self.max_z - self.min_z + 1
    }
}
