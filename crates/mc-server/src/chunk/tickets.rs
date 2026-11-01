//! Chunk tickets and levels (vanilla `DistanceManager` / `TicketStorage` / `ChunkTracker`).
//!
//! A ticket covers a rectangle of chunks at one level; the level of any chunk is
//! `min over tickets (ticket level + Chebyshev distance to the rectangle)` — the same value
//! vanilla's level propagation gives for a rectangle of equal tickets. Chunks with a level above
//! [`super::level::MAX`] are not needed.

use std::collections::HashMap;

use mc_world::ChunkPos;

use super::{Key, level};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Player(i32),
    Pregen(u32),
    /// `Level::force_area` (tests, tools).
    Forced(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub owner: Owner,
    /// Decoration-key sequence (see `chunk` module docs).
    pub seq: u64,
    pub band: i32,
    pub level: u8,
    pub x0: i32,
    pub z0: i32,
    pub x1: i32,
    pub z1: i32,
}

impl Ticket {
    /// Chebyshev distance from `p` to the rectangle (0 inside).
    #[inline]
    pub fn distance(&self, p: ChunkPos) -> i32 {
        let dx = (self.x0 - p.x).max(p.x - self.x1).max(0);
        let dz = (self.z0 - p.z).max(p.z - self.z1).max(0);
        dx.max(dz)
    }
    #[inline]
    pub fn level_at(&self, p: ChunkPos) -> u32 {
        self.level as u32 + self.distance(p) as u32
    }
}

#[derive(Default)]
pub struct TicketSet {
    list: Vec<Ticket>,
    levels: HashMap<ChunkPos, u8>,
    next_seq: u64,
    /// Bumped whenever the levels change.
    pub generation: u64,
}

impl TicketSet {
    /// A fresh decoration-key sequence number.
    pub fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    pub fn tickets(&self) -> &[Ticket] {
        &self.list
    }

    /// Replace the tickets; levels are recomputed only if something changed.
    pub fn set(&mut self, mut list: Vec<Ticket>) -> bool {
        list.sort_by_key(|t| (t.seq, t.band, t.x0, t.z0));
        if list == self.list {
            return false;
        }
        self.list = list;
        self.recompute();
        true
    }

    fn recompute(&mut self) {
        self.levels.clear();
        for t in &self.list {
            if t.level > level::MAX {
                continue;
            }
            let r = (level::MAX - t.level) as i32;
            for x in t.x0 - r..=t.x1 + r {
                for z in t.z0 - r..=t.z1 + r {
                    let p = ChunkPos::new(x, z);
                    let l = t.level_at(p).min(255) as u8;
                    self.levels.entry(p).and_modify(|v| *v = (*v).min(l)).or_insert(l);
                }
            }
        }
        self.generation += 1;
    }

    /// The chunk's level, `None` if no ticket reaches it.
    #[inline]
    pub fn level(&self, p: ChunkPos) -> Option<u8> {
        self.levels.get(&p).copied()
    }

    pub fn levels(&self) -> &HashMap<ChunkPos, u8> {
        &self.levels
    }

    /// Decoration key of `p`: the oldest ticket (by sequence) that needs `p` decorated.
    pub fn key_for(&self, p: ChunkPos) -> Option<Key> {
        self.list
            .iter()
            .filter(|t| t.level_at(p) <= level::FEATURES as u32)
            .map(|t| (t.seq, t.band))
            .min()
            .map(|(s, b)| (s, b, p.z, p.x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(level: u8, x0: i32, z0: i32, x1: i32, z1: i32, seq: u64) -> Ticket {
        Ticket { owner: Owner::Forced(0), seq, band: 0, level, x0, z0, x1, z1 }
    }

    #[test]
    fn levels_propagate_like_vanilla() {
        let mut s = TicketSet::default();
        // a player at 0,0 with view distance 2
        s.set(vec![t(level::PLAYER, -2, -2, 2, 2, 1)]);
        assert_eq!(s.level(ChunkPos::new(0, 0)), Some(31));
        assert_eq!(s.level(ChunkPos::new(2, -2)), Some(31));
        assert_eq!(s.level(ChunkPos::new(3, 0)), Some(32), "view + 1 is still ticking (sent)");
        assert_eq!(s.level(ChunkPos::new(4, 4)), Some(33), "view + 2 full");
        assert_eq!(s.level(ChunkPos::new(-15, 0)), Some(44));
        assert_eq!(s.level(ChunkPos::new(-16, 0)), None);
        // a second ticket lowers levels where it is closer
        s.set(vec![t(level::PLAYER, -2, -2, 2, 2, 1), t(level::FULL, 10, 0, 10, 0, 2)]);
        assert_eq!(s.level(ChunkPos::new(10, 0)), Some(33));
        assert_eq!(s.level(ChunkPos::new(9, 0)), Some(34));
        assert_eq!(s.key_for(ChunkPos::new(12, 0)), Some((2, 0, 0, 12)));
        assert_eq!(s.key_for(ChunkPos::new(13, 0)), None);
        assert_eq!(s.key_for(ChunkPos::new(6, 0)).map(|k| k.0), Some(1), "oldest ticket wins");
        assert!(!s.set(vec![t(level::FULL, 10, 0, 10, 0, 2), t(level::PLAYER, -2, -2, 2, 2, 1)]), "order-insensitive");
    }
}
