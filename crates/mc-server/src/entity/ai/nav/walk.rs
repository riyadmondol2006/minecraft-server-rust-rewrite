//! vanilla `WalkNodeEvaluator` (+ `NodeEvaluator`, `PathfindingContext`, the static path type
//! of a block state).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::collections::HashMap;

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use super::{MobInfo, Nodes, PathType};
use crate::block::{StateExt, registry, tags};
use crate::physics::collide::{BlockView, Collider, CollisionContext};
use crate::physics::{Aabb, floor};

/// vanilla `PathComputationType` bits of the generated table
pub const LAND: u8 = 1;
pub const WATER: u8 = 2;
pub const AIR: u8 = 4;

/// vanilla BlockState.isPathfindable(type) (generated from the jar)
pub fn is_pathfindable(state: BlockState, ty: u8) -> bool {
    let i = state.0 as usize;
    if i >= crate::entity::generated::STATE_COUNT {
        return false;
    }
    let b = crate::entity::generated::PATHFINDABLE[i / 2];
    let bits = if i.is_multiple_of(2) { b & 15 } else { b >> 4 };
    bits & ty != 0
}

/// vanilla NodeEvaluator.isBurningBlock
pub fn is_burning_block(s: BlockState) -> bool {
    let n = s.block().name();
    tags::state_has(s, "minecraft:fire")
        || n == "minecraft:lava"
        || n == "minecraft:magma_block"
        || (tags::state_has(s, "minecraft:campfires") && s.bool_prop("lit"))
        || n == "minecraft:lava_cauldron"
}

/// vanilla WalkNodeEvaluator.getPathTypeFromState
pub fn path_type_from_state(s: BlockState) -> PathType {
    if s.is_air() {
        return PathType::Open;
    }
    let n = s.block().name();
    if tags::state_has(s, "minecraft:trapdoors") || n == "minecraft:lily_pad" || n == "minecraft:big_dripleaf" {
        return PathType::Trapdoor;
    }
    if n == "minecraft:powder_snow" {
        return PathType::PowderSnow;
    }
    if n == "minecraft:cactus" || n == "minecraft:sweet_berry_bush" {
        return PathType::Damaging;
    }
    if n == "minecraft:honey_block" {
        return PathType::StickyHoney;
    }
    if n == "minecraft:cocoa" {
        return PathType::Cocoa;
    }
    if n == "minecraft:wither_rose" || tags::state_has(s, "minecraft:speleothems") {
        return PathType::DamageCautious;
    }
    let f = s.fluid();
    if f.kind.ends_with("lava") {
        return PathType::Lava;
    }
    if is_burning_block(s) {
        return PathType::Fire;
    }
    let b = s.block();
    if registry::is_instance(b, "DoorBlock") {
        if s.bool_prop("open") {
            return PathType::DoorOpen;
        }
        return if door_by_hand(b) { PathType::DoorWoodClosed } else { PathType::DoorIronClosed };
    }
    if registry::is_instance(b, "BaseRailBlock") {
        return PathType::Rail;
    }
    if registry::is_instance(b, "LeavesBlock") {
        return PathType::Leaves;
    }
    if tags::state_has(s, "minecraft:fences")
        || tags::state_has(s, "minecraft:walls")
        || (registry::is_instance(b, "FenceGateBlock") && !s.bool_prop("open"))
    {
        return PathType::Fence;
    }
    if !is_pathfindable(s, LAND) {
        return PathType::Blocked;
    }
    if f.kind.ends_with("water") {
        return PathType::Water;
    }
    PathType::Open
}

/// vanilla WalkNodeEvaluator.getFloorLevel(level, pos)
pub fn floor_level(view: &dyn BlockView, pos: BlockPos) -> f64 {
    let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
    let s = view.block(below);
    let shape = view.collision_shape(s, below, &CollisionContext::default());
    below.y as f64 + if shape.is_empty() { 0.0 } else { shape.bounds().map(|b| b.max[1] - below.y as f64).unwrap_or(0.0) }
}

