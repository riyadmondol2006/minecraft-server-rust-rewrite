//! vanilla `BlockCollisions`, `CollisionGetter` helpers and `Entity.collide` (axis order and
//! step-up). Pure functions over a [`BlockView`]; entity/player code owns the state.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::sync::Arc;

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Vec3};
use mc_world::Chunk;

use super::shape::{Grid, GridRef, Placed, has_large_collision_shape};
use super::{Aabb, Axis, floor, vec};

/// What vanilla's `EntityCollisionContext` exposes to context-dependent block shapes
/// (scaffolding, powder snow, ...). Extend as block behaviours need it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CollisionContext {
    /// Entity feet y (`EntityCollisionContext.entityBottom`); `None` = empty context.
    pub entity_bottom: Option<f64>,
    /// `isDescending` (sneaking players)
    pub descending: bool,
    /// `canStandOnFluid`-style flags may be added here by agent A.
    pub is_player: bool,
}

/// Read access to the blocks of one dimension, as collision code needs it.
pub trait BlockView {
    /// Loaded chunk at chunk coordinates (vanilla `getChunkForCollisions` → `null` when absent:
    /// unloaded chunks never collide).
    fn chunk(&self, cx: i32, cz: i32) -> Option<&Chunk>;
    /// Collision shape of `state` at a position (default: mc-data shape, moved by the block's
    /// model offset). Blocks with context-dependent shapes override this via `BlockBehaviour`.
    fn collision_shape(&self, state: BlockState, pos: BlockPos, ctx: &CollisionContext) -> Placed {
        crate::block::collision_shape(state, pos, ctx)
    }
    fn block(&self, pos: BlockPos) -> BlockState {
        self.chunk(pos.x >> 4, pos.z >> 4).map(|c| c.get_block((pos.x & 15) as u32, pos.y, (pos.z & 15) as u32)).unwrap_or(BlockState::AIR)
    }
}

/// vanilla `WorldBorder` geometry used for collisions (static extent; lerping borders are a
/// follow-up of the world-border owner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderBox {
    pub min_x: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_z: f64,
}

impl BorderBox {
    /// vanilla: WorldBorder.getDistanceToBorder(x, z)
    pub fn distance_to_border(&self, x: f64, z: f64) -> f64 {
        let from_north = z - self.min_z;
        let from_south = self.max_z - z;
        let from_west = x - self.min_x;
        let from_east = self.max_x - x;
        from_west.min(from_east).min(from_north).min(from_south)
    }
    /// vanilla: WorldBorder.isWithinBounds(x, z, margin)
    pub fn is_within_bounds(&self, x: f64, z: f64, margin: f64) -> bool {
        x >= self.min_x - margin && x < self.max_x + margin && z >= self.min_z - margin && z < self.max_z + margin
    }
    /// vanilla: WorldBorder.isInsideCloseToBorder(entity, box)
    pub fn is_inside_close_to_border(&self, entity_pos: Vec3, b: &Aabb) -> bool {
        let distance = b.xsize().abs().max(b.zsize().abs()).max(1.0);
        self.distance_to_border(entity_pos.x, entity_pos.z) < distance * 2.0 && self.is_within_bounds(entity_pos.x, entity_pos.z, distance)
    }
    /// vanilla: WorldBorder.getCollisionShape (floored/ceiled extent)
    pub fn collision_shape(&self) -> Placed {
        let g = Grid::outside_of(self.min_x.floor(), self.min_z.floor(), self.max_x.ceil(), self.max_z.ceil());
        Placed { grid: GridRef::Owned(Arc::new(g)), model_offset: [0.0; 3], pos: [0.0; 3], is_full_block: false }
    }
}

