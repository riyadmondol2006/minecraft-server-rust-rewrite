//! vanilla pathfinding: `Node`/`Target`/`Path`, `BinaryHeap`, `PathFinder`, `PathType`,
//! `WalkNodeEvaluator` ([`walk`]) and `PathNavigation`/`GroundPathNavigation` ([`navigation`]).
//!
//! Nodes live in an arena keyed by vanilla `Node.createHash` (collisions included, like the
//! `Int2ObjectOpenHashMap` vanilla uses); the open set is vanilla's binary heap over arena
//! indices.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod navigation;
pub mod walk;

use std::collections::HashMap;

use mc_protocol::types::{BlockPos, Vec3};

/// vanilla PathType (id order) with its default malus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PathType {
    Blocked = 0,
    Open,
    Walkable,
    WalkableDoor,
    Trapdoor,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    StickyHoney,
    Cocoa,
    DamageCautious,
    OnTopOfTrapdoor,
    BigMobsCloseToDanger,
}

pub const PATH_TYPE_COUNT: usize = 27;

impl PathType {
    pub const ALL: [PathType; PATH_TYPE_COUNT] = [
        PathType::Blocked,
        PathType::Open,
        PathType::Walkable,
        PathType::WalkableDoor,
        PathType::Trapdoor,
        PathType::PowderSnow,
        PathType::OnTopOfPowderSnow,
        PathType::Fence,
        PathType::Lava,
        PathType::Water,
        PathType::WaterBorder,
        PathType::Rail,
        PathType::UnpassableRail,
        PathType::FireInNeighbor,
        PathType::Fire,
        PathType::DamagingInNeighbor,
        PathType::Damaging,
        PathType::DoorOpen,
        PathType::DoorWoodClosed,
        PathType::DoorIronClosed,
        PathType::Breach,
        PathType::Leaves,
        PathType::StickyHoney,
        PathType::Cocoa,
        PathType::DamageCautious,
        PathType::OnTopOfTrapdoor,
        PathType::BigMobsCloseToDanger,
    ];
    /// vanilla PathType.getMalus (defaults)
    pub fn default_malus(self) -> f32 {
        use PathType::*;
        match self {
            Blocked | PowderSnow | Fence | Lava | UnpassableRail | Damaging | DoorWoodClosed | DoorIronClosed | Leaves => -1.0,
            Water | WaterBorder | FireInNeighbor | DamagingInNeighbor | StickyHoney => 8.0,
            Fire => 16.0,
            Breach | BigMobsCloseToDanger => 4.0,
            _ => 0.0,
        }
    }
}

/// Per-mob pathfinding malus overrides (vanilla `Mob.pathfindingMalus`).
#[derive(Clone, Debug)]
pub struct Malus {
    values: [f32; PATH_TYPE_COUNT],
}

impl Default for Malus {
    fn default() -> Self {
        let mut values = [0.0; PATH_TYPE_COUNT];
        for t in PathType::ALL {
            values[t as usize] = t.default_malus();
        }
        Malus { values }
    }
}

impl Malus {
    pub fn get(&self, t: PathType) -> f32 {
        self.values[t as usize]
    }
    pub fn set(&mut self, t: PathType, v: f32) {
        self.values[t as usize] = v;
    }
}

/// vanilla Node (arena entry).
#[derive(Clone, Debug)]
pub struct Node {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub g: f32,
    pub h: f32,
    pub f: f32,
    pub came_from: Option<u32>,
    pub closed: bool,
    pub walked_distance: f32,
    pub cost_malus: f32,
    pub heap_idx: i32,
    pub ty: PathType,
}