/// vanilla WalkNodeEvaluator.getPathTypeStatic
pub fn path_type_static(view: &dyn BlockView, min_y: i32, x: i32, y: i32, z: i32) -> PathType {
    let at = |x: i32, y: i32, z: i32| path_type_from_state(view.block(BlockPos::new(x, y, z)));
    let t = at(x, y, z);
    if t != PathType::Open || y < min_y + 1 {
        return t;
    }
    match at(x, y - 1, z) {
        PathType::Open | PathType::Water | PathType::Lava | PathType::Walkable => PathType::Open,
        PathType::Fire => PathType::Fire,
        PathType::Damaging => PathType::Damaging,
        PathType::StickyHoney => PathType::StickyHoney,
        PathType::PowderSnow => PathType::OnTopOfPowderSnow,
        PathType::DamageCautious => PathType::DamageCautious,
        PathType::Trapdoor => PathType::OnTopOfTrapdoor,
        _ => check_neighbour_blocks(view, x, y, z, PathType::Walkable),
    }
}

/// vanilla checkNeighbourBlocks
pub fn check_neighbour_blocks(view: &dyn BlockView, x: i32, y: i32, z: i32, t: PathType) -> PathType {
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                match path_type_from_state(view.block(BlockPos::new(x + dx, y + dy, z + dz))) {
                    PathType::Damaging => return PathType::DamagingInNeighbor,
                    PathType::Fire | PathType::Lava => return PathType::FireInNeighbor,
                    PathType::Water => return PathType::WaterBorder,
                    PathType::DamageCautious => return PathType::DamageCautious,
                    _ => {}
                }
            }
        }
    }
    t
}

const HORIZONTAL: [Direction; 4] = [Direction::North, Direction::East, Direction::South, Direction::West];

/// vanilla Direction.get2DDataValue (S=0, W=1, N=2, E=3)
fn data_2d(d: Direction) -> usize {
    match d {
        Direction::South => 0,
        Direction::West => 1,
        Direction::North => 2,
        Direction::East => 3,
        _ => 0,
    }
}

fn clockwise(d: Direction) -> Direction {
    match d {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        _ => Direction::North,
    }
}

/// vanilla WalkNodeEvaluator state for one `findPath` run.
pub struct WalkNodeEvaluator<'a> {
    pub view: &'a dyn BlockView,
    pub mob: &'a MobInfo,
    pub nodes: Nodes,
    entity_width: i32,
    entity_height: i32,
    entity_depth: i32,
    path_types: HashMap<(i32, i32, i32), PathType>,
    collisions: HashMap<[u64; 6], bool>,
}

