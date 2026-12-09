//! vanilla: `Climate` — quantized parameters, target points and the `RTree` biome index.
//!
//! The R-tree search is seeded with the previous result *of the same thread* (vanilla keeps a
//! `ThreadLocal` per tree), which decides ties. We reproduce that exactly; callers that need
//! vanilla tie-breaking must evaluate searches in the same order on one thread.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

/// vanilla: `Climate.quantizeCoord` (float math, truncating cast).
#[inline(always)]
pub fn quantize(v: f32) -> i64 {
    (v * 10000.0f32) as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Param {
    pub min: i64,
    pub max: i64,
}

impl Param {
    pub fn point(v: f32) -> Param {
        Param::span(v, v)
    }
    /// vanilla: `Parameter.span(float, float)` (callers guarantee min <= max).
    pub fn span(min: f32, max: f32) -> Param {
        debug_assert!(min <= max);
        Param { min: quantize(min), max: quantize(max) }
    }
    /// vanilla: `Parameter.span(Parameter, Parameter)`.
    pub fn span_p(a: Param, b: Param) -> Param {
        debug_assert!(a.min <= b.max);
        Param { min: a.min, max: b.max }
    }
    #[inline(always)]
    pub fn distance(&self, target: i64) -> i64 {
        let above = target - self.max;
        let below = self.min - target;
        if above > 0 { above } else { below.max(0) }
    }
    fn span_with(&self, other: Option<Param>) -> Param {
        match other {
            None => *self,
            Some(o) => Param { min: self.min.min(o.min), max: self.max.max(o.max) },
        }
    }
}

/// vanilla: `Climate.ParameterPoint`.
#[derive(Clone, Copy, Debug)]
pub struct ParamPoint {
    pub temperature: Param,
    pub humidity: Param,
    pub continentalness: Param,
    pub erosion: Param,
    pub depth: Param,
    pub weirdness: Param,
    pub offset: i64,
}

impl ParamPoint {
    pub fn new(t: Param, h: Param, c: Param, e: Param, d: Param, w: Param, offset: f32) -> Self {
        ParamPoint { temperature: t, humidity: h, continentalness: c, erosion: e, depth: d, weirdness: w, offset: quantize(offset) }
    }
    fn space(&self) -> [Param; 7] {
        [
            self.temperature,
            self.humidity,
            self.continentalness,
            self.erosion,
            self.depth,
            self.weirdness,
            Param { min: self.offset, max: self.offset },
        ]
    }
}

/// vanilla: `Climate.TargetPoint` as its parameter array (last element 0).
pub type Target = [i64; 7];

/// vanilla: `Climate.target(...)`.
#[inline]
pub fn target(t: f32, h: f32, c: f32, e: f32, d: f32, w: f32) -> Target {
    [quantize(t), quantize(h), quantize(c), quantize(e), quantize(d), quantize(w), 0]
}

struct Node {
    space: [Param; 7],
    /// Leaf value, or `u32::MAX` for subtrees.
    value: u32,
    children: Vec<u32>,
}

/// vanilla: `Climate.ParameterList` + `Climate.RTree`.
pub struct ParameterList {
    nodes: Vec<Node>,
    root: u32,
    id: u64,
    pub entries: Vec<(ParamPoint, u16)>,
}

static TREE_IDS: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static LAST_RESULT: RefCell<Vec<(u64, u32)>> = const { RefCell::new(Vec::new()) };
}

impl ParameterList {
    pub fn new(entries: Vec<(ParamPoint, u16)>) -> Result<Self, String> {
        Self::with_children_per_node(entries, 19)
    }

    pub fn with_children_per_node(entries: Vec<(ParamPoint, u16)>, per: usize) -> Result<Self, String> {
        if entries.is_empty() {
            return Err("Need at least one value to build the search tree.".into());
        }
        let mut nodes = Vec::with_capacity(entries.len() * 2);
        let mut leaves = Vec::with_capacity(entries.len());
        for (p, v) in &entries {
            nodes.push(Node { space: p.space(), value: *v as u32, children: Vec::new() });
            leaves.push((nodes.len() - 1) as u32);
        }
        let mut list = ParameterList { nodes, root: 0, id: TREE_IDS.fetch_add(1, Ordering::Relaxed), entries };
        list.root = list.build(leaves, per);
        Ok(list)
    }