/// vanilla: BlockCollisions — block shapes (placed in world space) that overlap `b`.
/// Out-of-chunk blocks are skipped; the outer shell only counts blocks with large shapes.
pub fn block_collisions(view: &dyn BlockView, b: &Aabb, ctx: &CollisionContext, mut f: impl FnMut(BlockPos, Placed) -> bool) {
    let x0 = floor(b.min[0] - 1.0E-7) - 1;
    let x1 = floor(b.max[0] + 1.0E-7) + 1;
    let y0 = floor(b.min[1] - 1.0E-7) - 1;
    let y1 = floor(b.max[1] + 1.0E-7) + 1;
    let z0 = floor(b.min[2] - 1.0E-7) - 1;
    let z1 = floor(b.max[2] + 1.0E-7) + 1;
    let mut cached: Option<(i32, i32, Option<&Chunk>)> = None;
    // vanilla Cursor3D order: x fastest, then y, then z
    for z in z0..=z1 {
        for y in y0..=y1 {
            for x in x0..=x1 {
                let edges = (x == x0 || x == x1) as u8 + (y == y0 || y == y1) as u8 + (z == z0 || z == z1) as u8;
                if edges == 3 {
                    continue;
                }
                let (cx, cz) = (x >> 4, z >> 4);
                let chunk = match cached {
                    Some((px, pz, c)) if px == cx && pz == cz => c,
                    _ => {
                        let c = view.chunk(cx, cz);
                        cached = Some((cx, cz, c));
                        c
                    }
                };
                let Some(chunk) = chunk else { continue };
                let state = chunk.get_block((x & 15) as u32, y, (z & 15) as u32);
                if state.collision_shapes().is_empty() && !crate::block::has_custom_collision(state) {
                    continue;
                }
                if edges == 1 && !has_large_collision_shape(state) {
                    continue;
                }
                if edges == 2 && state.block() != moving_piston() {
                    continue;
                }
                let pos = BlockPos::new(x, y, z);
                let shape = view.collision_shape(state, pos, ctx);
                let hit = if shape.is_full_block {
                    b.intersects(&Aabb::new(x as f64, y as f64, z as f64, x as f64 + 1.0, y as f64 + 1.0, z as f64 + 1.0))
                } else {
                    !shape.is_empty() && shape.intersects(b)
                };
                if hit && !f(pos, shape) {
                    return;
                }
            }
        }
    }
}

fn moving_piston() -> mc_data::Block {
    static B: std::sync::OnceLock<mc_data::Block> = std::sync::OnceLock::new();
    *B.get_or_init(|| mc_data::Block::from_name("minecraft:moving_piston").expect("moving_piston"))
}

/// Who is colliding: position (for the world-border check) and the block-shape context.
#[derive(Clone, Copy, Debug)]
pub struct Collider {
    pub pos: Vec3,
    pub ctx: CollisionContext,
    pub border: Option<BorderBox>,
}

/// vanilla: Entity.collectColliders — entity shapes + border (when close) + block shapes.
pub fn collect_colliders(view: &dyn BlockView, who: &Collider, entity_shapes: &[Placed], b: &Aabb) -> Vec<Placed> {
    let mut out: Vec<Placed> = entity_shapes.to_vec();
    if let Some(border) = who.border
        && border.is_inside_close_to_border(who.pos, b)
    {
        out.push(border.collision_shape());
    }
    block_collisions(view, b, &who.ctx, |_, s| {
        out.push(s);
        true
    });
    out
}

/// vanilla: Shapes.collide(axis, moving, shapes, distance)
pub fn shapes_collide(axis: Axis, moving: &Aabb, shapes: &[Placed], mut distance: f64) -> f64 {
    for s in shapes {
        if distance.abs() < 1.0E-7 {
            return 0.0;
        }
        distance = s.collide(axis, moving, distance);
    }
    distance
}

/// vanilla: Direction.axisStepOrder
fn axis_step_order(m: Vec3) -> [Axis; 3] {
    if m.x.abs() < m.z.abs() { [Axis::Y, Axis::Z, Axis::X] } else { [Axis::Y, Axis::X, Axis::Z] }
}

/// vanilla: Entity.collideWithShapes
pub fn collide_with_shapes(movement: Vec3, b: &Aabb, shapes: &[Placed]) -> Vec3 {
    if shapes.is_empty() {
        return movement;
    }
    let mut resolved = Vec3::ZERO;
    for axis in axis_step_order(movement) {
        let m = vec::get(movement, axis);
        if m != 0.0 {
            let c = shapes_collide(axis, &b.moved(resolved), shapes, m);
            resolved = vec::with(resolved, axis, c);
        }
    }
    resolved
}

/// vanilla: Entity.collideBoundingBox
pub fn collide_bounding_box(view: &dyn BlockView, who: &Collider, movement: Vec3, b: &Aabb, entity_shapes: &[Placed]) -> Vec3 {
    let shapes = collect_colliders(view, who, entity_shapes, &b.expand_towards(movement));
    collide_with_shapes(movement, b, &shapes)
}

/// vanilla: Entity.collectCandidateStepUpHeights
fn candidate_step_heights(b: &Aabb, colliders: &[Placed], max_step: f32, skip: f32) -> Vec<f32> {
    let mut set: Vec<f32> = Vec::with_capacity(4);
    for c in colliders {
        for coord in c.coords(Axis::Y) {
            let rel = (coord - b.min[1]) as f32;
            if rel >= 0.0 && rel != skip {
                if rel > max_step {
                    break;
                }
                if !set.contains(&rel) {
                    set.push(rel);
                }
            }
        }
    }
    set.sort_by(|a, b| a.total_cmp(b));
    set
}