impl Node {
    pub fn new(x: i32, y: i32, z: i32) -> Node {
        Node {
            x,
            y,
            z,
            g: 0.0,
            h: 0.0,
            f: 0.0,
            came_from: None,
            closed: false,
            walked_distance: 0.0,
            cost_malus: 0.0,
            heap_idx: -1,
            ty: PathType::Blocked,
        }
    }
    /// vanilla Node.createHash
    pub fn hash(x: i32, y: i32, z: i32) -> i32 {
        (y & 255) | ((x & 32767) << 8) | ((z & 32767) << 24) | (if x < 0 { i32::MIN } else { 0 }) | (if z < 0 { 32768 } else { 0 })
    }
    pub fn pos(&self) -> BlockPos {
        BlockPos::new(self.x, self.y, self.z)
    }
    pub fn distance_to(&self, o: &Node) -> f32 {
        let (xd, yd, zd) = ((o.x - self.x) as f32, (o.y - self.y) as f32, (o.z - self.z) as f32);
        (xd * xd + yd * yd + zd * zd).sqrt()
    }
    pub fn distance_to_xyz(&self, x: i32, y: i32, z: i32) -> f32 {
        let (xd, yd, zd) = ((x - self.x) as f32, (y - self.y) as f32, (z - self.z) as f32);
        (xd * xd + yd * yd + zd * zd).sqrt()
    }
    pub fn distance_manhattan_xyz(&self, x: i32, y: i32, z: i32) -> f32 {
        ((x - self.x).abs() as f32) + ((y - self.y).abs() as f32) + ((z - self.z).abs() as f32)
    }
    pub fn in_open_set(&self) -> bool {
        self.heap_idx >= 0
    }
}

/// The node arena of one pathfinding run (vanilla `NodeEvaluator.nodes`).
#[derive(Default)]
pub struct Nodes {
    pub arena: Vec<Node>,
    by_hash: HashMap<i32, u32>,
}

impl Nodes {
    pub fn clear(&mut self) {
        self.arena.clear();
        self.by_hash.clear();
    }
    /// vanilla getNode(x, y, z): computeIfAbsent(createHash)
    pub fn get_or_create(&mut self, x: i32, y: i32, z: i32) -> u32 {
        let h = Node::hash(x, y, z);
        if let Some(&i) = self.by_hash.get(&h) {
            return i;
        }
        let i = self.arena.len() as u32;
        self.arena.push(Node::new(x, y, z));
        self.by_hash.insert(h, i);
        i
    }
    pub fn n(&self, i: u32) -> &Node {
        &self.arena[i as usize]
    }
    pub fn m(&mut self, i: u32) -> &mut Node {
        &mut self.arena[i as usize]
    }
}

/// vanilla BinaryHeap over arena indices.
#[derive(Default)]
pub struct BinaryHeap {
    heap: Vec<u32>,
}

impl BinaryHeap {
    pub fn clear(&mut self) {
        self.heap.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }
    pub fn insert(&mut self, nodes: &mut Nodes, i: u32) {
        let idx = self.heap.len();
        self.heap.push(i);
        nodes.m(i).heap_idx = idx as i32;
        self.up_heap(nodes, idx);
    }
    pub fn pop(&mut self, nodes: &mut Nodes) -> u32 {
        let popped = self.heap[0];
        let last = self.heap.pop().expect("non-empty heap");
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.down_heap(nodes, 0);
        }
        nodes.m(popped).heap_idx = -1;
        popped
    }
    pub fn change_cost(&mut self, nodes: &mut Nodes, i: u32, new_cost: f32) {
        let old = nodes.n(i).f;
        nodes.m(i).f = new_cost;
        let idx = nodes.n(i).heap_idx as usize;
        if new_cost < old {
            self.up_heap(nodes, idx);
        } else {
            self.down_heap(nodes, idx);
        }
    }
    fn up_heap(&mut self, nodes: &mut Nodes, mut idx: usize) {
        let node = self.heap[idx];
        let cost = nodes.n(node).f;
        while idx > 0 {
            let parent_idx = (idx - 1) >> 1;
            let parent = self.heap[parent_idx];
            if cost >= nodes.n(parent).f {
                break;
            }
            self.heap[idx] = parent;
            nodes.m(parent).heap_idx = idx as i32;
            idx = parent_idx;
        }
        self.heap[idx] = node;
        nodes.m(node).heap_idx = idx as i32;
    }
    fn down_heap(&mut self, nodes: &mut Nodes, mut idx: usize) {
        let node = self.heap[idx];
        let cost = nodes.n(node).f;
        let size = self.heap.len();
        loop {
            let left = 1 + (idx << 1);
            let right = left + 1;
            if left >= size {
                break;
            }
            let lnode = self.heap[left];
            let lcost = nodes.n(lnode).f;
            let (rnode, rcost) = if right >= size { (None, f32::INFINITY) } else { (Some(self.heap[right]), nodes.n(self.heap[right]).f) };
            if lcost >= rcost {
                if rcost >= cost {
                    break;
                }
                let r = rnode.expect("right exists when its cost is finite");
                self.heap[idx] = r;
                nodes.m(r).heap_idx = idx as i32;
                idx = right;
            } else {
                if lcost >= cost {
                    break;
                }
                self.heap[idx] = lnode;
                nodes.m(lnode).heap_idx = idx as i32;
                idx = left;
            }
        }
        self.heap[idx] = node;
        nodes.m(node).heap_idx = idx as i32;
    }
}

