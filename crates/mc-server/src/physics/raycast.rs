//! vanilla `BlockGetter.clip` / `traverseBlocks`, `VoxelShape.clip`, `AABB.clip`.
//!
//! Supported contexts: `ClipContext.Block.COLLIDER` / `OUTLINE` with `ClipContext.Fluid.NONE`.
//! The hit *direction* ignores `clipWithInteractionOverride` (interaction shapes only change the
//! reported face, never hit/miss or the location).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Vec3};

use super::collide::{BlockView, CollisionContext};
use super::shape::Placed;
use super::{Axis, floor};

/// vanilla Direction (3D data value order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Dir {
    /// The protocol `Direction` with the same data value.
    pub fn to_direction(self) -> mc_protocol::types::Direction {
        use mc_protocol::types::Direction as D;
        match self {
            Dir::Down => D::Down,
            Dir::Up => D::Up,
            Dir::North => D::North,
            Dir::South => D::South,
            Dir::West => D::West,
            Dir::East => D::East,
        }
    }
    pub fn opposite(self) -> Dir {
        match self {
            Dir::Down => Dir::Up,
            Dir::Up => Dir::Down,
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::West => Dir::East,
            Dir::East => Dir::West,
        }
    }
    /// vanilla Direction.getApproximateNearest(dx, dy, dz): the first direction (data order)
    /// with the largest dot product strictly above Float.MIN_VALUE.
    pub fn approximate_nearest(dx: f64, dy: f64, dz: f64) -> Dir {
        let all = [
            (Dir::Down, [0.0, -1.0, 0.0]),
            (Dir::Up, [0.0, 1.0, 0.0]),
            (Dir::North, [0.0, 0.0, -1.0]),
            (Dir::South, [0.0, 0.0, 1.0]),
            (Dir::West, [-1.0, 0.0, 0.0]),
            (Dir::East, [1.0, 0.0, 0.0]),
        ];
        let mut best = Dir::North;
        let mut highest = f32::MIN_POSITIVE;
        for (d, n) in all {
            let dot = (dx * n[0] + dy * n[1] + dz * n[2]) as f32;
            if dot > highest {
                highest = dot;
                best = d;
            }
        }
        best
    }
}

/// vanilla BlockHitResult (`miss` = HitResult.Type.MISS).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockHit {
    pub location: Vec3,
    pub direction: Dir,
    pub pos: BlockPos,
    pub inside: bool,
    pub miss: bool,
}

/// vanilla ClipContext.Block
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipBlock {
    Collider,
    Outline,
}

/// vanilla Mth.frac
fn frac(v: f64) -> f64 {
    v - (v.floor())
}

/// vanilla Mth.lerp(delta, a, b)
fn lerp(delta: f64, a: f64, b: f64) -> f64 {
    a + delta * (b - a)
}

/// vanilla Mth.sign
fn sign(v: f64) -> i32 {
    if v == 0.0 {
        0
    } else if v > 0.0 {
        1
    } else {
        -1
    }
}

