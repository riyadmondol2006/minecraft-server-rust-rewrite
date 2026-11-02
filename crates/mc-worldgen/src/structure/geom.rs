//! Block positions, directions, rotations, mirrors and bounding boxes with vanilla semantics
//! (`BlockPos`, `Direction`, `Rotation`, `Mirror`, `FrontAndTop`, `BoundingBox`).

use std::fmt;

/// vanilla: `BlockPos` (immutable value type).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl fmt::Debug for BlockPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {}, {})", self.x, self.y, self.z)
    }
}

impl BlockPos {
    pub const ZERO: BlockPos = BlockPos { x: 0, y: 0, z: 0 };
    #[inline]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }
    #[inline]
    pub fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        BlockPos::new(self.x.wrapping_add(dx), self.y.wrapping_add(dy), self.z.wrapping_add(dz))
    }
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, o: BlockPos) -> Self {
        self.offset(o.x, o.y, o.z)
    }
    #[inline]
    pub fn subtract(self, o: BlockPos) -> Self {
        BlockPos::new(self.x.wrapping_sub(o.x), self.y.wrapping_sub(o.y), self.z.wrapping_sub(o.z))
    }
    #[inline]
    pub fn relative(self, d: Direction) -> Self {
        let (sx, sy, sz) = d.step();
        self.offset(sx, sy, sz)
    }
    #[inline]
    pub fn relative_n(self, d: Direction, n: i32) -> Self {
        let (sx, sy, sz) = d.step();
        self.offset(sx.wrapping_mul(n), sy.wrapping_mul(n), sz.wrapping_mul(n))
    }
    #[inline]
    pub fn above(self) -> Self {
        self.offset(0, 1, 0)
    }
    #[inline]
    pub fn below(self) -> Self {
        self.offset(0, -1, 0)
    }
    /// vanilla: `BlockPos.asLong` (26 bits x, 26 bits z, 12 bits y).
    pub fn as_long(self) -> i64 {
        crate::mth::block_pos_as_long(self.x, self.y, self.z)
    }
    /// vanilla: `Vec3i.distSqr` (distance between block corners, as double).
    pub fn dist_sqr(self, o: BlockPos) -> f64 {
        let dx = self.x as f64 - o.x as f64;
        let dy = self.y as f64 - o.y as f64;
        let dz = self.z as f64 - o.z as f64;
        dx * dx + dy * dy + dz * dz
    }
    /// vanilla: `Vec3i.compareTo` (y, then z, then x).
    pub fn vanilla_cmp(&self, o: &BlockPos) -> std::cmp::Ordering {
        self.y.cmp(&o.y).then(self.z.cmp(&o.z)).then(self.x.cmp(&o.x))
    }
}

