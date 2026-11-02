//! Shape predicates used by block behaviours (vanilla `Block.isFaceFull`,
//! `BlockStateBase.isFaceSturdy` (SupportType.FULL), `isCollisionShapeFullBlock`,
//! `VoxelShape.getFaceShape` + `Shapes.joinIsNotEmpty(test, face, ONLY_FIRST)`), plus the
//! `Direction` helpers vanilla has on `Direction` itself.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use crate::physics::Axis;
use crate::physics::collide::CollisionContext;
use crate::physics::shape::{GridRef, Placed, shape_grid};

/// vanilla `Direction` methods missing on the protocol type.
pub trait DirExt: Sized + Copy {
    fn axis(self) -> Axis;
    fn is_horizontal(self) -> bool;
    fn is_positive(self) -> bool;
    /// vanilla getClockWise (around Y; horizontal only, vertical returns self)
    fn clock_wise(self) -> Self;
    fn counter_clock_wise(self) -> Self;
    fn step(self) -> (i32, i32, i32);
    /// vanilla Direction.get2DDataValue (S=0, W=1, N=2, E=3)
    fn data_2d(self) -> i32;
    fn from_2d(v: i32) -> Self;
    /// vanilla Direction.fromYRot
    fn from_y_rot(y_rot: f64) -> Self;
    fn from_name(n: &str) -> Option<Self>;
}

impl DirExt for Direction {
    fn axis(self) -> Axis {
        match self {
            Direction::Down | Direction::Up => Axis::Y,
            Direction::North | Direction::South => Axis::Z,
            Direction::West | Direction::East => Axis::X,
        }
    }
    fn is_horizontal(self) -> bool {
        self.axis() != Axis::Y
    }
    fn is_positive(self) -> bool {
        matches!(self, Direction::Up | Direction::South | Direction::East)
    }
    fn clock_wise(self) -> Direction {
        match self {
            Direction::North => Direction::East,
            Direction::East => Direction::South,
            Direction::South => Direction::West,
            Direction::West => Direction::North,
            d => d,
        }
    }
    fn counter_clock_wise(self) -> Direction {
        match self {
            Direction::North => Direction::West,
            Direction::West => Direction::South,
            Direction::South => Direction::East,
            Direction::East => Direction::North,
            d => d,
        }
    }
    fn step(self) -> (i32, i32, i32) {
        self.offset()
    }
    fn data_2d(self) -> i32 {
        match self {
            Direction::South => 0,
            Direction::West => 1,
            Direction::North => 2,
            Direction::East => 3,
            _ => -1,
        }
    }
    fn from_2d(v: i32) -> Direction {
        match v.rem_euclid(4) {
            0 => Direction::South,
            1 => Direction::West,
            2 => Direction::North,
            _ => Direction::East,
        }
    }
    fn from_y_rot(y_rot: f64) -> Direction {
        // vanilla: from2DDataValue(Mth.floor(yRot / 90.0 + 0.5) & 3)
        Direction::from_2d(crate::physics::floor(y_rot / 90.0 + 0.5) & 3)
    }
    fn from_name(n: &str) -> Option<Direction> {
        Direction::ALL.into_iter().find(|d| d.name() == n)
    }
}

/// The two axes other than `a`, in increasing order (vanilla slice projection order).
fn other_axes(a: Axis) -> (Axis, Axis) {
    match a {
        Axis::X => (Axis::Y, Axis::Z),
        Axis::Y => (Axis::X, Axis::Z),
        Axis::Z => (Axis::X, Axis::Y),
    }
}

#[inline]
fn local(p: &Placed, a: Axis, i: usize) -> f64 {
    p.grid.coords[a.idx()][i] + p.model_offset[a.idx()]
}

