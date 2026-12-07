//! Per-state light properties and the shape tests of the vanilla light engine.
//!
//! vanilla: `BlockBehaviour.BlockStateBase` (`lightDampening`, `getLightEmission`,
//! `useShapeForLightOcclusion`, `occlusionShapesByFace`), `LightEngine.isEmptyShape`,
//! `LightEngine.getOcclusionShape(state, dir)`, `LightEngine.shapeOccludes`,
//! `Shapes.faceShapeOccludes`, `VoxelShape.getFaceShape`.

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_data::BlockState;

use crate::generated::USE_SHAPE_FOR_LIGHT_OCCLUSION;

/// Direction ordinals as in vanilla `Direction.values()`.
pub const DOWN: usize = 0;
pub const UP: usize = 1;
pub const NORTH: usize = 2;
pub const SOUTH: usize = 3;
pub const WEST: usize = 4;
pub const EAST: usize = 5;
/// `(dx, dy, dz)` per direction ordinal.
pub const OFFSETS: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];
#[inline]
pub const fn opposite(dir: usize) -> usize {
    dir ^ 1
}

const FLAG_EMPTY_SHAPE: u8 = 1;
const FLAG_USE_SHAPE: u8 = 2;

/// Light-relevant properties of one block state, packed for the hot loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateLight {
    /// `getLightDampening()` (0..=15).
    pub dampening: u8,
    /// `getLightEmission()` (0..=15).
    pub emission: u8,
    flags: u8,
    /// Face id of `LightEngine.getOcclusionShape(state, dir)` per direction ordinal.
    pub faces: [u16; 6],
}

impl StateLight {
    /// Properties as a running vanilla server reports them: `getLightDampening()`,
    /// `getLightEmission()`, `LightEngine.isEmptyShape`, `useShapeForLightOcclusion()` and the
    /// face id of `LightEngine.getOcclusionShape(state, dir)` per direction ordinal.
    pub fn new(dampening: u8, emission: u8, empty_shape: bool, use_shape: bool, faces: [u16; 6]) -> Self {
        let flags = if empty_shape { FLAG_EMPTY_SHAPE } else { 0 } | if use_shape { FLAG_USE_SHAPE } else { 0 };
        StateLight { dampening: dampening & 15, emission: emission & 15, flags, faces }
    }
    /// vanilla `LightEngine.isEmptyShape`: `!(canOcclude && useShapeForLightOcclusion)`.
    #[inline]
    pub fn empty_shape(&self) -> bool {
        self.flags & FLAG_EMPTY_SHAPE != 0
    }
    /// vanilla `BlockState.useShapeForLightOcclusion()`.
    #[inline]
    pub fn use_shape(&self) -> bool {
        self.flags & FLAG_USE_SHAPE != 0
    }
    /// vanilla `LightEngine.getOpacity`: `max(1, dampening)`.
    #[inline]
    pub fn opacity(&self) -> i32 {
        (self.dampening as i32).max(1)
    }
}

/// The table of every state's light properties plus the face-occlusion matrix.
pub struct LightTable {
    states: Box<[StateLight]>,
    face_count: usize,
    /// `occludes[a * face_count + b]` = union of faces a and b covers the whole face.
    occludes: Box<[bool]>,
    /// Faces as 2D rectangles `[u0, v0, u1, v1]` (for tests and diagnostics).
    faces: Vec<Vec<[f64; 4]>>,
}

/// The process-wide table (built from `mc-data` on first use).
pub fn table() -> &'static LightTable {
    static TABLE: OnceLock<LightTable> = OnceLock::new();
    TABLE.get_or_init(LightTable::build)
}

/// Face id 0 is always the empty face.
pub const EMPTY_FACE: u16 = 0;