/// vanilla Path (nodes copied out of the arena).
#[derive(Clone, Debug)]
pub struct Path {
    pub nodes: Vec<Node>,
    pub next: usize,
    pub target: BlockPos,
    pub dist_to_target: f32,
    pub reached: bool,
}

impl Path {
    pub fn new(nodes: Vec<Node>, target: BlockPos, reached: bool) -> Path {
        let dist = nodes.last().map(|n| n.distance_manhattan_xyz(target.x, target.y, target.z)).unwrap_or(f32::MAX);
        Path { nodes, next: 0, target, dist_to_target: dist, reached }
    }
    pub fn is_done(&self) -> bool {
        self.next >= self.nodes.len()
    }
    pub fn advance(&mut self) {
        self.next += 1;
    }
    pub fn not_started(&self) -> bool {
        self.next == 0
    }
    pub fn end_node(&self) -> Option<&Node> {
        self.nodes.last()
    }
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
    pub fn next_node(&self) -> &Node {
        &self.nodes[self.next]
    }
    pub fn next_node_pos(&self) -> BlockPos {
        self.nodes[self.next].pos()
    }
    pub fn node_pos(&self, i: usize) -> BlockPos {
        self.nodes[i].pos()
    }
    /// vanilla getEntityPosAtNode
    pub fn entity_pos_at(&self, width: f32, i: usize) -> Vec3 {
        let n = &self.nodes[i];
        let off = ((width + 1.0) as i32) as f64 * 0.5;
        Vec3::new(n.x as f64 + off, n.y as f64, n.z as f64 + off)
    }
    pub fn next_entity_pos(&self, width: f32) -> Vec3 {
        self.entity_pos_at(width, self.next)
    }
    /// vanilla sameAs (node positions equal)
    pub fn same_as(&self, o: Option<&Path>) -> bool {
        o.is_some_and(|o| {
            o.nodes.len() == self.nodes.len() && o.nodes.iter().zip(&self.nodes).all(|(a, b)| a.x == b.x && a.y == b.y && a.z == b.z)
        })
    }
    pub fn can_reach(&self) -> bool {
        self.reached
    }
}

/// What the evaluator needs to know about the pathing mob (vanilla reads it off the Mob).
#[derive(Clone, Debug)]
pub struct MobInfo {
    pub pos: Vec3,
    pub bb: crate::physics::Aabb,
    pub width: f32,
    pub height: f32,
    pub on_ground: bool,
    pub max_up_step: f32,
    pub max_fall_distance: i32,
    pub malus: Malus,
    pub in_floatable_fluid: bool,
    pub can_open_doors: bool,
    pub can_pass_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
    pub min_y: i32,
    pub border: crate::physics::collide::BorderBox,
}

impl MobInfo {
    pub fn block_pos(&self) -> BlockPos {
        BlockPos::new(crate::physics::floor(self.pos.x), crate::physics::floor(self.pos.y), crate::physics::floor(self.pos.z))
    }
}

