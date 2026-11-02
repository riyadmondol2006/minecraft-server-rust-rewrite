//! vanilla: `FeatureSorter.buildFeaturesPerStep` — a global per-step feature order consistent
//! with every biome's list (topological sort by DFS over `(step, featureIndex)` nodes).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::{PlacedFeature, StepData};

type Node = (usize, u32); // (step, featureIndex): the vanilla comparator order

pub fn build_features_per_step<'a>(
    sources: &[u16],
    features_of: impl Fn(u16) -> &'a Vec<Vec<Arc<PlacedFeature>>>,
) -> Result<Vec<StepData>, String> {
    let mut feature_index: HashMap<u32, u32> = HashMap::new();
    let mut by_node: HashMap<Node, Arc<PlacedFeature>> = HashMap::new();
    let mut edges: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
    let mut max_step = 0usize;
    for &src in sources {
        let steps = features_of(src);
        max_step = max_step.max(steps.len());
        let mut list: Vec<Node> = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            for pf in step {
                let n = feature_index.len() as u32;
                let fi = *feature_index.entry(pf.uid).or_insert(n);
                let node = (i, fi);
                by_node.entry(node).or_insert_with(|| pf.clone());
                list.push(node);
            }
        }
        for i in 0..list.len() {
            let e = edges.entry(list[i]).or_default();
            if i + 1 < list.len() {
                e.insert(list[i + 1]);
            }
        }
    }
    let mut discovered: BTreeSet<Node> = BTreeSet::new();
    let mut visiting: BTreeSet<Node> = BTreeSet::new();
    let mut sorted: Vec<Node> = Vec::new();
    let keys: Vec<Node> = edges.keys().copied().collect();
    for k in keys {
        if !discovered.contains(&k) && dfs(&edges, &mut discovered, &mut visiting, &mut sorted, k) {
            return Err("Feature order cycle found".into());
        }
    }
    sorted.reverse();
    let mut out = Vec::with_capacity(max_step);
    for step in 0..max_step {
        let features: Vec<Arc<PlacedFeature>> = sorted.iter().filter(|n| n.0 == step).map(|n| by_node[n].clone()).collect();
        let mut index = HashMap::new();
        for (i, f) in features.iter().enumerate() {
            index.entry(f.uid).or_insert(i);
        }
        out.push(StepData { features, index });
    }
    Ok(out)
}

/// vanilla `Graph.depthFirstSearch` (post-order; `true` on a cycle).
fn dfs(
    edges: &BTreeMap<Node, BTreeSet<Node>>,
    discovered: &mut BTreeSet<Node>,
    visiting: &mut BTreeSet<Node>,
    out: &mut Vec<Node>,
    cur: Node,
) -> bool {
    if discovered.contains(&cur) {
        return false;
    }
    if visiting.contains(&cur) {
        return true;
    }
    visiting.insert(cur);
    if let Some(next) = edges.get(&cur) {
        for &n in next {
            if dfs(edges, discovered, visiting, out, n) {
                return true;
            }
        }
    }
    visiting.remove(&cur);
    discovered.insert(cur);
    out.push(cur);
    false
}