impl LightTable {
    #[inline]
    pub fn get(&self, s: BlockState) -> &StateLight {
        &self.states[s.0 as usize]
    }
    /// vanilla `LightEngine.shapeOccludes(from, to, direction)`.
    #[inline]
    pub fn shape_occludes(&self, from: &StateLight, to: &StateLight, dir: usize) -> bool {
        self.face_occludes(from.faces[dir], to.faces[opposite(dir)])
    }
    /// vanilla `Shapes.faceShapeOccludes(a, b)` for two face ids.
    #[inline]
    pub fn face_occludes(&self, a: u16, b: u16) -> bool {
        self.occludes[a as usize * self.face_count + b as usize]
    }
    /// vanilla `ChunkSkyLightSources.isEdgeOccluded(top, bottom)`.
    #[inline]
    pub fn is_edge_occluded(&self, top: &StateLight, bottom: &StateLight) -> bool {
        bottom.dampening != 0 || self.face_occludes(top.faces[DOWN], bottom.faces[UP])
    }
    /// A table from externally computed properties: `states[id]` per block-state id, and
    /// `occludes[a * face_count + b]` = vanilla `Shapes.faceShapeOccludes(face a, face b)`.
    pub fn from_parts(states: Vec<StateLight>, face_count: usize, occludes: Vec<bool>) -> Result<LightTable, String> {
        if states.is_empty() || states.len() > usize::from(u16::MAX) + 1 {
            return Err(format!("{} block states (1..=65536 supported)", states.len()));
        }
        if face_count == 0 || face_count > usize::from(u16::MAX) || face_count.checked_mul(face_count) != Some(occludes.len()) {
            return Err(format!("face table: {face_count} faces, {} occlusion entries", occludes.len()));
        }
        if let Some(s) = states.iter().find(|s| s.faces.iter().any(|&f| usize::from(f) >= face_count)) {
            return Err(format!("state with face ids {:?} outside 0..{face_count}", s.faces));
        }
        Ok(LightTable {
            states: states.into_boxed_slice(),
            face_count,
            occludes: occludes.into_boxed_slice(),
            faces: vec![Vec::new(); face_count],
        })
    }
    /// Number of block states in the table.
    pub fn len(&self) -> usize {
        self.states.len()
    }
    /// Whether the table has no states (never true for a usable table).
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
    pub fn face_count(&self) -> usize {
        self.face_count
    }
    /// Rectangles `[u0, v0, u1, v1]` of a face (u/v are the two axes other than the face
    /// axis, in x, y, z order).
    pub fn face_rects(&self, face: u16) -> &[[f64; 4]] {
        &self.faces[face as usize]
    }

    fn build() -> LightTable {
        let mut face_ids: HashMap<Vec<[u64; 4]>, u16> = HashMap::new();
        let mut faces: Vec<Vec<[f64; 4]>> = Vec::new();
        let mut intern = |rects: Vec<[f64; 4]>| -> u16 {
            let mut key: Vec<[u64; 4]> = rects.iter().map(|r| r.map(f64::to_bits)).collect();
            key.sort_unstable();
            key.dedup();
            *face_ids.entry(key).or_insert_with(|| {
                faces.push(rects);
                (faces.len() - 1) as u16
            })
        };
        assert_eq!(intern(Vec::new()), EMPTY_FACE);
        // Faces depend only on the occlusion shape: memoize per shape slice address.
        let mut by_shape: HashMap<(usize, usize, bool), [u16; 6]> = HashMap::new();
        let mut states = Vec::with_capacity(BlockState::COUNT);
        for id in 0..BlockState::COUNT {
            let s = BlockState(id as u16);
            let p = s.physical();
            let use_shape = use_shape_for_light_occlusion(s);
            let empty = !(p.can_occlude && use_shape);
            let faces = if empty {
                [EMPTY_FACE; 6]
            } else {
                let boxes = s.occlusion_shapes();
                *by_shape.entry((boxes.as_ptr() as usize, boxes.len(), p.solid_render)).or_insert_with(|| {
                    let mut f = [EMPTY_FACE; 6];
                    for (dir, slot) in f.iter_mut().enumerate() {
                        *slot = intern(face_rects(boxes, dir, p.solid_render));
                    }
                    f
                })
            };
            states.push(StateLight {
                dampening: p.light_block,
                emission: p.light_emission,
                flags: if empty { FLAG_EMPTY_SHAPE } else { 0 } | if use_shape { FLAG_USE_SHAPE } else { 0 },
                faces,
            });
        }
        let n = faces.len();
        let mut occludes = vec![false; n * n];
        for a in 0..n {
            for b in 0..n {
                occludes[a * n + b] = union_covers_face(&faces[a], &faces[b]);
            }
        }
        LightTable { states: states.into_boxed_slice(), face_count: n, occludes: occludes.into_boxed_slice(), faces }
    }
}

/// vanilla `BlockState.useShapeForLightOcclusion()` (generated table).
pub fn use_shape_for_light_occlusion(s: BlockState) -> bool {
    let id = s.0;
    let i = USE_SHAPE_FOR_LIGHT_OCCLUSION.partition_point(|&(_, hi)| hi < id);
    i < USE_SHAPE_FOR_LIGHT_OCCLUSION.len() && USE_SHAPE_FOR_LIGHT_OCCLUSION[i].0 <= id
}

/// vanilla `LightEngine.hasDifferentLightProperties(old, new)`.
pub fn has_different_light_properties(old: BlockState, new: BlockState) -> bool {
    if old == new {
        return false;
    }
    let t = table();
    let (o, n) = (t.get(old), t.get(new));
    n.dampening != o.dampening || n.emission != o.emission || n.use_shape() || o.use_shape()
}

/// The axes spanning a face of the given direction, in x, y, z order.
fn face_axes(dir: usize) -> (usize, usize, usize) {
    match dir {
        DOWN | UP => (1, 0, 2),
        NORTH | SOUTH => (2, 0, 1),
        _ => (0, 1, 2),
    }
}