/// vanilla BlockGetter.traverseBlocks: visits block positions along `from → to` until `visit`
/// returns `Some`.
pub fn traverse_blocks<T>(from: Vec3, to: Vec3, mut visit: impl FnMut(BlockPos) -> Option<T>) -> Option<T> {
    if from == to {
        return None;
    }
    let to_x = lerp(-1.0E-7, to.x, from.x);
    let to_y = lerp(-1.0E-7, to.y, from.y);
    let to_z = lerp(-1.0E-7, to.z, from.z);
    let from_x = lerp(-1.0E-7, from.x, to.x);
    let from_y = lerp(-1.0E-7, from.y, to.y);
    let from_z = lerp(-1.0E-7, from.z, to.z);
    let (mut bx, mut by, mut bz) = (floor(from_x), floor(from_y), floor(from_z));
    if let Some(r) = visit(BlockPos::new(bx, by, bz)) {
        return Some(r);
    }
    let (dx, dy, dz) = (to_x - from_x, to_y - from_y, to_z - from_z);
    let (sx, sy, sz) = (sign(dx), sign(dy), sign(dz));
    let td_x = if sx == 0 { f64::MAX } else { sx as f64 / dx };
    let td_y = if sy == 0 { f64::MAX } else { sy as f64 / dy };
    let td_z = if sz == 0 { f64::MAX } else { sz as f64 / dz };
    let mut t_x = td_x * if sx > 0 { 1.0 - frac(from_x) } else { frac(from_x) };
    let mut t_y = td_y * if sy > 0 { 1.0 - frac(from_y) } else { frac(from_y) };
    let mut t_z = td_z * if sz > 0 { 1.0 - frac(from_z) } else { frac(from_z) };
    // bounded: each step advances one t by ≥ 1/|d|; the loop ends once all t exceed 1
    loop {
        if !(t_x <= 1.0 || t_y <= 1.0 || t_z <= 1.0) {
            return None;
        }
        if t_x < t_y {
            if t_x < t_z {
                bx = bx.wrapping_add(sx);
                t_x += td_x;
            } else {
                bz = bz.wrapping_add(sz);
                t_z += td_z;
            }
        } else if t_y < t_z {
            by = by.wrapping_add(sy);
            t_y += td_y;
        } else {
            bz = bz.wrapping_add(sz);
            t_z += td_z;
        }
        if let Some(r) = visit(BlockPos::new(bx, by, bz)) {
            return Some(r);
        }
    }
}

/// vanilla AABB.clipPoint
#[allow(clippy::too_many_arguments)]
fn clip_point(
    scale: &mut f64,
    dir: Option<Dir>,
    da: f64,
    db: f64,
    dc: f64,
    point: f64,
    min_b: f64,
    max_b: f64,
    min_c: f64,
    max_c: f64,
    new_dir: Dir,
    from_a: f64,
    from_b: f64,
    from_c: f64,
) -> Option<Dir> {
    let s = (point - from_a) / da;
    let pb = from_b + s * db;
    let pc = from_c + s * dc;
    if 0.0 < s && s < *scale && min_b - 1.0E-7 < pb && pb < max_b + 1.0E-7 && min_c - 1.0E-7 < pc && pc < max_c + 1.0E-7 {
        *scale = s;
        return Some(new_dir);
    }
    dir
}

/// vanilla AABB.getDirection
#[allow(clippy::too_many_arguments)]
fn get_direction(
    min: [f64; 3],
    max: [f64; 3],
    from: Vec3,
    scale: &mut f64,
    mut dir: Option<Dir>,
    dx: f64,
    dy: f64,
    dz: f64,
) -> Option<Dir> {
    let [min_x, min_y, min_z] = min;
    let [max_x, max_y, max_z] = max;
    if dx > 1.0E-7 {
        dir = clip_point(scale, dir, dx, dy, dz, min_x, min_y, max_y, min_z, max_z, Dir::West, from.x, from.y, from.z);
    } else if dx < -1.0E-7 {
        dir = clip_point(scale, dir, dx, dy, dz, max_x, min_y, max_y, min_z, max_z, Dir::East, from.x, from.y, from.z);
    }
    if dy > 1.0E-7 {
        dir = clip_point(scale, dir, dy, dz, dx, min_y, min_z, max_z, min_x, max_x, Dir::Down, from.y, from.z, from.x);
    } else if dy < -1.0E-7 {
        dir = clip_point(scale, dir, dy, dz, dx, max_y, min_z, max_z, min_x, max_x, Dir::Up, from.y, from.z, from.x);
    }
    if dz > 1.0E-7 {
        dir = clip_point(scale, dir, dz, dx, dy, min_z, min_x, max_x, min_y, max_y, Dir::North, from.z, from.x, from.y);
    } else if dz < -1.0E-7 {
        dir = clip_point(scale, dir, dz, dx, dy, max_z, min_x, max_x, min_y, max_y, Dir::South, from.z, from.x, from.y);
    }
    dir
}

