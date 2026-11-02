//! vanilla `VoxelShape` (ArrayVoxelShape / CubeVoxelShape) as a coordinate grid with a set of
//! full cells, and a literal port of `VoxelShape.collideX`.
//!
//! mc-data stores every distinct block shape as the boxes vanilla's `toAabbs()` produced; the
//! grid is rebuilt from their boundaries. For an entity that does not already overlap the shape,
//! `collide` equals vanilla exactly (it depends only on where full cells start/end); when the
//! moving box already overlaps the shape, vanilla's interior grid lines can differ from the
//! rebuilt ones (documented approximation, entities stuck inside blocks only).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::sync::{Arc, OnceLock};

use mc_data::BlockState;

use super::{Aabb, Axis};

/// A shape grid in local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    /// Sorted cell boundaries per axis (`len = cells + 1`); empty for the empty shape.
    pub coords: [Vec<f64>; 3],
    sizes: [usize; 3],
    full: Vec<u64>,
}

impl Grid {
    pub fn empty() -> Grid {
        Grid { coords: [Vec::new(), Vec::new(), Vec::new()], sizes: [0; 3], full: Vec::new() }
    }

    /// Union of boxes (vanilla `Shapes.or` of `Shapes.box`es).
    pub fn from_boxes(boxes: impl IntoIterator<Item = Aabb>) -> Grid {
        let boxes: Vec<Aabb> = boxes
            .into_iter()
            // vanilla Shapes.create: degenerate boxes (< EPSILON on an axis) are empty
            .filter(|b| (0..3).all(|i| b.max[i] - b.min[i] >= 1.0E-7))
            .collect();
        if boxes.is_empty() {
            return Grid::empty();
        }
        let mut coords: [Vec<f64>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (i, c) in coords.iter_mut().enumerate() {
            for b in &boxes {
                c.push(b.min[i]);
                c.push(b.max[i]);
            }
            c.sort_by(|a, b| a.total_cmp(b));
            c.dedup();
        }
        let sizes = [coords[0].len() - 1, coords[1].len() - 1, coords[2].len() - 1];
        let n = sizes[0] * sizes[1] * sizes[2];
        let mut g = Grid { coords, sizes, full: vec![0; n.div_ceil(64)] };
        for b in &boxes {
            let r: [(usize, usize); 3] = std::array::from_fn(|i| {
                let lo = g.coords[i].iter().position(|v| *v == b.min[i]).unwrap_or(0);
                let hi = g.coords[i].iter().position(|v| *v == b.max[i]).unwrap_or(0);
                (lo, hi)
            });
            for x in r[0].0..r[0].1 {
                for y in r[1].0..r[1].1 {
                    for z in r[2].0..r[2].1 {
                        let k = g.index(x, y, z);
                        g.full[k / 64] |= 1 << (k % 64);
                    }
                }
            }
        }
        g
    }

    /// `Shapes.join(INFINITY, box(minX, -inf, minZ, maxX, +inf, maxZ), ONLY_FIRST)`.
    pub fn outside_of(min_x: f64, min_z: f64, max_x: f64, max_z: f64) -> Grid {
        let coords = [
            vec![f64::NEG_INFINITY, min_x, max_x, f64::INFINITY],
            vec![f64::NEG_INFINITY, f64::INFINITY],
            vec![f64::NEG_INFINITY, min_z, max_z, f64::INFINITY],
        ];
        let sizes = [3, 1, 3];
        let mut g = Grid { coords, sizes, full: vec![0; 1] };
        for x in 0..3 {
            for z in 0..3 {
                if !(x == 1 && z == 1) {
                    let k = g.index(x, 0, z);
                    g.full[0] |= 1 << k;
                }
            }
        }
        g
    }

    #[inline]
    fn index(&self, x: usize, y: usize, z: usize) -> usize {
        (x * self.sizes[1] + y) * self.sizes[2] + z
    }
    #[inline]
    pub fn is_full(&self, x: usize, y: usize, z: usize) -> bool {
        let k = self.index(x, y, z);
        self.full[k / 64] & (1 << (k % 64)) != 0
    }
    pub fn is_empty(&self) -> bool {
        self.full.iter().all(|w| *w == 0)
    }
    pub fn size(&self, a: Axis) -> usize {
        self.sizes[a.idx()]
    }
    /// Full cells as boxes in local coordinates (one box per cell).
    pub fn cells(&self) -> impl Iterator<Item = Aabb> + '_ {
        let [sx, sy, sz] = self.sizes;
        (0..sx).flat_map(move |x| {
            (0..sy).flat_map(move |y| {
                (0..sz).filter(move |&z| self.is_full(x, y, z)).map(move |z| {
                    Aabb::new(
                        self.coords[0][x],
                        self.coords[1][y],
                        self.coords[2][z],
                        self.coords[0][x + 1],
                        self.coords[1][y + 1],
                        self.coords[2][z + 1],
                    )
                })
            })
        })
    }
}