/// Whether the face slice of `p` (local coordinates) in `dir` covers `rect` =
/// `[u_min, u_max, v_min, v_max]` over the two other axes ([`other_axes`] order).
/// vanilla: `!Shapes.joinIsNotEmpty(test, shape.getFaceShape(dir), ONLY_FIRST)` for a test
/// shape spanning the full slice axis.
pub fn face_covers(p: &Placed, dir: Direction, rect: [f64; 4]) -> bool {
    let g = &p.grid;
    if g.is_empty() {
        return false;
    }
    let a = dir.axis();
    let (u, v) = other_axes(a);
    // vanilla calculateFace: findIndex(axis, positive ? 0.9999999 : 1.0E-7)
    let coord = if dir.is_positive() { 0.9999999 } else { 1.0E-7 };
    let n = g.size(a);
    let mut idx: isize = -1;
    for i in 0..=n {
        if local(p, a, i) <= coord {
            idx = i as isize;
        }
    }
    if idx < 0 || idx as usize >= n {
        return false;
    }
    let (nu, nv) = (g.size(u), g.size(v));
    // the slice must span the rectangle
    if local(p, u, 0) > rect[0] || local(p, u, nu) < rect[1] || local(p, v, 0) > rect[2] || local(p, v, nv) < rect[3] {
        return false;
    }
    for iu in 0..nu {
        let (u0, u1) = (local(p, u, iu), local(p, u, iu + 1));
        if u1 <= rect[0] || u0 >= rect[1] {
            continue;
        }
        for iv in 0..nv {
            let (v0, v1) = (local(p, v, iv), local(p, v, iv + 1));
            if v1 <= rect[2] || v0 >= rect[3] {
                continue;
            }
            let mut c = [0usize; 3];
            c[a.idx()] = idx as usize;
            c[u.idx()] = iu;
            c[v.idx()] = iv;
            if !g.is_full(c[0], c[1], c[2]) {
                return false;
            }
        }
    }
    true
}

/// vanilla `shape.getFaceShape(dir).isEmpty()` (local coordinates): no full cell in the slice
/// at `0.9999999` (positive directions) / `1.0E-7` (negative ones).
pub fn face_shape_is_empty(p: &Placed, dir: Direction) -> bool {
    let g = &p.grid;
    if g.is_empty() {
        return true;
    }
    let a = dir.axis();
    let (u, v) = other_axes(a);
    let coord = if dir.is_positive() { 0.9999999 } else { 1.0E-7 };
    let n = g.size(a);
    let mut idx: isize = -1;
    for i in 0..=n {
        if local(p, a, i) <= coord {
            idx = i as isize;
        }
    }
    if idx < 0 || idx as usize >= n {
        return true;
    }
    for iu in 0..g.size(u) {
        for iv in 0..g.size(v) {
            let mut c = [0usize; 3];
            c[a.idx()] = idx as usize;
            c[u.idx()] = iu;
            c[v.idx()] = iv;
            if g.is_full(c[0], c[1], c[2]) {
                return false;
            }
        }
    }
    true
}

/// vanilla `Block.isFaceFull(shape, direction)`.
pub fn is_face_full(p: &Placed, dir: Direction) -> bool {
    face_covers(p, dir, [0.0, 1.0, 0.0, 1.0])
}

/// vanilla `BlockStateBase.getBlockSupportShape` (offset applied like vanilla).
pub fn support_shape(state: BlockState, pos: BlockPos) -> Placed {
    let p = state.physical();
    let model_offset = if p.support_offset { state.offset(pos.x, pos.y, pos.z) } else { [0.0; 3] };
    Placed { grid: GridRef::Static(shape_grid(p.support)), model_offset, pos: [0.0; 3], is_full_block: false }
}

/// vanilla `BlockStateBase.getShape(level, pos)` (outline shape, model offset applied) placed at
/// the block position (world coordinates), e.g. for `Entity.checkInsideBlocks`.
pub fn outline_shape(state: BlockState, pos: BlockPos) -> Placed {
    let p = state.physical();
    let model_offset = if p.outline_offset { state.offset(pos.x, pos.y, pos.z) } else { [0.0; 3] };
    Placed {
        grid: GridRef::Static(shape_grid(p.outline)),
        model_offset,
        pos: [pos.x as f64, pos.y as f64, pos.z as f64],
        is_full_block: false,
    }
}

/// vanilla `BlockStateBase.isFaceSturdy(level, pos, direction)` (SupportType.FULL).
pub fn is_face_sturdy(state: BlockState, pos: BlockPos, dir: Direction) -> bool {
    sturdy_cached(state, pos, dir, 0)
}