/// vanilla PathFinder.findPath (single evaluator: walk).
pub fn find_path(
    view: &dyn crate::physics::collide::BlockView,
    mob: &MobInfo,
    targets: &[BlockPos],
    max_path_length: f32,
    reach_range: i32,
    max_visited_nodes: i32,
    multiplier: f32,
) -> Option<Path> {
    let mut ev = walk::WalkNodeEvaluator::new(view, mob);
    let start = ev.get_start()?;
    // vanilla: Map<Target, BlockPos> (targets deduplicated by node identity)
    let mut tos: Vec<(u32, BlockPos, f32, Option<u32>, bool)> = Vec::new();
    for t in targets {
        let n = ev.target_node(t.x as f64, t.y as f64, t.z as f64);
        if !tos.iter().any(|x| x.0 == n) {
            tos.push((n, *t, f32::MAX, None, false));
        }
    }
    if tos.is_empty() {
        return None;
    }
    let mut heap = BinaryHeap::default();
    // vanilla getBestH(from, targets)
    let best_h = |ev: &mut walk::WalkNodeEvaluator, tos: &mut Vec<(u32, BlockPos, f32, Option<u32>, bool)>, from: u32| -> f32 {
        let mut best = f32::MAX;
        for t in tos.iter_mut() {
            let (tx, ty, tz) = {
                let tn = ev.nodes.n(t.0);
                (tn.x, tn.y, tn.z)
            };
            let h = ev.nodes.n(from).distance_to_xyz(tx, ty, tz);
            if h < t.2 {
                t.2 = h;
                t.3 = Some(from);
            }
            best = best.min(h);
        }
        best
    };
    {
        let h = best_h(&mut ev, &mut tos, start);
        let s = ev.nodes.m(start);
        s.g = 0.0;
        s.h = h;
        s.f = h;
    }
    heap.insert(&mut ev.nodes, start);
    let mut count = 0i32;
    let adjusted = (max_visited_nodes as f32 * multiplier) as i32;
    let mut reached_any = false;
    let mut neighbors: Vec<u32> = Vec::with_capacity(32);
    while !heap.is_empty() {
        count += 1;
        if count >= adjusted {
            break;
        }
        let current = heap.pop(&mut ev.nodes);
        ev.nodes.m(current).closed = true;
        for t in tos.iter_mut() {
            let (tx, ty, tz) = {
                let tn = ev.nodes.n(t.0);
                (tn.x, tn.y, tn.z)
            };
            if ev.nodes.n(current).distance_manhattan_xyz(tx, ty, tz) <= reach_range as f32 {
                t.4 = true;
                reached_any = true;
            }
        }
        if reached_any {
            break;
        }
        let (sx, sy, sz) = {
            let s = ev.nodes.n(start);
            (s.x, s.y, s.z)
        };
        if ev.nodes.n(current).distance_to_xyz(sx, sy, sz) < max_path_length {
            neighbors.clear();
            ev.get_neighbors(&mut neighbors, current);
            for &nb in neighbors.iter() {
                let distance = {
                    let c = ev.nodes.n(current);
                    let n = ev.nodes.n(nb);
                    c.distance_to(n)
                };
                let (cw, cg) = {
                    let c = ev.nodes.n(current);
                    (c.walked_distance, c.g)
                };
                let n = ev.nodes.m(nb);
                n.walked_distance = cw + distance;
                let tentative = cg + distance + n.cost_malus;
                if n.walked_distance < max_path_length && (!n.in_open_set() || tentative < n.g) {
                    n.came_from = Some(current);
                    n.g = tentative;
                    let h = best_h(&mut ev, &mut tos, nb) * 1.5;
                    let n = ev.nodes.m(nb);
                    n.h = h;
                    if n.in_open_set() {
                        let c = n.g + n.h;
                        heap.change_cost(&mut ev.nodes, nb, c);
                    } else {
                        n.f = n.g + n.h;
                        heap.insert(&mut ev.nodes, nb);
                    }
                }
            }
        }
    }
    let reconstruct = |ev: &walk::WalkNodeEvaluator, best: u32, target: BlockPos, reached: bool| -> Path {
        let mut list = Vec::new();
        let mut cur = Some(best);
        let mut guard = 0;
        while let Some(i) = cur {
            list.push(ev.nodes.n(i).clone());
            cur = ev.nodes.n(i).came_from;
            guard += 1;
            if guard > 100_000 {
                break;
            }
        }
        list.reverse();
        Path::new(list, target, reached)
    };
    if reached_any {
        tos.iter().filter(|t| t.4).filter_map(|t| t.3.map(|b| reconstruct(&ev, b, t.1, true))).min_by_key(|p| p.node_count())
    } else {
        tos.iter()
            .filter_map(|t| t.3.map(|b| reconstruct(&ev, b, t.1, false)))
            .min_by(|a, b| a.dist_to_target.total_cmp(&b.dist_to_target).then(a.node_count().cmp(&b.node_count())))
    }
}
