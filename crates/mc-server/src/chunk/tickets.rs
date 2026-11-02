//! Chunk tickets and levels (vanilla `DistanceManager` / `TicketStorage` / `ChunkTracker`).
//!
//! A ticket covers a rectangle of chunks at one level; the level of any chunk is
//! `min over tickets (ticket level + Chebyshev distance to the rectangle)` — the same value
//! vanilla's level propagation gives for a rectangle of equal tickets. Chunks with a level above
//! [`super::level::MAX`] are not needed.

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
    /// Second decoration-key component: the Chebyshev ring around the centre for player
    /// tickets, `band` otherwise (see [`TicketSet::key_for`]).
    fn order_band(&self, p: ChunkPos) -> i32 {
        match self.owner {
            Owner::Player(_) => {
                let cx = ((self.x0 as i64 + self.x1 as i64) >> 1) as i32;
                let cz = ((self.z0 as i64 + self.z1 as i64) >> 1) as i32;
                p.x.abs_diff(cx).max(p.z.abs_diff(cz)).min(i32::MAX as u32) as i32
            }
            _ => self.band,
        }
    }
}

#[derive(Default)]
pub struct TicketSet {
    list: Vec<Ticket>,
    levels: super::PosMap<u8>,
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

    pub fn levels(&self) -> &super::PosMap<u8> {
        &self.levels
    }

    /// Processing priority of `p` for order-independent pipeline steps (loads, conversions,
    /// light, post-processing): Chebyshev distance to the nearest player, so a joining player's
    /// own chunks come first (vanilla prioritises by distance too). 0 without players, which
    /// keeps the z-then-x order of pre-generation and the oracle tests.
    pub fn player_distance(&self, p: ChunkPos) -> u32 {
        self.list.iter().filter(|t| matches!(t.owner, Owner::Player(_))).map(|t| t.order_band(p) as u32).min().unwrap_or(0)
    }

    /// Decoration key of `p`: the oldest ticket (by sequence) that needs `p` decorated.
    /// Player tickets order their chunks by ring around the player (then z, x), so the chunks
    /// a joining player stands in decorate first; a z-then-x order over the whole view made
    /// the centre wait for half the view (first chunk after 12 s at view distance 32).
    /// Pre-generation and forced tickets keep `band` (z-then-x, the worldgen oracle order).
    pub fn key_for(&self, p: ChunkPos) -> Option<Key> {
        self.list
            .iter()
            .filter(|t| t.level_at(p) <= level::FEATURES as u32)
            .map(|t| (t.seq, t.order_band(p)))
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

    #[test]
    fn player_keys_go_outward_from_the_player() {
        let mut s = TicketSet::default();
        let player =
            Ticket { owner: Owner::Player(7), seq: 1, band: 0, level: level::PLAYER, x0: 5 - 32, z0: -9 - 32, x1: 5 + 32, z1: -9 + 32 };
        s.set(vec![player]);
        let key = |x, z| s.key_for(ChunkPos::new(x, z)).unwrap();
        assert_eq!(key(5, -9), (1, 0, -9, 5), "the player's own chunk decorates first");
        assert!(key(6, -8) < key(5, -41), "ring 1 before the far edge of the view");
        assert!(key(4, -10) < key(6, -8), "within a ring: z then x");
        assert_eq!(key(5 + 35, -9).1, 35, "the features ring beyond the view");
        // pre-generation keeps z-then-x
        let mut s = TicketSet::default();
        s.set(vec![t(level::FULL, -4, -4, 4, 4, 1)]);
        assert!(s.key_for(ChunkPos::new(4, -4)).unwrap() < s.key_for(ChunkPos::new(0, 0)).unwrap());
    }
}