/// vanilla: `Direction` (ordinal order DOWN, UP, NORTH, SOUTH, WEST, EAST).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Direction {
    pub const ALL: [Direction; 6] = [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East];
    /// vanilla: `Direction.Plane.HORIZONTAL` face order.
    pub const HORIZONTAL: [Direction; 4] = [Direction::North, Direction::East, Direction::South, Direction::West];

    #[inline]
    pub fn ordinal(self) -> usize {
        self as usize
    }
    pub fn from_ordinal(i: usize) -> Direction {
        Self::ALL[i % 6]
    }
    #[inline]
    pub fn step(self) -> (i32, i32, i32) {
        match self {
            Direction::Down => (0, -1, 0),
            Direction::Up => (0, 1, 0),
            Direction::North => (0, 0, -1),
            Direction::South => (0, 0, 1),
            Direction::West => (-1, 0, 0),
            Direction::East => (1, 0, 0),
        }
    }
    pub fn step_x(self) -> i32 {
        self.step().0
    }
    pub fn step_y(self) -> i32 {
        self.step().1
    }
    pub fn step_z(self) -> i32 {
        self.step().2
    }
    pub fn axis(self) -> Axis {
        match self {
            Direction::Down | Direction::Up => Axis::Y,
            Direction::North | Direction::South => Axis::Z,
            Direction::West | Direction::East => Axis::X,
        }
    }
    pub fn is_horizontal(self) -> bool {
        self.axis() != Axis::Y
    }
    pub fn opposite(self) -> Direction {
        match self {
            Direction::Down => Direction::Up,
            Direction::Up => Direction::Down,
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }
    /// vanilla: `Direction.getClockWise` (around Y; throws for vertical directions).
    pub fn clockwise(self) -> Direction {
        match self {
            Direction::North => Direction::East,
            Direction::South => Direction::West,
            Direction::West => Direction::North,
            Direction::East => Direction::South,
            d => d,
        }
    }
    pub fn counter_clockwise(self) -> Direction {
        match self {
            Direction::North => Direction::West,
            Direction::South => Direction::East,
            Direction::West => Direction::South,
            Direction::East => Direction::North,
            d => d,
        }
    }
    /// vanilla: `Direction.get2DDataValue` (SOUTH 0, WEST 1, NORTH 2, EAST 3; vertical -1).
    pub fn data_2d(self) -> i32 {
        match self {
            Direction::South => 0,
            Direction::West => 1,
            Direction::North => 2,
            Direction::East => 3,
            _ => -1,
        }
    }
    /// vanilla: `Direction.from2DDataValue`.
    pub fn from_2d(data: i32) -> Direction {
        [Direction::South, Direction::West, Direction::North, Direction::East][(data % 4).unsigned_abs() as usize]
    }
    /// vanilla: `Direction.from3DDataValue` (`BY_3D_DATA[abs(data % 6)]`).
    pub fn from_3d(data: i32) -> Direction {
        Self::from_ordinal((data % 6).unsigned_abs() as usize)
    }
    /// vanilla: `Direction.get3DDataValue` (= ordinal).
    pub fn data_3d(self) -> i32 {
        self as i32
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
    pub fn from_name(s: &str) -> Option<Direction> {
        Some(match s {
            "down" => Direction::Down,
            "up" => Direction::Up,
            "north" => Direction::North,
            "south" => Direction::South,
            "west" => Direction::West,
            "east" => Direction::East,
            _ => return None,
        })
    }
    /// vanilla: `Direction.Plane.HORIZONTAL.getRandomDirection`.
    pub fn random_horizontal(r: &mut dyn super::rand::Rng) -> Direction {
        Self::HORIZONTAL[r.next_int_bound(4) as usize]
    }
}

/// vanilla: `Rotation`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Rotation {
    None,
    Clockwise90,
    Clockwise180,
    CounterClockwise90,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Rotation::None, Rotation::Clockwise90, Rotation::Clockwise180, Rotation::CounterClockwise90];
    pub fn ordinal(self) -> usize {
        self as usize
    }
    /// vanilla: `Rotation.getRotated`.
    pub fn rotated(self, by: Rotation) -> Rotation {
        Self::ALL[(self.ordinal() + by.ordinal()) % 4]
    }
    /// vanilla: `Rotation.rotate(Direction)`.
    pub fn rotate(self, d: Direction) -> Direction {
        if d.axis() == Axis::Y {
            return d;
        }
        match self {
            Rotation::None => d,
            Rotation::Clockwise90 => d.clockwise(),
            Rotation::Clockwise180 => d.opposite(),
            Rotation::CounterClockwise90 => d.counter_clockwise(),
        }
    }
    /// vanilla: `Rotation.rotate(int rotation, int steps)`.
    pub fn rotate_steps(self, rotation: i32, steps: i32) -> i32 {
        match self {
            Rotation::None => rotation,
            Rotation::Clockwise90 => (rotation + steps / 4) % steps,
            Rotation::Clockwise180 => (rotation + steps / 2) % steps,
            Rotation::CounterClockwise90 => (rotation + steps * 3 / 4) % steps,
        }
    }
    /// vanilla: `Rotation.getRandom`.
    pub fn random(r: &mut dyn super::rand::Rng) -> Rotation {
        Self::ALL[r.next_int_bound(4) as usize]
    }
    /// vanilla: `Rotation.getShuffled` (`Util.shuffledCopy(values())`).
    pub fn shuffled(r: &mut dyn super::rand::Rng) -> [Rotation; 4] {
        let mut v = Self::ALL;
        super::rand::shuffle(&mut v, r);
        v
    }
    /// Serialized names (`Rotation.CODEC`).
    pub fn name(self) -> &'static str {
        match self {
            Rotation::None => "none",
            Rotation::Clockwise90 => "clockwise_90",
            Rotation::Clockwise180 => "180",
            Rotation::CounterClockwise90 => "counterclockwise_90",
        }
    }
    /// Enum constant names (`Rotation.LEGACY_CODEC`, used in piece NBT).
    pub fn legacy_name(self) -> &'static str {
        match self {
            Rotation::None => "NONE",
            Rotation::Clockwise90 => "CLOCKWISE_90",
            Rotation::Clockwise180 => "CLOCKWISE_180",
            Rotation::CounterClockwise90 => "COUNTERCLOCKWISE_90",
        }
    }
    pub fn from_legacy_name(s: &str) -> Option<Rotation> {
        Self::ALL.into_iter().find(|r| r.legacy_name() == s)
    }
}