/// Per-state cache of the three support types × six faces (vanilla caches `isFaceSturdy` per
/// state in `BlockStateBase.Cache.faceSturdy` too). States whose support shape moves with
/// the position (offset blocks) are computed every time.
fn sturdy_cached(state: BlockState, pos: BlockPos, dir: Direction, kind: u32) -> bool {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    static CACHE: OnceLock<Box<[AtomicU32]>> = OnceLock::new();
    const DONE: u32 = 1 << 31;
    if state.physical().support_offset {
        return sturdy_compute(state, pos, dir, kind);
    }
    let cache = CACHE.get_or_init(|| (0..BlockState::COUNT).map(|_| AtomicU32::new(0)).collect());
    let slot = &cache[state.0 as usize];
    let mut v = slot.load(Ordering::Relaxed);
    if v & DONE == 0 {
        let origin = BlockPos::new(0, 0, 0);
        v = DONE;
        for k in 0..3u32 {
            for d in Direction::ALL {
                if sturdy_compute(state, origin, d, k) {
                    v |= 1 << (k * 6 + d as u32);
                }
            }
        }
        slot.store(v, Ordering::Relaxed);
    }
    v & (1 << (kind * 6 + dir as u32)) != 0
}

fn sturdy_compute(state: BlockState, pos: BlockPos, dir: Direction, kind: u32) -> bool {
    match kind {
        0 => is_face_full(&support_shape(state, pos), dir),
        1 => center_compute(state, pos, dir),
        _ => rigid_compute(state, pos, dir),
    }
}

/// vanilla `isFaceSturdy(level, pos, direction, SupportType.CENTER)` (`Block.canSupportCenter`):
/// the face covers `Block.column(2, 0, 10)` projected on the face plane.
pub fn is_face_sturdy_center(state: BlockState, pos: BlockPos, dir: Direction) -> bool {
    sturdy_cached(state, pos, dir, 1)
}

fn center_compute(state: BlockState, pos: BlockPos, dir: Direction) -> bool {
    let p = support_shape(state, pos);
    let (x, y, z) = ([0.4375, 0.5625], [0.0, 0.625], [0.4375, 0.5625]);
    let rect = match dir.axis() {
        Axis::Y => [x[0], x[1], z[0], z[1]],
        Axis::X => [y[0], y[1], z[0], z[1]],
        Axis::Z => [x[0], x[1], y[0], y[1]],
    };
    face_covers(&p, dir, rect)
}

/// vanilla `isFaceSturdy(level, pos, direction, SupportType.RIGID)`: the face covers the block
/// minus `Block.column(12, 0, 16)` (a 2-pixel ring on up/down faces, the whole face on the
/// sides, where the ring's projection is full).
pub fn is_face_sturdy_rigid(state: BlockState, pos: BlockPos, dir: Direction) -> bool {
    sturdy_cached(state, pos, dir, 2)
}

fn rigid_compute(state: BlockState, pos: BlockPos, dir: Direction) -> bool {
    let p = support_shape(state, pos);
    if dir.axis() != Axis::Y {
        return face_covers(&p, dir, [0.0, 1.0, 0.0, 1.0]);
    }
    let (a, b) = (0.125, 0.875);
    [[0.0, 1.0, 0.0, a], [0.0, 1.0, b, 1.0], [0.0, a, 0.0, 1.0], [b, 1.0, 0.0, 1.0]].into_iter().all(|r| face_covers(&p, dir, r))
}

/// vanilla `getCollisionShape(level, pos)` (empty context) in block-local coordinates.
pub fn local_collision_shape(state: BlockState, pos: BlockPos) -> Placed {
    let mut p = super::collision_shape(state, pos, &CollisionContext::default());
    p.pos = [0.0; 3];
    p
}

/// vanilla `BlockStateBase.isCollisionShapeFullBlock` (`Block.isShapeFullBlock`).
pub fn is_collision_shape_full_block(state: BlockState, pos: BlockPos) -> bool {
    let p = local_collision_shape(state, pos);
    let g = &p.grid;
    if g.is_empty() {
        return false;
    }
    for a in Axis::ALL {
        let n = g.size(a);
        if local(&p, a, 0) != 0.0 || local(&p, a, n) != 1.0 {
            return false;
        }
    }
    let (sx, sy, sz) = (g.size(Axis::X), g.size(Axis::Y), g.size(Axis::Z));
    (0..sx).all(|x| (0..sy).all(|y| (0..sz).all(|z| g.is_full(x, y, z))))
}

