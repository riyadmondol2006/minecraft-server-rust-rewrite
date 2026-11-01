//! vanilla `SignalGetter` (26.3): redstone signal queries over block behaviours.
//!
//! OWNERSHIP: agent B (redstone). Signal *sources* implement `BlockBehaviour::own_signal` /
//! `signal` / `direct_signal`; consumers (doors, lamps, pistons, ...) call these helpers.

use mc_protocol::types::{BlockPos, Direction};

use super::behaviour;
use crate::game::ctx::Ctx;

impl Ctx<'_> {
    /// vanilla getDirectSignal(pos, direction)
    pub fn direct_signal(&self, pos: BlockPos, dir: Direction) -> i32 {
        let s = self.block_state(pos);
        behaviour(s.block()).direct_signal(s, self, pos, dir)
    }

    /// vanilla getDirectSignalTo (down, up, north, south, west, east; stops at 15)
    pub fn direct_signal_to(&self, pos: BlockPos) -> i32 {
        let mut r = 0;
        for d in [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East] {
            r = r.max(self.direct_signal(pos.relative(d), d));
            if r >= 15 {
                return r;
            }
        }
        r
    }

    /// vanilla getSignal(pos, direction): conductors also pass on the strongest direct signal.
    pub fn signal(&self, pos: BlockPos, dir: Direction) -> i32 {
        let s = self.block_state(pos);
        let signal = behaviour(s.block()).signal(s, self, pos, dir);
        if s.physical().redstone_conductor { signal.max(self.direct_signal_to(pos)) } else { signal }
    }

    /// vanilla hasSignal
    pub fn has_signal(&self, pos: BlockPos, dir: Direction) -> bool {
        self.signal(pos, dir) > 0
    }

    /// vanilla hasNeighborSignal (down, up, north, south, west, east)
    pub fn has_neighbor_signal(&self, pos: BlockPos) -> bool {
        [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East]
            .into_iter()
            .any(|d| self.signal(pos.relative(d), d) > 0)
    }

    /// vanilla getBestNeighborSignal (Direction.values() order)
    pub fn best_neighbor_signal(&self, pos: BlockPos) -> i32 {
        let mut best = 0;
        for d in Direction::ALL {
            let s = self.signal(pos.relative(d), d);
            if s >= 15 {
                return 15;
            }
            best = best.max(s);
        }
        best
    }
}