/// vanilla: `Mirror`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mirror {
    None,
    LeftRight,
    FrontBack,
}

impl Mirror {
    pub const ALL: [Mirror; 3] = [Mirror::None, Mirror::LeftRight, Mirror::FrontBack];
    /// vanilla: `Mirror.mirror(int rotation, int steps)`.
    pub fn mirror_steps(self, rotation: i32, steps: i32) -> i32 {
        let half = steps / 2;
        let corrected = if rotation > half { rotation - steps } else { rotation };
        match self {
            Mirror::LeftRight => (half - corrected + steps) % steps,
            Mirror::FrontBack => (steps - corrected) % steps,
            Mirror::None => rotation,
        }
    }
    /// vanilla: `Mirror.getRotation(Direction)`.
    pub fn rotation_for(self, d: Direction) -> Rotation {
        let a = d.axis();
        if (self == Mirror::LeftRight && a == Axis::Z) || (self == Mirror::FrontBack && a == Axis::X) {
            Rotation::Clockwise180
        } else {
            Rotation::None
        }
    }
    /// vanilla: `Mirror.mirror(Direction)`.
    pub fn mirror(self, d: Direction) -> Direction {
        if (self == Mirror::FrontBack && d.axis() == Axis::X) || (self == Mirror::LeftRight && d.axis() == Axis::Z) {
            d.opposite()
        } else {
            d
        }
    }
    pub fn legacy_name(self) -> &'static str {
        match self {
            Mirror::None => "NONE",
            Mirror::LeftRight => "LEFT_RIGHT",
            Mirror::FrontBack => "FRONT_BACK",
        }
    }
    pub fn from_legacy_name(s: &str) -> Option<Mirror> {
        Self::ALL.into_iter().find(|m| m.legacy_name() == s)
    }
}

/// vanilla: `BoundingBox` (inclusive integer box; mutable like vanilla's deprecated mutators).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl fmt::Debug for BoundingBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BB[{} {} {} .. {} {} {}]", self.min_x, self.min_y, self.min_z, self.max_x, self.max_y, self.max_z)
    }
}