/// Grid storage: interned block shapes or owned dynamic ones (entities, world border).
#[derive(Debug, Clone)]
pub enum GridRef {
    Static(&'static Grid),
    Owned(Arc<Grid>),
}

impl std::ops::Deref for GridRef {
    type Target = Grid;
    fn deref(&self) -> &Grid {
        match self {
            GridRef::Static(g) => g,
            GridRef::Owned(g) => g,
        }
    }
}

/// A shape placed in the world: `(local + model_offset) + pos` per axis, the same addition
/// order as vanilla's nested `VoxelShape.move` (`OffsetDoubleList`).
#[derive(Debug, Clone)]
pub struct Placed {
    pub grid: GridRef,
    pub model_offset: [f64; 3],
    pub pos: [f64; 3],
    /// vanilla `Shapes.block()` identity (full cube, no model offset).
    pub is_full_block: bool,
}

/// vanilla Java `Math.min(double, double)` / `Math.max` (NaN propagation, -0.0 < 0.0).
#[inline]
fn jmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a <= b { a } else { b }
}
#[inline]
fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_positive() { a } else { b };
    }
    if a >= b { a } else { b }
}

impl Placed {
    pub fn aabb(b: Aabb) -> Placed {
        Placed { grid: GridRef::Owned(Arc::new(Grid::from_boxes([b]))), model_offset: [0.0; 3], pos: [0.0; 3], is_full_block: false }
    }
    #[inline]
    pub fn get(&self, a: Axis, i: usize) -> f64 {
        let k = a.idx();
        (self.grid.coords[k][i] + self.model_offset[k]) + self.pos[k]
    }
    /// World-space boundaries along an axis (vanilla `getCoords`).
    pub fn coords(&self, a: Axis) -> impl Iterator<Item = f64> + '_ {
        (0..self.grid.coords[a.idx()].len()).map(move |i| self.get(a, i))
    }
    pub fn is_empty(&self) -> bool {
        self.grid.is_empty()
    }
    /// vanilla: VoxelShape.findIndex — largest i in [-1, size] with get(i) <= coord.
    fn find_index(&self, a: Axis, coord: f64) -> isize {
        let size = self.grid.size(a) as isize;
        // Mth.binarySearch(0, size + 1, i -> coord < get(i)) - 1
        let (mut lo, mut hi) = (0isize, size + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if coord < self.get(a, mid as usize) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo - 1
    }
    #[inline]
    fn full_at(&self, a: Axis, ia: usize, ib: usize, ic: usize) -> bool {
        // (a, b, c) is the axis cycle starting at `a`: X→(X,Y,Z), Y→(Y,Z,X), Z→(Z,X,Y)
        match a {
            Axis::X => self.grid.is_full(ia, ib, ic),
            Axis::Y => self.grid.is_full(ic, ia, ib),
            Axis::Z => self.grid.is_full(ib, ic, ia),
        }
    }
    /// vanilla: VoxelShape.collide(axis, moving, distance) → collideX
    pub fn collide(&self, axis: Axis, moving: &Aabb, mut distance: f64) -> f64 {
        if self.is_empty() {
            return distance;
        }
        if distance.abs() < 1.0E-7 {
            return 0.0;
        }
        let (a, b, c) = match axis {
            Axis::X => (Axis::X, Axis::Y, Axis::Z),
            Axis::Y => (Axis::Y, Axis::Z, Axis::X),
            Axis::Z => (Axis::Z, Axis::X, Axis::Y),
        };
        let max_a = moving.max(a);
        let min_a = moving.min(a);
        let a_min = self.find_index(a, min_a + 1.0E-7);
        let a_max = self.find_index(a, max_a - 1.0E-7);
        let b_min = self.find_index(b, moving.min(b) + 1.0E-7).max(0);
        let b_max = (self.find_index(b, moving.max(b) - 1.0E-7) + 1).min(self.grid.size(b) as isize);
        let c_min = self.find_index(c, moving.min(c) + 1.0E-7).max(0);
        let c_max = (self.find_index(c, moving.max(c) - 1.0E-7) + 1).min(self.grid.size(c) as isize);
        let a_size = self.grid.size(a) as isize;
        if distance > 0.0 {
            let mut ia = a_max + 1;
            while ia < a_size {
                for ib in b_min..b_max {
                    for ic in c_min..c_max {
                        if self.full_at(a, ia as usize, ib as usize, ic as usize) {
                            let nd = self.get(a, ia as usize) - max_a;
                            if nd >= -1.0E-7 {
                                distance = jmin(distance, nd);
                            }
                            return distance;
                        }
                    }
                }
                ia += 1;
            }
        } else if distance < 0.0 {
            let mut ia = a_min - 1;
            while ia >= 0 {
                for ib in b_min..b_max {
                    for ic in c_min..c_max {
                        if self.full_at(a, ia as usize, ib as usize, ic as usize) {
                            let nd = self.get(a, ia as usize + 1) - min_a;
                            if nd <= 1.0E-7 {
                                distance = jmax(distance, nd);
                            }
                            return distance;
                        }
                    }
                }
                ia -= 1;
            }
        }
        distance
    }
    /// vanilla `Shapes.joinIsNotEmpty(this, Shapes.create(box), AND)`: some full cell overlaps
    /// the box with positive volume.
    pub fn intersects(&self, b: &Aabb) -> bool {
        if (0..3).any(|i| b.max[i] - b.min[i] < 1.0E-7) {
            return false; // Shapes.create of a degenerate box is empty
        }
        let g = &*self.grid;
        let [sx, sy, sz] = [g.size(Axis::X), g.size(Axis::Y), g.size(Axis::Z)];
        let range = |a: Axis, n: usize| -> (usize, usize) {
            let mut lo = n;
            let mut hi = 0;
            for i in 0..n {
                if self.get(a, i) < b.max(a) && self.get(a, i + 1) > b.min(a) {
                    lo = lo.min(i);
                    hi = hi.max(i + 1);
                }
            }
            (lo, hi)
        };
        let (x0, x1) = range(Axis::X, sx);
        let (y0, y1) = range(Axis::Y, sy);
        let (z0, z1) = range(Axis::Z, sz);
        for x in x0..x1 {
            for y in y0..y1 {
                for z in z0..z1 {
                    if g.is_full(x, y, z) {
                        return true;
                    }
                }
            }
        }
        false
    }
    /// vanilla `shape.isFullWide(findIndex(X, x - posX), ...)` for a world-space point.
    pub fn is_full_at(&self, x: f64, y: f64, z: f64) -> bool {
        let ix = self.find_index(Axis::X, x);
        let iy = self.find_index(Axis::Y, y);
        let iz = self.find_index(Axis::Z, z);
        let g = &*self.grid;
        ix >= 0
            && iy >= 0
            && iz >= 0
            && (ix as usize) < g.size(Axis::X)
            && (iy as usize) < g.size(Axis::Y)
            && (iz as usize) < g.size(Axis::Z)
            && g.is_full(ix as usize, iy as usize, iz as usize)
    }
    /// Full cells in world space (one box per cell).
    pub fn cells_world(&self) -> impl Iterator<Item = Aabb> + '_ {
        let g = &*self.grid;
        let [sx, sy, sz] = [g.size(Axis::X), g.size(Axis::Y), g.size(Axis::Z)];
        (0..sx).flat_map(move |x| {
            (0..sy).flat_map(move |y| {
                (0..sz).filter(move |&z| self.grid.is_full(x, y, z)).map(move |z| {
                    Aabb::new(
                        self.get(Axis::X, x),
                        self.get(Axis::Y, y),
                        self.get(Axis::Z, z),
                        self.get(Axis::X, x + 1),
                        self.get(Axis::Y, y + 1),
                        self.get(Axis::Z, z + 1),
                    )
                })
            })
        })
    }
    /// Bounds of the full cells in world space (vanilla `VoxelShape.bounds`); `None` if empty.
    pub fn bounds(&self) -> Option<Aabb> {
        let mut r: Option<Aabb> = None;
        let g = &*self.grid;
        for x in 0..g.size(Axis::X) {
            for y in 0..g.size(Axis::Y) {
                for z in 0..g.size(Axis::Z) {
                    if g.is_full(x, y, z) {
                        let c = Aabb::new(
                            self.get(Axis::X, x),
                            self.get(Axis::Y, y),
                            self.get(Axis::Z, z),
                            self.get(Axis::X, x + 1),
                            self.get(Axis::Y, y + 1),
                            self.get(Axis::Z, z + 1),
                        );
                        r = Some(match r {
                            None => c,
                            Some(o) => Aabb::new(
                                o.min[0].min(c.min[0]),
                                o.min[1].min(c.min[1]),
                                o.min[2].min(c.min[2]),
                                o.max[0].max(c.max[0]),
                                o.max[1].max(c.max[1]),
                                o.max[2].max(c.max[2]),
                            ),
                        });
                    }
                }
            }
        }
        r
    }
}