/// vanilla AABB.clip(minX.., from, to) → the hit point.
pub fn clip_box(min: [f64; 3], max: [f64; 3], from: Vec3, to: Vec3) -> Option<Vec3> {
    let mut scale = 1.0;
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    get_direction(min, max, from, &mut scale, None, dx, dy, dz)?;
    Some(Vec3::new(from.x + scale * dx, from.y + scale * dy, from.z + scale * dz))
}

/// vanilla VoxelShape.clip(from, to, pos) for a shape placed in world coordinates.
pub fn clip_shape(shape: &Placed, from: Vec3, to: Vec3, pos: BlockPos) -> Option<BlockHit> {
    if shape.is_empty() {
        return None;
    }
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    if dx * dx + dy * dy + dz * dz < 1.0E-7 {
        return None;
    }
    let test = Vec3::new(from.x + dx * 0.001, from.y + dy * 0.001, from.z + dz * 0.001);
    if shape.is_full_at(test.x, test.y, test.z) {
        return Some(BlockHit {
            location: test,
            direction: Dir::approximate_nearest(dx, dy, dz).opposite(),
            pos,
            inside: true,
            miss: false,
        });
    }
    let mut scale = 1.0;
    let mut dir = None;
    for cell in shape.cells_world() {
        dir = get_direction(cell.min, cell.max, from, &mut scale, dir, dx, dy, dz);
    }
    let d = dir?;
    Some(BlockHit {
        location: Vec3::new(from.x + scale * dx, from.y + scale * dy, from.z + scale * dz),
        direction: d,
        pos,
        inside: false,
        miss: false,
    })
}

/// vanilla Level.clip(new ClipContext(from, to, block, Fluid.NONE, entity)).
pub fn clip(view: &dyn BlockView, from: Vec3, to: Vec3, block: ClipBlock, cctx: &CollisionContext) -> BlockHit {
    let hit = traverse_blocks(from, to, |pos| {
        let state: BlockState = view.block(pos);
        let shape = match block {
            ClipBlock::Collider => view.collision_shape(state, pos, cctx),
            ClipBlock::Outline => crate::block::shapes::outline_shape(state, pos),
        };
        clip_shape(&shape, from, to, pos)
    });
    hit.unwrap_or_else(|| {
        let d = Vec3::new(from.x - to.x, from.y - to.y, from.z - to.z);
        BlockHit {
            location: to,
            direction: Dir::approximate_nearest(d.x, d.y, d.z),
            pos: BlockPos::new(floor(to.x), floor(to.y), floor(to.z)),
            inside: false,
            miss: true,
        }
    })
}

/// vanilla `ClipContext.Fluid`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipFluid {
    None,
    SourceOnly,
    Any,
    Water,
}

/// vanilla `FluidState.getShape(level, pos)`: `box(0, 0, 0, 1, getHeight(level, pos), 1)`.
/// (vanilla caches the shape per fluid state with the height of the first position it was
/// computed for; mcrs uses the height at `pos`.)
fn fluid_shape(view: &dyn BlockView, state: BlockState, pos: BlockPos) -> Option<Placed> {
    let fs = crate::fluid::fluid_state(state);
    if fs.is_empty() {
        return None;
    }
    let above = crate::fluid::fluid_state(view.block(BlockPos::new(pos.x, pos.y + 1, pos.z)));
    let h = if fs.kind.is_same(above.kind) { 1.0f32 } else { fs.own_height() };
    let grid = super::shape::Grid::from_boxes([super::Aabb::new(0.0, 0.0, 0.0, 1.0, h as f64, 1.0)]);
    Some(Placed {
        grid: super::shape::GridRef::Owned(std::sync::Arc::new(grid)),
        model_offset: [0.0; 3],
        pos: [pos.x as f64, pos.y as f64, pos.z as f64],
        is_full_block: false,
    })
}