impl BoundingBox {
    /// vanilla constructor (inverted bounds are swapped, as vanilla does after logging).
    pub fn new(min_x: i32, min_y: i32, min_z: i32, max_x: i32, max_y: i32, max_z: i32) -> Self {
        if max_x < min_x || max_y < min_y || max_z < min_z {
            return BoundingBox {
                min_x: min_x.min(max_x),
                min_y: min_y.min(max_y),
                min_z: min_z.min(max_z),
                max_x: min_x.max(max_x),
                max_y: min_y.max(max_y),
                max_z: min_z.max(max_z),
            };
        }
        BoundingBox { min_x, min_y, min_z, max_x, max_y, max_z }
    }
    pub fn at(p: BlockPos) -> Self {
        BoundingBox::new(p.x, p.y, p.z, p.x, p.y, p.z)
    }
    pub fn from_corners(a: BlockPos, b: BlockPos) -> Self {
        BoundingBox::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z), a.x.max(b.x), a.y.max(b.y), a.z.max(b.z))
    }
    pub fn infinite() -> Self {
        BoundingBox::new(i32::MIN, i32::MIN, i32::MIN, i32::MAX, i32::MAX, i32::MAX)
    }
    /// vanilla: `BoundingBox.orientBox`.
    #[allow(clippy::too_many_arguments)]
    pub fn orient_box(
        foot_x: i32,
        foot_y: i32,
        foot_z: i32,
        off_x: i32,
        off_y: i32,
        off_z: i32,
        width: i32,
        height: i32,
        depth: i32,
        direction: Direction,
    ) -> Self {
        match direction {
            Direction::North => BoundingBox::new(
                foot_x + off_x,
                foot_y + off_y,
                foot_z - depth + 1 + off_z,
                foot_x + width - 1 + off_x,
                foot_y + height - 1 + off_y,
                foot_z + off_z,
            ),
            Direction::West => BoundingBox::new(
                foot_x - depth + 1 + off_z,
                foot_y + off_y,
                foot_z + off_x,
                foot_x + off_z,
                foot_y + height - 1 + off_y,
                foot_z + width - 1 + off_x,
            ),
            Direction::East => BoundingBox::new(
                foot_x + off_z,
                foot_y + off_y,
                foot_z + off_x,
                foot_x + depth - 1 + off_z,
                foot_y + height - 1 + off_y,
                foot_z + width - 1 + off_x,
            ),
            _ => BoundingBox::new(
                foot_x + off_x,
                foot_y + off_y,
                foot_z + off_z,
                foot_x + width - 1 + off_x,
                foot_y + height - 1 + off_y,
                foot_z + depth - 1 + off_z,
            ),
        }
    }
    #[inline]
    pub fn intersects(&self, o: &BoundingBox) -> bool {
        self.max_x >= o.min_x
            && self.min_x <= o.max_x
            && self.max_z >= o.min_z
            && self.min_z <= o.max_z
            && self.max_y >= o.min_y
            && self.min_y <= o.max_y
    }
    #[inline]
    pub fn intersects_xz(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> bool {
        self.max_x >= min_x && self.min_x <= max_x && self.max_z >= min_z && self.min_z <= max_z
    }
    pub fn encapsulate(&mut self, o: &BoundingBox) -> &mut Self {
        self.min_x = self.min_x.min(o.min_x);
        self.min_y = self.min_y.min(o.min_y);
        self.min_z = self.min_z.min(o.min_z);
        self.max_x = self.max_x.max(o.max_x);
        self.max_y = self.max_y.max(o.max_y);
        self.max_z = self.max_z.max(o.max_z);
        self
    }
    pub fn encapsulate_pos(&mut self, p: BlockPos) -> &mut Self {
        self.min_x = self.min_x.min(p.x);
        self.min_y = self.min_y.min(p.y);
        self.min_z = self.min_z.min(p.z);
        self.max_x = self.max_x.max(p.x);
        self.max_y = self.max_y.max(p.y);
        self.max_z = self.max_z.max(p.z);
        self
    }
    pub fn encapsulating(a: &BoundingBox, b: &BoundingBox) -> BoundingBox {
        BoundingBox::new(
            a.min_x.min(b.min_x),
            a.min_y.min(b.min_y),
            a.min_z.min(b.min_z),
            a.max_x.max(b.max_x),
            a.max_y.max(b.max_y),
            a.max_z.max(b.max_z),
        )
    }
    /// vanilla: `BoundingBox.encapsulatingBoxes`.
    pub fn encapsulating_boxes<'a>(mut it: impl Iterator<Item = &'a BoundingBox>) -> Option<BoundingBox> {
        let first = *it.next()?;
        let mut r = BoundingBox::new(first.min_x, first.min_y, first.min_z, first.max_x, first.max_y, first.max_z);
        for b in it {
            r.encapsulate(b);
        }
        Some(r)
    }
    pub fn move_by(&mut self, dx: i32, dy: i32, dz: i32) -> &mut Self {
        self.min_x = self.min_x.wrapping_add(dx);
        self.min_y = self.min_y.wrapping_add(dy);
        self.min_z = self.min_z.wrapping_add(dz);
        self.max_x = self.max_x.wrapping_add(dx);
        self.max_y = self.max_y.wrapping_add(dy);
        self.max_z = self.max_z.wrapping_add(dz);
        self
    }
    pub fn moved(&self, dx: i32, dy: i32, dz: i32) -> BoundingBox {
        BoundingBox::new(self.min_x + dx, self.min_y + dy, self.min_z + dz, self.max_x + dx, self.max_y + dy, self.max_z + dz)
    }
    pub fn inflated_by(&self, d: i32) -> BoundingBox {
        self.inflated_by3(d, d, d)
    }
    pub fn inflated_by3(&self, ix: i32, iy: i32, iz: i32) -> BoundingBox {
        BoundingBox::new(self.min_x - ix, self.min_y - iy, self.min_z - iz, self.max_x + ix, self.max_y + iy, self.max_z + iz)
    }
    #[inline]
    pub fn is_inside(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x && x <= self.max_x && z >= self.min_z && z <= self.max_z && y >= self.min_y && y <= self.max_y
    }
    #[inline]
    pub fn is_inside_pos(&self, p: BlockPos) -> bool {
        self.is_inside(p.x, p.y, p.z)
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
    /// vanilla: `BoundingBox.getCenter`.
    pub fn center(&self) -> BlockPos {
        BlockPos::new(
            self.min_x + (self.max_x - self.min_x + 1) / 2,
            self.min_y + (self.max_y - self.min_y + 1) / 2,
            self.min_z + (self.max_z - self.min_z + 1) / 2,
        )
    }
    pub fn to_array(&self) -> [i32; 6] {
        [self.min_x, self.min_y, self.min_z, self.max_x, self.max_y, self.max_z]
    }
    pub fn from_array(a: &[i32]) -> Option<BoundingBox> {
        if a.len() != 6 {
            return None;
        }
        Some(BoundingBox::new(a[0], a[1], a[2], a[3], a[4], a[5]))
    }
}