/// vanilla: Entity.collide — collision with step-up. `entity_shapes` are the colliding entity
/// shapes (boats, shulkers; vanilla `getEntityCollisions` over the box expanded by the move and
/// step height), supplied by the caller.
pub fn collide(
    view: &dyn BlockView,
    who: &Collider,
    b: &Aabb,
    movement: Vec3,
    max_up_step: f32,
    on_ground: bool,
    entity_shapes: &[Placed],
) -> Vec3 {
    let step = if vec::length_sqr(movement) == 0.0 { movement } else { collide_bounding_box(view, who, movement, b, entity_shapes) };
    let x_collision = movement.x != step.x;
    let y_collision = movement.y != step.y;
    let z_collision = movement.z != step.z;
    let on_ground_after = y_collision && movement.y < 0.0;
    if max_up_step > 0.0 && (on_ground_after || on_ground) && (x_collision || z_collision) {
        let grounded = if on_ground_after { b.moved(Vec3::new(0.0, step.y, 0.0)) } else { *b };
        let mut step_up = grounded.expand_towards(Vec3::new(movement.x, max_up_step as f64, movement.z));
        if !on_ground_after {
            step_up = step_up.expand_towards(Vec3::new(0.0, -9.999999747378752E-6, 0.0));
        }
        let colliders = collect_colliders(view, who, entity_shapes, &step_up);
        let skip = step.y as f32;
        for h in candidate_step_heights(&grounded, &colliders, max_up_step, skip) {
            let from_ground = collide_with_shapes(Vec3::new(movement.x, h as f64, movement.z), &grounded, &colliders);
            if vec::horizontal_distance_sqr(from_ground) > vec::horizontal_distance_sqr(step) {
                let to_ground = b.min[1] - grounded.min[1];
                return Vec3::new(from_ground.x, from_ground.y - to_ground, from_ground.z);
            }
        }
    }
    step
}

/// vanilla: CollisionGetter.noCollision(entity, box) for blocks + border (entity shapes are
/// passed by the caller).
pub fn no_collision(view: &dyn BlockView, who: &Collider, b: &Aabb, entity_shapes: &[Placed]) -> bool {
    if entity_shapes.iter().any(|s| s.intersects(b)) {
        return false;
    }
    let mut free = true;
    block_collisions(view, b, &who.ctx, |_, _| {
        free = false;
        false
    });
    if !free {
        return false;
    }
    if let Some(border) = who.border
        && border.is_inside_close_to_border(who.pos, b)
        && border.collision_shape().intersects(b)
    {
        return false;
    }
    true
}

/// vanilla: CollisionGetter.findSupportingBlock — the colliding block nearest to the entity
/// position (ties: the greater BlockPos by `Vec3i.compareTo`, i.e. y, then z, then x).
pub fn find_supporting_block(view: &dyn BlockView, who: &Collider, b: &Aabb) -> Option<BlockPos> {
    let mut best: Option<BlockPos> = None;
    let mut best_d = f64::MAX;
    block_collisions(view, b, &who.ctx, |pos, _| {
        let d = dist_to_center_sqr(pos, who.pos);
        if d < best_d || (d == best_d && best.is_none_or(|m| vec3i_cmp(m, pos).is_lt())) {
            best = Some(pos);
            best_d = d;
        }
        true
    });
    best
}

/// vanilla: Vec3i.distToCenterSqr(Position)
fn dist_to_center_sqr(p: BlockPos, v: Vec3) -> f64 {
    let dx = p.x as f64 + 0.5 - v.x;
    let dy = p.y as f64 + 0.5 - v.y;
    let dz = p.z as f64 + 0.5 - v.z;
    dx * dx + dy * dy + dz * dz
}