impl<'a> WalkNodeEvaluator<'a> {
    /// vanilla prepare
    pub fn new(view: &'a dyn BlockView, mob: &'a MobInfo) -> WalkNodeEvaluator<'a> {
        WalkNodeEvaluator {
            view,
            mob,
            nodes: Nodes::default(),
            entity_width: floor((mob.width + 1.0) as f64),
            entity_height: floor((mob.height + 1.0) as f64),
            entity_depth: floor((mob.width + 1.0) as f64),
            path_types: HashMap::new(),
            collisions: HashMap::new(),
        }
    }
    fn malus(&self, t: PathType) -> f32 {
        self.mob.malus.get(t)
    }
    /// vanilla getStart
    pub fn get_start(&mut self) -> Option<u32> {
        let m = self.mob;
        let mut start_y = floor(m.pos.y);
        let bx = floor(m.pos.x);
        let bz = floor(m.pos.z);
        let s = self.view.block(BlockPos::new(bx, start_y, bz));
        if self.mob.can_float && m.in_floatable_fluid {
            let mut s = s;
            while is_floatable(s) {
                start_y += 1;
                s = self.view.block(BlockPos::new(bx, start_y, bz));
            }
            start_y -= 1;
        } else if m.on_ground {
            start_y = floor(m.pos.y + 0.5);
        } else {
            let mut y = floor(m.pos.y + 1.0);
            while y > m.min_y {
                start_y = y;
                y -= 1;
                let below = self.view.block(BlockPos::new(bx, y, bz));
                if !below.is_air() && !is_pathfindable(below, LAND) {
                    break;
                }
            }
        }
        let start_pos = BlockPos::new(bx, start_y, bz);
        if !self.can_start_at(start_pos) {
            let b = m.bb;
            for (x, z) in [(b.min[0], b.min[2]), (b.min[0], b.max[2]), (b.max[0], b.min[2]), (b.max[0], b.max[2])] {
                let p = BlockPos::new(floor(x), start_y, floor(z));
                if self.can_start_at(p) {
                    return Some(self.start_node(p));
                }
            }
        }
        Some(self.start_node(start_pos))
    }
    fn start_node(&mut self, p: BlockPos) -> u32 {
        let i = self.nodes.get_or_create(p.x, p.y, p.z);
        let t = self.cached_path_type(p.x, p.y, p.z);
        let c = self.malus(t);
        let n = self.nodes.m(i);
        n.ty = t;
        n.cost_malus = c;
        i
    }
    fn can_start_at(&mut self, p: BlockPos) -> bool {
        let t = self.cached_path_type(p.x, p.y, p.z);
        t != PathType::Open && self.malus(t) >= 0.0
    }
    /// vanilla getTarget → getTargetNodeAt (a node at the floored position)
    pub fn target_node(&mut self, x: f64, y: f64, z: f64) -> u32 {
        self.nodes.get_or_create(floor(x), floor(y), floor(z))
    }
    /// vanilla getNeighbors
    pub fn get_neighbors(&mut self, out: &mut Vec<u32>, pos: u32) {
        let (px, py, pz, pmalus) = {
            let n = self.nodes.n(pos);
            (n.x, n.y, n.z, n.cost_malus)
        };
        let mut jump = 0;
        let above = self.cached_path_type(px, py + 1, pz);
        let current = self.cached_path_type(px, py, pz);
        if self.malus(above) >= 0.0 && current != PathType::StickyHoney {
            jump = floor((1.0f32.max(self.mob.max_up_step)) as f64);
        }
        let pos_height = self.floor_level_of(BlockPos::new(px, py, pz));
        let mut reusable: [Option<u32>; 4] = [None; 4];
        for dir in HORIZONTAL {
            let (dx, _, dz) = dir.offset();
            let node = self.find_accepted_node(px + dx, py, pz + dz, jump, pos_height, dir, current);
            reusable[data_2d(dir)] = node;
            if self.is_neighbor_valid(node, pmalus) {
                out.push(node.expect("valid"));
            }
        }
        for dir in HORIZONTAL {
            let second = clockwise(dir);
            if self.is_diagonal_valid3(pos, reusable[data_2d(dir)], reusable[data_2d(second)]) {
                let (dx, _, dz) = dir.offset();
                let (sx, _, sz) = second.offset();
                let d = self.find_accepted_node(px + dx + sx, py, pz + dz + sz, jump, pos_height, dir, current);
                if self.is_diagonal_valid1(d) {
                    out.push(d.expect("valid"));
                }
            }
        }
    }
    fn is_neighbor_valid(&self, n: Option<u32>, current_malus: f32) -> bool {
        match n {
            None => false,
            Some(i) => {
                let n = self.nodes.n(i);
                !(n.closed || (n.cost_malus < 0.0 && current_malus >= 0.0))
            }
        }
    }
    fn is_diagonal_valid3(&self, pos: u32, ew: Option<u32>, ns: Option<u32>) -> bool {
        let (Some(ew), Some(ns)) = (ew, ns) else { return false };
        let p = self.nodes.n(pos);
        let ew = self.nodes.n(ew);
        let ns = self.nodes.n(ns);
        if ns.y > p.y || ew.y > p.y || ew.ty == PathType::WalkableDoor || ns.ty == PathType::WalkableDoor {
            return false;
        }
        if self.mob.width > 1.0 && (ew.cost_malus > 0.0 || ns.cost_malus > 0.0) {
            return false;
        }
        let between_posts = ns.ty == PathType::Fence && ew.ty == PathType::Fence && (self.mob.width as f64) < 0.5;
        (ns.y < p.y || ns.cost_malus >= 0.0 || between_posts) && (ew.y < p.y || ew.cost_malus >= 0.0 || between_posts)
    }
    fn is_diagonal_valid1(&self, d: Option<u32>) -> bool {
        match d {
            None => false,
            Some(i) => {
                let n = self.nodes.n(i);
                !(n.closed || n.ty == PathType::WalkableDoor || n.cost_malus < 0.0)
            }
        }
    }
    fn has_partial_collision(t: PathType) -> bool {
        matches!(t, PathType::Fence | PathType::DoorWoodClosed | PathType::DoorIronClosed)
    }
    /// vanilla canReachWithoutCollision
    fn can_reach_without_collision(&mut self, to: u32) -> bool {
        let mut bb = self.mob.bb;
        let n = self.nodes.n(to);
        let (xs, ys, zs) = (bb.xsize(), bb.ysize(), bb.zsize());
        let delta = mc_protocol::types::Vec3::new(
            n.x as f64 - self.mob.pos.x + xs / 2.0,
            n.y as f64 - self.mob.pos.y + ys / 2.0,
            n.z as f64 - self.mob.pos.z + zs / 2.0,
        );
        let len = crate::physics::vec::length_sqr(delta).sqrt();
        let steps = (len / bb.size()).ceil() as i32;
        if steps <= 0 {
            return true;
        }
        let d2 = crate::physics::vec::scale(delta, (1.0f32 / steps as f32) as f64);
        for _ in 1..=steps {
            bb = bb.moved(d2);
            if self.has_collisions(bb) {
                return false;
            }
        }
        true
    }
    /// vanilla getFloorLevel(pos) (floatable fluids for floating mobs)
    fn floor_level_of(&self, pos: BlockPos) -> f64 {
        if self.mob.can_float && is_floatable(self.view.block(pos)) {
            return pos.y as f64 + 0.5;
        }
        floor_level(self.view, pos)
    }
    fn mob_jump_height(&self) -> f64 {
        1.125f64.max(self.mob.max_up_step as f64)
    }
    /// vanilla findAcceptedNode
    #[allow(clippy::too_many_arguments)]
    fn find_accepted_node(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        jump: i32,
        node_height: f64,
        dir: Direction,
        current: PathType,
    ) -> Option<u32> {
        let mut best: Option<u32> = None;
        let max_y_target = self.floor_level_of(BlockPos::new(x, y, z));
        if max_y_target - node_height > self.mob_jump_height() {
            return None;
        }
        let t = self.cached_path_type(x, y, z);
        let cost = self.malus(t);
        if cost >= 0.0 {
            best = Some(self.node_and_update_cost_to_max(x, y, z, t, cost));
        }
        if Self::has_partial_collision(current)
            && let Some(b) = best
            && self.nodes.n(b).cost_malus >= 0.0
            && !self.can_reach_without_collision(b)
        {
            best = None;
        }
        if t == PathType::Walkable {
            return best;
        }
        let best_bad = best.is_none_or(|b| self.nodes.n(b).cost_malus < 0.0);
        if best_bad
            && jump > 0
            && (t != PathType::Fence || self.mob.can_walk_over_fences)
            && t != PathType::UnpassableRail
            && t != PathType::Trapdoor
            && t != PathType::PowderSnow
        {
            best = self.try_jump_on(x, y, z, jump, node_height, dir, current);
        } else if t == PathType::Water && !self.mob.can_float {
            best = self.try_first_non_water_below(x, y, z, best);
        } else if t == PathType::Open {
            best = Some(self.try_first_ground_below(x, y, z));
        } else if Self::has_partial_collision(t) && best.is_none() {
            best = Some(self.closed_node(x, y, z, t));
        }
        best
    }
    fn node_and_update_cost_to_max(&mut self, x: i32, y: i32, z: i32, t: PathType, cost: f32) -> u32 {
        let i = self.nodes.get_or_create(x, y, z);
        let n = self.nodes.m(i);
        n.ty = t;
        n.cost_malus = n.cost_malus.max(cost);
        i
    }
    fn blocked_node(&mut self, x: i32, y: i32, z: i32) -> u32 {
        let i = self.nodes.get_or_create(x, y, z);
        let n = self.nodes.m(i);
        n.ty = PathType::Blocked;
        n.cost_malus = -1.0;
        i
    }
    fn closed_node(&mut self, x: i32, y: i32, z: i32, t: PathType) -> u32 {
        let i = self.nodes.get_or_create(x, y, z);
        let n = self.nodes.m(i);
        n.closed = true;
        n.ty = t;
        n.cost_malus = t.default_malus();
        i
    }
    /// vanilla tryJumpOn
    #[allow(clippy::too_many_arguments)]
    fn try_jump_on(&mut self, x: i32, y: i32, z: i32, jump: i32, node_height: f64, dir: Direction, current: PathType) -> Option<u32> {
        let above = self.find_accepted_node(x, y + 1, z, jump - 1, node_height, dir, current)?;
        if self.mob.width >= 1.0 {
            return Some(above);
        }
        let at = self.nodes.n(above);
        if at.ty != PathType::Open && at.ty != PathType::Walkable {
            return Some(above);
        }
        let (ax, ay, az) = (at.x, at.y, at.z);
        let (sx, _, sz) = dir.offset();
        let cx = (x - sx) as f64 + 0.5;
        let cz = (z - sz) as f64 + 0.5;
        let hw = self.mob.width as f64 / 2.0;
        let y0 = self.floor_level_of(BlockPos::new(floor(cx), y + 1, floor(cz))) + 0.001;
        let y1 = self.mob.height as f64 + self.floor_level_of(BlockPos::new(ax, ay, az)) - 0.002;
        let grow = Aabb::new(cx - hw, y0, cz - hw, cx + hw, y1, cz + hw);
        if self.has_collisions(grow) {
            return None;
        }
        Some(above)
    }
    /// vanilla tryFindFirstNonWaterBelow
    fn try_first_non_water_below(&mut self, x: i32, mut y: i32, z: i32, mut best: Option<u32>) -> Option<u32> {
        loop {
            y -= 1;
            if y <= self.mob.min_y {
                return best;
            }
            let t = self.cached_path_type(x, y, z);
            if t != PathType::Water {
                return best;
            }
            let c = self.malus(t);
            best = Some(self.node_and_update_cost_to_max(x, y, z, t, c));
        }
    }
    /// vanilla tryFindFirstGroundNodeBelow
    fn try_first_ground_below(&mut self, x: i32, y: i32, z: i32) -> u32 {
        let mut cy = y - 1;
        while cy >= self.mob.min_y {
            if y - cy > self.mob.max_fall_distance {
                return self.blocked_node(x, cy, z);
            }
            let t = self.cached_path_type(x, cy, z);
            let c = self.malus(t);
            if t != PathType::Open {
                if c >= 0.0 {
                    return self.node_and_update_cost_to_max(x, cy, z, t, c);
                }
                return self.blocked_node(x, cy, z);
            }
            cy -= 1;
        }
        self.blocked_node(x, y, z)
    }
    /// vanilla hasCollisions (cached per box)
    fn has_collisions(&mut self, b: Aabb) -> bool {
        let key = [b.min[0].to_bits(), b.min[1].to_bits(), b.min[2].to_bits(), b.max[0].to_bits(), b.max[1].to_bits(), b.max[2].to_bits()];
        if let Some(&v) = self.collisions.get(&key) {
            return v;
        }
        let who = Collider {
            pos: self.mob.pos,
            ctx: CollisionContext { entity_bottom: Some(self.mob.bb.min[1]), descending: false, is_player: false },
            border: Some(self.mob.border),
        };
        let v = !crate::physics::collide::no_collision(self.view, &who, &b, &[]);
        self.collisions.insert(key, v);
        v
    }
    /// vanilla getCachedPathType → getPathTypeOfMob
    pub fn cached_path_type(&mut self, x: i32, y: i32, z: i32) -> PathType {
        if let Some(&t) = self.path_types.get(&(x, y, z)) {
            return t;
        }
        let t = self.path_type_of_mob(x, y, z);
        self.path_types.insert((x, y, z), t);
        t
    }
    /// vanilla getPathTypeOfMob
    fn path_type_of_mob(&mut self, x: i32, y: i32, z: i32) -> PathType {
        let types = self.path_types_within_bb(x, y, z);
        if types.len() == 1 {
            return types[0];
        }
        if types.contains(&PathType::Fence) {
            return PathType::Fence;
        }
        if types.contains(&PathType::UnpassableRail) {
            return PathType::UnpassableRail;
        }
        let mut highest = PathType::Blocked;
        let mut highest_malus = self.malus(highest);
        for &t in &types {
            let m = self.malus(t);
            if m < 0.0 {
                return t;
            }
            if m >= highest_malus {
                highest_malus = m;
                highest = t;
            }
        }
        let cur = path_type_static(self.view, self.mob.min_y, x, y, z);
        if self.entity_width > 1 {
            let cheaper = self.malus(cur) < highest_malus;
            if cheaper && self.malus(PathType::BigMobsCloseToDanger) < highest_malus {
                return PathType::BigMobsCloseToDanger;
            }
            return highest;
        }
        if cur == PathType::Open && highest != PathType::Open && highest_malus == 0.0 {
            return PathType::Open;
        }
        highest
    }
    /// vanilla getPathTypeWithinMobBB (EnumSet: sorted, unique)
    fn path_types_within_bb(&self, x: i32, y: i32, z: i32) -> Vec<PathType> {
        let mut set: Vec<PathType> = Vec::with_capacity(4);
        let mp = self.mob.block_pos();
        for dx in 0..self.entity_width {
            for dy in 0..self.entity_height {
                for dz in 0..self.entity_depth {
                    let mut t = path_type_static(self.view, self.mob.min_y, x + dx, y + dy, z + dz);
                    if t == PathType::DoorWoodClosed && self.mob.can_open_doors && self.mob.can_pass_doors {
                        t = PathType::WalkableDoor;
                    }
                    if t == PathType::DoorOpen && !self.mob.can_pass_doors {
                        t = PathType::Blocked;
                    }
                    if t == PathType::Rail
                        && path_type_static(self.view, self.mob.min_y, mp.x, mp.y, mp.z) != PathType::Rail
                        && path_type_static(self.view, self.mob.min_y, mp.x, mp.y - 1, mp.z) != PathType::Rail
                    {
                        t = PathType::UnpassableRail;
                    }
                    if !set.contains(&t) {
                        set.push(t);
                    }
                }
            }
        }
        set.sort();
        set
    }
}

/// vanilla FluidTags.ENTITY_FLOATABLE (= #minecraft:water)
pub fn is_floatable(s: BlockState) -> bool {
    matches!(s.fluid().kind, "minecraft:water" | "minecraft:flowing_water")
}

/// BlockSetType.canOpenByHand of a door (generated interaction table)
fn door_by_hand(b: mc_data::Block) -> bool {
    crate::block::classes::BLOCK_SOUNDS.iter().find(|x| x.0 == b.0).is_none_or(|x| x.3)
}