/// vanilla: `FrontAndTop` (jigsaw / crafter orientation).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FrontAndTop {
    pub front: Direction,
    pub top: Direction,
}

impl FrontAndTop {
    pub fn parse(s: &str) -> Option<FrontAndTop> {
        let (f, t) = s.split_once('_')?;
        Some(FrontAndTop { front: Direction::from_name(f)?, top: Direction::from_name(t)? })
    }
    pub fn name(self) -> String {
        format!("{}_{}", self.front.name(), self.top.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_and_mirrors() {
        assert_eq!(Rotation::Clockwise90.rotate(Direction::North), Direction::East);
        assert_eq!(Rotation::CounterClockwise90.rotate(Direction::North), Direction::West);
        assert_eq!(Rotation::Clockwise90.rotate_steps(15, 16), 3);
        assert_eq!(Mirror::LeftRight.mirror_steps(3, 16), 5);
        assert_eq!(Mirror::FrontBack.mirror_steps(3, 16), 13);
        assert_eq!(Direction::from_2d(-1), Direction::West);
        assert_eq!(Rotation::Clockwise90.rotated(Rotation::CounterClockwise90), Rotation::None);
        let b = BoundingBox::new(0, 0, 0, 4, 4, 4);
        assert_eq!(b.center(), BlockPos::new(2, 2, 2));
        assert_eq!(BoundingBox::new(5, 0, 0, 0, 1, 1), BoundingBox::new(0, 0, 0, 5, 1, 1));
    }
}