    fn center(p: Param) -> i64 {
        (p.min + p.max) / 2
    }

    fn new_subtree(&mut self, children: Vec<u32>) -> u32 {
        let mut bounds: [Option<Param>; 7] = [None; 7];
        for &c in &children {
            for (d, b) in bounds.iter_mut().enumerate() {
                *b = Some(self.nodes[c as usize].space[d].span_with(*b));
            }
        }
        let space = bounds.map(|b| b.expect("non-empty subtree"));
        self.nodes.push(Node { space, value: u32::MAX, children });
        (self.nodes.len() - 1) as u32
    }

    fn sort_by_dim(&self, children: &mut [u32], dim: usize, absolute: bool) {
        let key = |n: u32, d: usize| -> i64 {
            let c = Self::center(self.nodes[n as usize].space[d]);
            if absolute { c.abs() } else { c }
        };
        children.sort_by(|&a, &b| {
            for i in 0..7 {
                let d = (dim + i) % 7;
                let o = key(a, d).cmp(&key(b, d));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            std::cmp::Ordering::Equal
        });
    }

    fn build(&mut self, mut children: Vec<u32>, per: usize) -> u32 {
        if children.len() == 1 {
            return children[0];
        }
        if children.len() <= per {
            let mag = |s: &Self, n: u32| -> i64 { s.nodes[n as usize].space.iter().map(|p| Self::center(*p).abs()).sum() };
            children.sort_by_key(|&a| mag(self, a));
            return self.new_subtree(children);
        }
        let mut min_cost = i64::MAX;
        let mut min_dim = usize::MAX;
        let mut min_buckets: Vec<Vec<u32>> = Vec::new();
        for d in 0..7 {
            self.sort_by_dim(&mut children, d, false);
            let buckets = bucketize(&children, per);
            let mut total = 0i64;
            for b in &buckets {
                total += cost(&self.bounds_of(b));
            }
            if min_cost > total {
                min_cost = total;
                min_dim = d;
                min_buckets = buckets;
            }
        }
        // vanilla sorts the bucket SubTrees by their own parameter spaces.
        let mut bucket_nodes: Vec<(u32, Vec<u32>)> = Vec::with_capacity(min_buckets.len());
        for b in min_buckets {
            let n = self.new_subtree(b.clone());
            bucket_nodes.push((n, b));
        }
        let mut order: Vec<u32> = bucket_nodes.iter().map(|(n, _)| *n).collect();
        self.sort_by_dim(&mut order, min_dim, true);
        let mut built = Vec::with_capacity(order.len());
        for n in order {
            let kids = bucket_nodes.iter().find(|(m, _)| *m == n).map(|(_, k)| k.clone()).unwrap_or_default();
            built.push(self.build(kids, per));
        }
        self.new_subtree(built)
    }

    fn bounds_of(&self, children: &[u32]) -> [Param; 7] {
        let mut bounds: [Option<Param>; 7] = [None; 7];
        for &c in children {
            for (d, b) in bounds.iter_mut().enumerate() {
                *b = Some(self.nodes[c as usize].space[d].span_with(*b));
            }
        }
        bounds.map(|b| b.expect("non-empty"))
    }

    #[inline(always)]
    fn distance(&self, n: u32, t: &Target) -> i64 {
        let s = &self.nodes[n as usize].space;
        let mut d = 0i64;
        for i in 0..7 {
            let x = s[i].distance(t[i]);
            d = d.wrapping_add(x.wrapping_mul(x));
        }
        d
    }

    fn search_node(&self, node: u32, t: &Target, candidate: Option<u32>) -> Option<u32> {
        let n = &self.nodes[node as usize];
        if n.value != u32::MAX {
            return Some(node);
        }
        let mut min_distance = match candidate {
            None => i64::MAX,
            Some(c) => self.distance(c, t),
        };
        let mut closest = candidate;
        for &child in &n.children {
            let cd = self.distance(child, t);
            if min_distance > cd {
                let leaf = self.search_node(child, t, closest).expect("subtree search yields a leaf");
                let ld = if child == leaf { cd } else { self.distance(leaf, t) };
                if min_distance > ld {
                    min_distance = ld;
                    closest = Some(leaf);
                }
            }
        }
        closest
    }

    /// vanilla: `ParameterList.findValue` (R-tree search seeded with this thread's last result).
    pub fn find(&self, t: &Target) -> u16 {
        let last = LAST_RESULT.with(|l| l.borrow().iter().find(|(id, _)| *id == self.id).map(|(_, v)| *v));
        let leaf = self.search_node(self.root, t, last).expect("non-empty tree");
        LAST_RESULT.with(|l| {
            let mut l = l.borrow_mut();
            match l.iter_mut().find(|(id, _)| *id == self.id) {
                Some(e) => e.1 = leaf,
                None => {
                    if l.len() > 64 {
                        l.remove(0);
                    }
                    l.push((self.id, leaf));
                }
            }
        });
        self.nodes[leaf as usize].value as u16
    }

    /// vanilla `RTree.search` with an explicit seed instead of the thread's last result: returns the
    /// leaf (pass it as the next seed, like vanilla's `lastResult`) and its value.
    pub fn find_seeded(&self, t: &Target, seed: Option<u32>) -> (u32, u16) {
        let leaf = self.search_node(self.root, t, seed).expect("non-empty tree");
        (leaf, self.nodes[leaf as usize].value as u16)
    }

    /// The value of a leaf returned by `find_seeded` / `find_unique_leaf`.
    pub fn leaf_value(&self, leaf: u32) -> u16 {
        self.nodes[leaf as usize].value as u16
    }

    /// The nearest leaf when it is the only one at that distance (then any seed yields it), else
    /// `None` (vanilla's answer would depend on the seed).
    pub fn find_unique_leaf(&self, t: &Target) -> Option<u32> {
        let leaf = self.search_node(self.root, t, None)?;
        let d = self.distance(leaf, t);
        if self.other_leaf_at(self.root, t, d, leaf) { None } else { Some(leaf) }
    }

    /// Whether a leaf other than `leaf` lies at distance `d` (the minimum) below `node`.
    fn other_leaf_at(&self, node: u32, t: &Target, d: i64, leaf: u32) -> bool {
        let n = &self.nodes[node as usize];
        if n.value != u32::MAX {
            return node != leaf && self.distance(node, t) == d;
        }
        n.children.iter().any(|&c| self.distance(c, t) <= d && self.other_leaf_at(c, t, d, leaf))
    }

    /// Reset this thread's last-result seeds (vanilla starts a fresh thread with none).
    pub fn reset_thread_state() {
        LAST_RESULT.with(|l| l.borrow_mut().clear());
    }

    /// vanilla: `ParameterList.findValueBruteForce` (for tests).
    pub fn find_brute_force(&self, t: &Target) -> u16 {
        let fitness = |p: &ParamPoint| -> i64 {
            let s = p.space();
            let mut f = 0i64;
            for i in 0..6 {
                let d = s[i].distance(t[i]);
                f += d * d;
            }
            f + p.offset * p.offset
        };
        let mut best = &self.entries[0];
        let mut best_f = fitness(&best.0);
        for e in &self.entries[1..] {
            let f = fitness(&e.0);
            if f < best_f {
                best_f = f;
                best = e;
            }
        }
        best.1
    }
}

fn bucketize(nodes: &[u32], per: usize) -> Vec<Vec<u32>> {
    let expected = (per as f64).powf(((nodes.len() as f64 - 0.01).ln() / (per as f64).ln()).floor()) as usize;
    let mut buckets = Vec::new();
    let mut cur = Vec::new();
    for &n in nodes {
        cur.push(n);
        if cur.len() >= expected {
            buckets.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        buckets.push(cur);
    }
    buckets
}

fn cost(space: &[Param; 7]) -> i64 {
    space.iter().map(|p| (p.max - p.min).abs()).sum()
}