/// vanilla `BlockGetter.clip(new ClipContext(from, to, block, fluid, entity))`: per traversed
/// block the nearer of the block-shape hit and the fluid-shape hit (the block wins ties).
pub fn clip_fluid(view: &dyn BlockView, from: Vec3, to: Vec3, block: ClipBlock, fluid: ClipFluid, cctx: &CollisionContext) -> BlockHit {
    let dist = |h: &Option<BlockHit>| {
        h.map(|h| {
            let (dx, dy, dz) = (h.location.x - from.x, h.location.y - from.y, h.location.z - from.z);
            dx * dx + dy * dy + dz * dz
        })
        .unwrap_or(f64::MAX)
    };
    let hit = traverse_blocks(from, to, |pos| {
        let state: BlockState = view.block(pos);
        let shape = match block {
            ClipBlock::Collider => view.collision_shape(state, pos, cctx),
            ClipBlock::Outline => crate::block::shapes::outline_shape(state, pos),
        };
        let block_hit = clip_shape(&shape, from, to, pos);
        let fs = crate::fluid::fluid_state(state);
        let pick = match fluid {
            ClipFluid::None => false,
            ClipFluid::SourceOnly => fs.is_source(),
            ClipFluid::Any => !fs.is_empty(),
            ClipFluid::Water => fs.is_water(),
        };
        let fluid_hit = if pick { fluid_shape(view, state, pos).and_then(|s| clip_shape(&s, from, to, pos)) } else { None };
        if dist(&block_hit) <= dist(&fluid_hit) { block_hit } else { fluid_hit }
    });
    hit.unwrap_or_else(|| {
        let d = Vec3::new(from.x - to.x, from.y - to.y, from.z - to.z);
        BlockHit {
            location: to,
            direction: Dir::approximate_nearest(d.x, d.y, d.z),
            pos: BlockPos::new(floor(to.x), floor(to.y), floor(to.z)),
            inside: false,
            miss: true,
        }
    })
}

/// Axis helper re-export for callers building boxes.
pub fn axis_of(d: Dir) -> Axis {
    match d {
        Dir::Down | Dir::Up => Axis::Y,
        Dir::North | Dir::South => Axis::Z,
        Dir::West | Dir::East => Axis::X,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::collide::tests::TestWorld;

    #[test]
    fn traverse_visits_line() {
        let mut seen = Vec::new();
        let r: Option<()> = traverse_blocks(Vec3::new(0.5, 0.5, 0.5), Vec3::new(3.5, 0.5, 0.5), |p| {
            seen.push((p.x, p.y, p.z));
            None
        });
        assert!(r.is_none());
        assert_eq!(seen, vec![(0, 0, 0), (1, 0, 0), (2, 0, 0), (3, 0, 0)]);
    }

    #[test]
    fn clip_hits_stone_face() {
        let mut w = TestWorld::new();
        w.set(3, 64, 0, BlockState::parse("minecraft:stone").unwrap());
        let h = clip(&w, Vec3::new(0.5, 64.5, 0.5), Vec3::new(6.5, 64.5, 0.5), ClipBlock::Collider, &CollisionContext::default());
        assert!(!h.miss);
        assert_eq!(h.pos, BlockPos::new(3, 64, 0));
        assert_eq!(h.direction, Dir::West);
        assert!((h.location.x - 3.0).abs() < 1e-9);
        let free = clip(&w, Vec3::new(0.5, 66.5, 0.5), Vec3::new(6.5, 66.5, 0.5), ClipBlock::Collider, &CollisionContext::default());
        assert!(free.miss);
    }

    #[test]
    fn approximate_nearest_matches_vanilla_order() {
        assert_eq!(Dir::approximate_nearest(0.0, 0.0, 0.0), Dir::North);
        assert_eq!(Dir::approximate_nearest(1.0, 1.0, 0.0), Dir::Up);
        assert_eq!(Dir::approximate_nearest(-2.0, 1.0, 0.0), Dir::West);
    }
}
