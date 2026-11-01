//! Tile-parallel initial lighting.
//!
//! Light from a chunk's sources reaches at most 14 blocks beyond the chunk (every step costs
//! at least 1 level; vertical copies through empty sections stay in the same column), and the
//! propagation reads at most one block further. So lighting a set of chunks only touches their
//! columns plus a one-chunk margin. Chunks are grouped into `TILE`×`TILE` tiles; tiles of the
//! same colour `(tx & 1, tz & 1)` have disjoint footprints (tile + margin) and run on worker
//! threads, each with a sub-engine that temporarily owns the footprint's columns. The four
//! colours run one after another.
//!
//! Fresh lighting only raises levels, and the queue algorithm converges to the unique
//! maximal fixed point, so the result — values and which layers get materialized — is
//! identical to [`LevelLight::light_chunks`] (verified by the tests against vanilla).

use std::collections::BTreeMap;

use mc_world::ChunkPos;
use rayon::prelude::*;

use crate::engine::{LevelLight, LightChunkGetter};

const TILE: i32 = 4;

impl LevelLight {
    /// Parallel [`LevelLight::light_chunks`] on the current rayon pool. Same preconditions
    /// (every chunk's 8 neighbours have passed `initialize_light`); pending updates are run
    /// first, sequentially.
    pub fn light_chunks_parallel<G: LightChunkGetter + Sync + ?Sized>(&mut self, chunks: &[(ChunkPos, bool)], getter: &G) -> usize {
        let mut count = self.run_updates(getter);
        let todo: Vec<ChunkPos> = chunks.iter().filter(|(_, lighted)| !lighted).map(|(p, _)| *p).collect();
        if todo.len() <= (TILE * TILE) as usize || rayon::current_num_threads() < 2 {
            for p in todo {
                self.propagate_light_sources(p, getter);
            }
            return count + self.run_updates(getter);
        }
        let mut tiles: BTreeMap<(i32, i32), Vec<ChunkPos>> = BTreeMap::new();
        for p in todo {
            tiles.entry((p.x.div_euclid(TILE), p.z.div_euclid(TILE))).or_default().push(p);
        }
        for colour in 0..4 {
            let mut subs: Vec<(LevelLight, Vec<ChunkPos>)> = Vec::new();
            for (&(tx, tz), positions) in tiles.iter().filter(|((tx, tz), _)| (tx & 1) | ((tz & 1) << 1) == colour) {
                let mut sub = self.empty_like();
                for cx in tx * TILE - 1..=tx * TILE + TILE {
                    for cz in tz * TILE - 1..=tz * TILE + TILE {
                        if let Some(c) = self.take_column(cx, cz) {
                            sub.put_column(cx, cz, c);
                        }
                    }
                }
                subs.push((sub, positions.clone()));
            }
            count += subs
                .par_iter_mut()
                .map(|(sub, positions)| {
                    for p in positions.iter() {
                        sub.propagate_light_sources(*p, getter);
                    }
                    sub.run_updates(getter)
                })
                .sum::<usize>();
            for (mut sub, _) in subs {
                self.absorb_columns(&mut sub);
                self.absorb_globals(&mut sub);
            }
        }
        count
    }
}