/// Full cells of the face slice of `p` in `dir` as rectangles over the two other axes.
fn slice_rects(p: &Placed, dir: Direction, slice_index: Option<usize>) -> Vec<[f64; 4]> {
    let g = &p.grid;
    let mut out = Vec::new();
    if g.is_empty() {
        return out;
    }
    let a = dir.axis();
    let (u, v) = other_axes(a);
    let n = g.size(a);
    let idx = match slice_index {
        Some(i) if i < n => i,
        Some(_) => return out,
        None => {
            let coord = if dir.is_positive() { 0.9999999 } else { 1.0E-7 };
            let mut idx: isize = -1;
            for i in 0..=n {
                if local(p, a, i) <= coord {
                    idx = i as isize;
                }
            }
            if idx < 0 || idx as usize >= n {
                return out;
            }
            idx as usize
        }
    };
    for iu in 0..g.size(u) {
        for iv in 0..g.size(v) {
            let mut c = [0usize; 3];
            c[a.idx()] = idx;
            c[u.idx()] = iu;
            c[v.idx()] = iv;
            if g.is_full(c[0], c[1], c[2]) {
                out.push([local(p, u, iu), local(p, u, iu + 1), local(p, v, iv), local(p, v, iv + 1)]);
            }
        }
    }
    out
}

/// Whether the union of `rects` covers `target` (all `[u0, u1, v0, v1]`).
fn rects_cover(rects: &[[f64; 4]], target: [f64; 4]) -> bool {
    let mut us = vec![target[0], target[1]];
    let mut vs = vec![target[2], target[3]];
    for r in rects {
        us.extend([r[0].clamp(target[0], target[1]), r[1].clamp(target[0], target[1])]);
        vs.extend([r[2].clamp(target[2], target[3]), r[3].clamp(target[2], target[3])]);
    }
    us.sort_by(f64::total_cmp);
    us.dedup();
    vs.sort_by(f64::total_cmp);
    vs.dedup();
    for wu in us.windows(2) {
        for wv in vs.windows(2) {
            let (cu, cv) = ((wu[0] + wu[1]) / 2.0, (wv[0] + wv[1]) / 2.0);
            if !rects.iter().any(|r| r[0] <= cu && cu < r[1] && r[2] <= cv && cv < r[3]) {
                return false;
            }
        }
    }
    true
}

fn axis_min(p: &Placed, a: Axis) -> f64 {
    if p.grid.is_empty() { f64::INFINITY } else { local(p, a, 0) }
}
fn axis_max(p: &Placed, a: Axis) -> f64 {
    if p.grid.is_empty() { f64::NEG_INFINITY } else { local(p, a, p.grid.size(a)) }
}

fn is_full_cube(p: &Placed) -> bool {
    let g = &p.grid;
    !g.is_empty()
        && Axis::ALL.into_iter().all(|a| local(p, a, 0) == 0.0 && local(p, a, g.size(a)) == 1.0)
        && (0..g.size(Axis::X)).all(|x| (0..g.size(Axis::Y)).all(|y| (0..g.size(Axis::Z)).all(|z| g.is_full(x, y, z))))
}

/// vanilla `Shapes.mergedFaceOccludes(shape, occluder, direction)`.
pub fn merged_face_occludes(shape: &Placed, occluder: &Placed, dir: Direction) -> bool {
    if is_full_cube(shape) || is_full_cube(occluder) {
        return true;
    }
    if shape.grid.is_empty() && occluder.grid.is_empty() {
        return false;
    }
    let a = dir.axis();
    let (first, second) = if dir.is_positive() { (shape, occluder) } else { (occluder, shape) };
    let mut rects = Vec::new();
    if (axis_max(first, a) - 1.0).abs() <= 1.0E-7 {
        // SliceShape(first, axis, size - 1): its last layer
        rects.extend(slice_rects(first, dir_on(a, true), Some(first.grid.size(a) - 1)));
    }
    if axis_min(second, a).abs() <= 1.0E-7 {
        rects.extend(slice_rects(second, dir_on(a, false), Some(0)));
    }
    rects_cover(&rects, [0.0, 1.0, 0.0, 1.0])
}

fn dir_on(a: Axis, positive: bool) -> Direction {
    match (a, positive) {
        (Axis::X, true) => Direction::East,
        (Axis::X, false) => Direction::West,
        (Axis::Y, true) => Direction::Up,
        (Axis::Y, false) => Direction::Down,
        (Axis::Z, true) => Direction::South,
        (Axis::Z, false) => Direction::North,
    }
}