fn mc_aabb(b: &mc_data::Aabb) -> Aabb {
    Aabb { min: b.min, max: b.max }
}

/// Interned grid of mc-data shape `index` (`StateProperties.collision/outline/support/...`).
pub fn shape_grid(index: u16) -> &'static Grid {
    static GRIDS: OnceLock<Vec<OnceLock<Grid>>> = OnceLock::new();
    let shapes = mc_data::generated::properties::SHAPES;
    let grids = GRIDS.get_or_init(|| (0..shapes.len()).map(|_| OnceLock::new()).collect());
    grids[index as usize].get_or_init(|| Grid::from_boxes(shapes[index as usize].iter().map(mc_aabb)))
}

/// Index of the full-cube shape in mc-data's table.
fn full_cube_index() -> u16 {
    static I: OnceLock<u16> = OnceLock::new();
    *I.get_or_init(|| {
        mc_data::generated::properties::SHAPES
            .iter()
            .position(|s| s.len() == 1 && s[0].min == [0.0; 3] && s[0].max == [1.0; 3])
            .unwrap_or(u16::MAX as usize) as u16
    })
}

/// vanilla `BlockState.getCollisionShape(level, pos)` with an empty context, placed at the block
/// position (offset blocks are moved by `BlockState.offset` first, like vanilla).
pub fn default_collision(state: BlockState, x: i32, y: i32, z: i32) -> Placed {
    let p = state.physical();
    let grid = shape_grid(p.collision);
    let model_offset = if p.collision_offset { state.offset(x, y, z) } else { [0.0; 3] };
    let is_full_block = p.collision == full_cube_index() && model_offset == [0.0; 3];
    Placed { grid: GridRef::Static(grid), model_offset, pos: [x as f64, y as f64, z as f64], is_full_block }
}

