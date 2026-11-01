//! Iteration order of `java.util.HashMap` / `HashSet` keyed by `BlockPos`, where vanilla
//! iterates such a collection and the order changes behaviour (wire neighbour updates, piston
//! `deleteAfterMove`).
//!
//! OWNERSHIP: agent B.
//!
//! Java `HashMap` (no treeification below 8 entries per bucket and 64 buckets): bucket index
//! `(h ^ h >>> 16) & (capacity - 1)` with `h = BlockPos.hashCode()`; nodes are appended to their
//! bucket; resizes keep the relative order inside the split buckets; removal unlinks without
//! reordering. Iteration walks buckets in index order. Hence the iteration order is: by bucket
//! index under the current capacity, then by insertion sequence. The capacity starts at 16 and
//! doubles whenever the size exceeds 0.75 × capacity; it never shrinks.

use mc_protocol::types::BlockPos;

/// vanilla `Vec3i.hashCode` (= `BlockPos.hashCode`)
#[inline]
pub fn block_pos_hash(p: BlockPos) -> i32 {
    p.y.wrapping_add(p.z.wrapping_mul(31)).wrapping_mul(31).wrapping_add(p.x)
}

/// `HashMap.hash(key)`
#[inline]
fn spread(h: i32) -> i32 {
    h ^ ((h as u32) >> 16) as i32
}

/// A `java.util.HashMap<BlockPos, V>` with Java's iteration order.
#[derive(Clone, Debug)]
pub struct JavaHashMap<V> {
    entries: Vec<(BlockPos, V, u64)>,
    capacity: usize,
    seq: u64,
}

impl<V: Clone> Default for JavaHashMap<V> {
    fn default() -> Self {
        JavaHashMap { entries: Vec::new(), capacity: 16, seq: 0 }
    }
}

impl<V: Clone> JavaHashMap<V> {
    pub fn new() -> Self {
        Self::default()
    }
    /// `put` (an existing key keeps its position)
    pub fn put(&mut self, k: BlockPos, v: V) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.0 == k) {
            e.1 = v;
            return;
        }
        self.entries.push((k, v, self.seq));
        self.seq += 1;
        while self.entries.len() > self.capacity * 3 / 4 {
            self.capacity *= 2;
        }
    }
    pub fn remove(&mut self, k: BlockPos) -> Option<V> {
        let i = self.entries.iter().position(|e| e.0 == k)?;
        Some(self.entries.remove(i).1)
    }
    pub fn contains(&self, k: BlockPos) -> bool {
        self.entries.iter().any(|e| e.0 == k)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Entries in Java iteration order.
    pub fn iter_ordered(&self) -> Vec<(BlockPos, V)> {
        let mask = (self.capacity - 1) as i32;
        let mut v: Vec<&(BlockPos, V, u64)> = self.entries.iter().collect();
        v.sort_by_key(|e| ((spread(block_pos_hash(e.0)) & mask) as u32, e.2));
        v.into_iter().map(|e| (e.0, e.1.clone())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Orders produced by the JDK (`java.util.HashMap`, OpenJDK 25) for the same operations:
    /// see `crates/mc-server/tools/JavaHashOrder.java`.
    #[test]
    fn matches_jdk_orders() {
        // put (0,64,0) and its six neighbours (the DefaultRedstoneWireEvaluator set)
        let p = BlockPos::new(0, 64, 0);
        let mut m = JavaHashMap::new();
        m.put(p, ());
        for d in mc_protocol::types::Direction::ALL {
            m.put(p.relative(d), ());
        }
        let got: Vec<(i32, i32, i32)> = m.iter_ordered().into_iter().map(|(k, _)| (k.x, k.y, k.z)).collect();
        assert_eq!(got, JDK_WIRE_ORDER.to_vec());
        // 14 positions in a line along x (forces a resize to 32), then two removals
        let mut m = JavaHashMap::new();
        for x in 0..14 {
            m.put(BlockPos::new(x, 70, -3), ());
        }
        m.remove(BlockPos::new(3, 70, -3));
        m.remove(BlockPos::new(9, 70, -3));
        let got: Vec<i32> = m.iter_ordered().into_iter().map(|(k, _)| k.x).collect();
        assert_eq!(got, JDK_LINE_ORDER.to_vec());
    }

    // JDK output of tools/JavaHashOrder.java (OpenJDK 25, the jar's BlockPos):
    //   wire: (0, 64, 0) (0, 63, 0) (0, 64, 1) (1, 64, 0) (0, 65, 0) (0, 64, -1) (-1, 64, 0)
    //   line: 8 7 6 5 4 2 1 0 13 12 11 10
    const JDK_WIRE_ORDER: [(i32, i32, i32); 7] = [(0, 64, 0), (0, 63, 0), (0, 64, 1), (1, 64, 0), (0, 65, 0), (0, 64, -1), (-1, 64, 0)];
    const JDK_LINE_ORDER: [i32; 12] = [8, 7, 6, 5, 4, 2, 1, 0, 13, 12, 11, 10];
}