/// vanilla `BlockBehaviour.useShapeForLightOcclusion` overrides (26.3).
pub fn use_shape_for_light_occlusion(state: BlockState) -> bool {
    use super::registry::is_instance;
    let b = state.block();
    if is_instance(b, "SlabBlock") {
        return state.get("type") != Some("double");
    }
    [
        "LecternBlock",
        "DaylightDetectorBlock",
        "EnchantingTableBlock",
        "FarmlandBlock",
        "PathBlock",
        "SculkSensorBlock",
        "ShelfBlock",
        "SculkShriekerBlock",
        "StairBlock",
        "EndPortalFrameBlock",
        "SnowLayerBlock",
        "StonecutterBlock",
    ]
    .iter()
    .any(|c| is_instance(b, c))
}

fn occlusion_shape(state: BlockState) -> Placed {
    Placed { grid: GridRef::Static(shape_grid(state.physical().occlusion)), model_offset: [0.0; 3], pos: [0.0; 3], is_full_block: false }
}

/// vanilla `LightEngine.getLightDampeningInto(from, to, direction, to.getLightDampening())`.
pub fn light_dampening_into(from: BlockState, to: BlockState, dir: Direction) -> i32 {
    let simple = to.physical().light_block as i32;
    let empty = |s: BlockState| !(s.physical().can_occlude && use_shape_for_light_occlusion(s));
    let (fe, te) = (empty(from), empty(to));
    if fe && te {
        return simple;
    }
    let none = Placed {
        grid: GridRef::Owned(std::sync::Arc::new(crate::physics::shape::Grid::empty())),
        model_offset: [0.0; 3],
        pos: [0.0; 3],
        is_full_block: false,
    };
    let fs = if fe { none.clone() } else { occlusion_shape(from) };
    let ts = if te { none } else { occlusion_shape(to) };
    if merged_face_occludes(&fs, &ts, dir) { 16 } else { simple }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: &str) -> BlockState {
        BlockState::parse(n).unwrap()
    }

    #[test]
    fn sturdy_faces() {
        let o = BlockPos::new(0, 0, 0);
        assert!(is_face_sturdy(s("minecraft:stone"), o, Direction::Up));
        let slab = s("minecraft:oak_slab[type=bottom]");
        assert!(is_face_sturdy(slab, o, Direction::Down));
        assert!(!is_face_sturdy(slab, o, Direction::Up));
        assert!(!is_face_sturdy(slab, o, Direction::North));
        let stairs = s("minecraft:oak_stairs[facing=north,half=bottom,shape=straight]");
        // the full back of north-facing stairs faces north
        assert!(is_face_sturdy(stairs, o, Direction::North));
        assert!(!is_face_sturdy(stairs, o, Direction::South));
        assert!(!is_face_sturdy(s("minecraft:glass_pane"), o, Direction::North));
        assert!(is_collision_shape_full_block(s("minecraft:stone"), o));
        assert!(!is_collision_shape_full_block(slab, o));
    }

    #[test]
    fn light_dampening() {
        let grass = s("minecraft:grass_block[snowy=false]");
        assert_eq!(light_dampening_into(grass, BlockState::AIR, Direction::Up), 0);
        assert_eq!(light_dampening_into(grass, s("minecraft:stone"), Direction::Up), 15);
        // a bottom slab above covers the face; a top slab does not
        assert_eq!(light_dampening_into(grass, s("minecraft:oak_slab[type=bottom,waterlogged=false]"), Direction::Up), 16);
        assert!(light_dampening_into(grass, s("minecraft:oak_slab[type=top,waterlogged=false]"), Direction::Up) < 15);
    }

    #[test]
    fn directions() {
        assert_eq!(Direction::from_y_rot(0.0), Direction::South);
        assert_eq!(Direction::from_y_rot(90.0), Direction::West);
        assert_eq!(Direction::from_y_rot(-90.0), Direction::East);
        assert_eq!(Direction::from_y_rot(180.0), Direction::North);
        assert_eq!(Direction::North.clock_wise(), Direction::East);
        assert_eq!(Direction::North.counter_clock_wise(), Direction::West);
    }
}