/// vanilla `BlockStateBase.hasLargeCollisionShape` (context-free collision shape leaves [0,1]).
pub fn has_large_collision_shape(state: BlockState) -> bool {
    state.collision_shapes().iter().any(|b| (0..3).any(|i| b.min[i] < 0.0 || b.max[i] > 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(boxes: &[Aabb], pos: [f64; 3]) -> Placed {
        Placed {
            grid: GridRef::Owned(Arc::new(Grid::from_boxes(boxes.iter().copied()))),
            model_offset: [0.0; 3],
            pos,
            is_full_block: false,
        }
    }

    #[test]
    fn falls_onto_full_block() {
        let cube = placed(&[Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)], [0.0, 0.0, 0.0]);
        let entity = Aabb::new(0.2, 1.5, 0.2, 0.8, 3.3, 0.8);
        assert_eq!(cube.collide(Axis::Y, &entity, -1.0), -0.5);
        // moving away is unaffected
        assert_eq!(cube.collide(Axis::Y, &entity, 2.0), 2.0);
        // not above the block (no overlap on x) → free
        let side = Aabb::new(1.0, 1.5, 0.2, 1.6, 3.3, 0.8);
        assert_eq!(cube.collide(Axis::Y, &side, -1.0), -1.0);
    }

    #[test]
    fn slab_and_stairs_shapes() {
        // bottom slab: 0..0.5
        let slab = placed(&[Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0)], [3.0, 64.0, 3.0]);
        let e = Aabb::new(3.2, 65.0, 3.2, 3.8, 66.8, 3.8);
        assert_eq!(slab.collide(Axis::Y, &e, -2.0), -0.5);
        // walking into a stair (bottom half + north top quarter) along +z
        let stair = placed(&[Aabb::new(0.0, 0.0, 0.0, 1.0, 0.5, 1.0), Aabb::new(0.0, 0.5, 0.0, 1.0, 1.0, 0.5)], [0.0, 0.0, 0.0]);
        let walker = Aabb::new(0.2, 0.5, -0.7, 0.8, 2.3, -0.1);
        let d = stair.collide(Axis::Z, &walker, 0.3);
        assert!((d - 0.1).abs() < 1e-12, "{d}");
    }

    #[test]
    fn border_outside_shape() {
        let g = Grid::outside_of(-10.0, -10.0, 10.0, 10.0);
        let b = Placed { grid: GridRef::Owned(Arc::new(g)), model_offset: [0.0; 3], pos: [0.0; 3], is_full_block: false };
        let e = Aabb::new(9.0, 0.0, 0.0, 9.6, 1.8, 0.6);
        assert!((b.collide(Axis::X, &e, 1.0) - 0.4).abs() < 1e-12);
        assert!(!b.intersects(&e));
        assert!(b.intersects(&Aabb::new(9.5, 0.0, 0.0, 10.5, 1.0, 1.0)));
    }

    #[test]
    fn mc_data_shapes_build() {
        let stone = BlockState::parse("minecraft:stone").unwrap();
        let p = default_collision(stone, 1, 2, 3);
        assert!(p.is_full_block);
        let fence = BlockState::parse("minecraft:oak_fence").unwrap();
        assert!(has_large_collision_shape(fence));
        assert!(!has_large_collision_shape(stone));
        let air = default_collision(BlockState::AIR, 0, 0, 0);
        assert!(air.is_empty());
    }
}