/// vanilla `VoxelShape.getFaceShape(direction)` as 2D rectangles: the voxel slice containing
/// coordinate 0.9999999 (positive directions) or 1.0E-7 (negative) along the face axis.
fn face_rects(boxes: &[mc_data::Aabb], dir: usize, solid_render: bool) -> Vec<[f64; 4]> {
    if solid_render {
        // vanilla FULL_BLOCK_OCCLUSION_SHAPES
        return vec![[0.0, 0.0, 1.0, 1.0]];
    }
    let (axis, u, v) = face_axes(dir);
    let p = if dir & 1 == 1 { 0.9999999f64 } else { 1.0E-7f64 };
    boxes.iter().filter(|b| b.min[axis] <= p && p < b.max[axis]).map(|b| [b.min[u], b.min[v], b.max[u], b.max[v]]).collect()
}

/// vanilla `Shapes.faceShapeOccludes`: true iff the union of both faces covers the unit square.
fn union_covers_face(a: &[[f64; 4]], b: &[[f64; 4]]) -> bool {
    let rects: Vec<[f64; 4]> = a.iter().chain(b).copied().collect();
    if rects.is_empty() {
        return false;
    }
    let mut us = vec![0.0f64, 1.0];
    let mut vs = vec![0.0f64, 1.0];
    for r in &rects {
        for c in [r[0], r[2]] {
            if c > 0.0 && c < 1.0 {
                us.push(c);
            }
        }
        for c in [r[1], r[3]] {
            if c > 0.0 && c < 1.0 {
                vs.push(c);
            }
        }
    }
    us.sort_by(f64::total_cmp);
    us.dedup();
    vs.sort_by(f64::total_cmp);
    vs.dedup();
    for wu in us.windows(2) {
        let cu = (wu[0] + wu[1]) * 0.5;
        for wv in vs.windows(2) {
            let cv = (wv[0] + wv[1]) * 0.5;
            if !rects.iter().any(|r| r[0] <= cu && cu < r[2] && r[1] <= cv && cv < r[3]) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(s: &str) -> BlockState {
        BlockState::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn basic_properties() {
        let t = table();
        let air = t.get(BlockState::AIR);
        assert_eq!((air.dampening, air.emission, air.empty_shape()), (0, 0, true));
        let stone = t.get(st("minecraft:stone"));
        assert_eq!(stone.dampening, 15);
        assert!(!stone.empty_shape() || !stone.use_shape());
        assert_eq!(t.get(st("minecraft:glowstone")).emission, 15);
        assert_eq!(t.get(st("minecraft:torch")).emission, 14);
        assert_eq!(t.get(st("minecraft:water[level=0]")).dampening, 1);
    }

    #[test]
    fn slab_and_stair_faces() {
        let t = table();
        let bottom = *t.get(st("minecraft:stone_slab[type=bottom,waterlogged=false]"));
        let top = *t.get(st("minecraft:stone_slab[type=top,waterlogged=false]"));
        let double = *t.get(st("minecraft:stone_slab[type=double,waterlogged=false]"));
        let air = *t.get(BlockState::AIR);
        assert!(bottom.use_shape() && !bottom.empty_shape());
        assert!(!double.use_shape());
        // a bottom slab has an empty top face and a full bottom face (top slab: the reverse)
        assert!(!t.shape_occludes(&air, &bottom, DOWN));
        assert!(t.shape_occludes(&air, &bottom, UP));
        assert!(t.shape_occludes(&air, &top, DOWN));
        assert!(!t.shape_occludes(&air, &top, UP));
        // going down from a bottom slab: its full bottom face blocks
        assert!(t.shape_occludes(&bottom, &top, DOWN));
        // going down from a top slab into a bottom slab: both facing faces are empty
        assert!(!t.shape_occludes(&top, &bottom, DOWN));
        assert!(!t.shape_occludes(&double, &air, DOWN), "double slabs do not use their shape");
        assert!(has_different_light_properties(BlockState::AIR, bottom_state()));
        fn bottom_state() -> BlockState {
            BlockState::parse("minecraft:stone_slab[type=bottom,waterlogged=false]").unwrap()
        }
    }

    #[test]
    fn use_shape_lookup_bounds() {
        assert!(!use_shape_for_light_occlusion(BlockState(0)));
        let last = USE_SHAPE_FOR_LIGHT_OCCLUSION[USE_SHAPE_FOR_LIGHT_OCCLUSION.len() - 1];
        assert!(use_shape_for_light_occlusion(BlockState(last.1)));
        assert!(use_shape_for_light_occlusion(BlockState(last.0)));
        assert!(!use_shape_for_light_occlusion(BlockState(last.1 + 1)));
    }
}