/// vanilla: Vec3i.compareTo (y, then z, then x)
fn vec3i_cmp(a: BlockPos, b: BlockPos) -> std::cmp::Ordering {
    a.y.cmp(&b.y).then(a.z.cmp(&b.z)).then(a.x.cmp(&b.x))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mc_world::ChunkPos;
    use std::collections::HashMap;

    /// A tiny world for physics tests.
    pub struct TestWorld {
        pub chunks: HashMap<(i32, i32), Chunk>,
    }
    impl TestWorld {
        pub fn new() -> Self {
            TestWorld { chunks: HashMap::new() }
        }
        pub fn set(&mut self, x: i32, y: i32, z: i32, s: BlockState) {
            let c = self.chunks.entry((x >> 4, z >> 4)).or_insert_with(|| Chunk::new(ChunkPos::new(x >> 4, z >> 4), -64, 384, 0));
            c.set_block((x & 15) as u32, y, (z & 15) as u32, s);
        }
    }
    impl BlockView for TestWorld {
        fn chunk(&self, cx: i32, cz: i32) -> Option<&Chunk> {
            self.chunks.get(&(cx, cz))
        }
        fn collision_shape(&self, state: BlockState, pos: BlockPos, _ctx: &CollisionContext) -> Placed {
            super::super::shape::default_collision(state, pos.x, pos.y, pos.z)
        }
    }

    fn floor_world() -> TestWorld {
        let mut w = TestWorld::new();
        let stone = BlockState::parse("minecraft:stone").unwrap();
        for x in -3..=3 {
            for z in -3..=3 {
                w.set(x, 63, z, stone);
            }
        }
        w
    }

    fn who(pos: Vec3) -> Collider {
        Collider { pos, ctx: CollisionContext::default(), border: None }
    }

    #[test]
    fn lands_on_floor() {
        let w = floor_world();
        let pos = Vec3::new(0.5, 64.5, 0.5);
        let b = Aabb::for_entity(pos, 0.6, 1.8);
        let m = collide(&w, &who(pos), &b, Vec3::new(0.0, -1.0, 0.0), 0.6, false, &[]);
        assert_eq!(m.y, -0.5);
    }

    #[test]
    fn walks_into_wall_and_steps_onto_slab() {
        let mut w = floor_world();
        let stone = BlockState::parse("minecraft:stone").unwrap();
        // a two-high wall at x = 2
        w.set(2, 64, 0, stone);
        w.set(2, 65, 0, stone);
        let pos = Vec3::new(1.5, 64.0, 0.5);
        let b = Aabb::for_entity(pos, 0.6, 1.8);
        let m = collide(&w, &who(pos), &b, Vec3::new(0.5, 0.0, 0.0), 0.6, true, &[]);
        // vanilla boxes use the float half width (0.3f = 0.30000001192092896)
        let half = (0.6f32 / 2.0) as f64;
        assert_eq!(m.x, 2.0 - (1.5 + half), "stopped at the wall face: {m:?}");
        // a bottom slab is climbed with the 0.6 step height
        let slab = BlockState::parse("minecraft:stone_slab[type=bottom]").unwrap();
        w.set(-2, 64, 0, slab);
        let pos = Vec3::new(-0.5, 64.0, 0.5);
        let b = Aabb::for_entity(pos, 0.6, 1.8);
        let m = collide(&w, &who(pos), &b, Vec3::new(-0.5, 0.0, 0.0), 0.6, true, &[]);
        assert_eq!(m.x, -0.5);
        assert_eq!(m.y, 0.5, "stepped up onto the slab");
        // a full block is too high to step onto
        w.set(-2, 64, 0, stone);
        let m = collide(&w, &who(pos), &b, Vec3::new(-0.5, 0.0, 0.0), 0.6, true, &[]);
        assert!(m.y == 0.0 && m.x == -1.0 - (-0.5 - half), "{m:?}");
    }

    #[test]
    fn supporting_block_and_no_collision() {
        let w = floor_world();
        let pos = Vec3::new(0.5, 64.0, 0.5);
        let b = Aabb::for_entity(pos, 0.6, 1.8);
        let test = Aabb::new(b.min[0], b.min[1] - 1.0E-6, b.min[2], b.max[0], b.min[1], b.max[2]);
        assert_eq!(find_supporting_block(&w, &who(pos), &test), Some(BlockPos::new(0, 63, 0)));
        assert!(no_collision(&w, &who(pos), &b.deflate(1.0E-7), &[]));
        let inside = Aabb::for_entity(Vec3::new(0.5, 63.5, 0.5), 0.6, 1.8);
        assert!(!no_collision(&w, &who(pos), &inside, &[]));
        // unloaded chunks never collide
        let far = Aabb::for_entity(Vec3::new(100.5, 63.5, 0.5), 0.6, 1.8);
        assert!(no_collision(&w, &who(pos), &far, &[]));
    }

    #[test]
    fn world_border_blocks_movement() {
        let w = floor_world();
        let pos = Vec3::new(2.5, 64.0, 0.5);
        let c = Collider {
            pos,
            ctx: CollisionContext::default(),
            border: Some(BorderBox { min_x: -3.0, min_z: -3.0, max_x: 3.0, max_z: 3.0 }),
        };
        let b = Aabb::for_entity(pos, 0.6, 1.8);
        let m = collide(&w, &c, &b, Vec3::new(1.0, 0.0, 0.0), 0.6, true, &[]);
        assert_eq!(m.x, 3.0 - (2.5 + (0.6f32 / 2.0) as f64), "{m:?}");
    }
}
