//! World and player spawn search.
//!
//! * vanilla `NoiseSpawnFinder` / `NoiseBasedChunkGenerator.getOrigin`: the spawn chunk chosen by
//!   climate fitness against the noise settings' `spawn_target` ([`find_origin`]).
//! * vanilla `MinecraftServer.setInitialSpawn`: an 11x11 chunk spiral around that chunk, each
//!   chunk scanned with `PlayerSpawnFinder.getSpawnPosInChunk` ([`initial_spawn`]).
//! * vanilla `PlayerSpawnFinder.getLevelRespawnPos` ([`level_respawn_pos`]) and the per-player
//!   candidate order of `PlayerSpawnFinder.findSpawn` ([`PlayerSpawnCandidates`]).
//!
//! The chunk scans need FULL chunks (heightmaps after features); the caller provides them through
//! [`SpawnLevel`]. With [`crate::NoiseChunkGenerator::initial_spawn`] the crate generates them
//! itself (terrain, structures, features in mcrs's z-then-x decoration order).

use mc_data::BlockState;
use mc_world::ChunkPos;

use crate::climate::{quantize, Param};
use crate::density::{NodeId, Program, SamplerContext};
use crate::proto::Hm;

/// The compiled `spawn_target` of a noise generator: per target point, `(density function,
/// parameter)` pairs (vanilla `SpawnTargetPoint`).
#[derive(Clone, Debug, Default)]
pub struct SpawnTarget {
    pub points: Vec<Vec<(NodeId, Param)>>,
}

/// vanilla `NoiseSpawnFinder.MAX_RADIUS`.
const MAX_RADIUS: i64 = 2048;

/// vanilla `NoiseSpawnFinder.getSpawnPositionAndFitness`.
fn fitness(program: &Program, ctx: &mut SamplerContext, target: &SpawnTarget, x: i32, z: i32) -> i64 {
    let (qx, qz) = ((x >> 2) << 2, (z >> 2) << 2);
    let mut min = i64::MAX;
    for point in &target.points {
        let mut f = 0i64;
        for (node, p) in point {
            let v = quantize(program.sample_value(ctx, *node, qx, 0, qz));
            let d = p.distance(v);
            f = f.wrapping_add(d.wrapping_mul(d));
        }
        min = min.min(f);
    }
    // Mth.square(int) + Mth.square(int) in int arithmetic, then widened
    let dist = x.wrapping_mul(x).wrapping_add(z.wrapping_mul(z)) as i64;
    min.wrapping_mul(MAX_RADIUS * MAX_RADIUS).wrapping_add(dist)
}

/// vanilla `NoiseSpawnFinder.findSpawnPosition`: block `(x, z)` of the best fitness (y = 0).
pub fn find_spawn_position(program: &Program, target: &SpawnTarget) -> (i32, i32) {
    // vanilla: SamplerContext.builder().enableCaches()
    let mut ctx = SamplerContext::new_cached();
    let mut best: ((i32, i32), i64) = ((0, 0), fitness(program, &mut ctx, target, 0, 0));
    for (max_radius, inc) in [(2048.0f32, 512.0f32), (512.0, 32.0)] {
        let mut angle = 0.0f32;
        let mut radius = inc;
        let (ox, oz) = best.0;
        while radius <= max_radius {
            // (int) (Math.sin(angle) * (double) radius): Java double math, saturating cast
            let x = ox.wrapping_add(((angle as f64).sin() * radius as f64) as i32);
            let z = oz.wrapping_add(((angle as f64).cos() * radius as f64) as i32);
            let f = fitness(program, &mut ctx, target, x, z);
            if f < best.1 {
                best = ((x, z), f);
            }
            angle += inc / radius;
            if angle as f64 > std::f64::consts::TAU {
                angle = 0.0;
                radius += inc;
            }
        }
    }
    best.0
}

/// vanilla `NoiseBasedChunkGenerator.getOrigin`: the chunk containing the
/// [`find_spawn_position`] result, or `ChunkPos.ZERO` without spawn targets.
pub fn find_origin(program: &Program, target: Option<&SpawnTarget>) -> ChunkPos {
    match target {
        Some(t) if !t.points.is_empty() => {
            let (x, z) = find_spawn_position(program, t);
            ChunkPos::new(x >> 4, z >> 4)
        }
        _ => ChunkPos::new(0, 0),
    }
}

/// FULL-status world access for the spawn search (vanilla `ServerLevel` + `LevelChunk`).
pub trait SpawnLevel {
    fn min_y(&self) -> i32;
    /// `dimensionType().hasCeiling()`.
    fn has_ceiling(&self) -> bool;
    /// vanilla `ChunkGenerator.getSpawnHeight` (64 for noise generators).
    fn spawn_height(&self) -> i32;
    /// vanilla `LevelChunk.getHeight(type, x & 15, z & 15)`: the highest block matching the
    /// heightmap (`min_y - 1` for an empty column), loading/generating the chunk as needed.
    fn chunk_height(&mut self, hm: Hm, x: i32, z: i32) -> i32;
    fn block(&mut self, x: i32, y: i32, z: i32) -> BlockState;
}

/// vanilla `PlayerSpawnFinder.getLevelRespawnPos`: the standing position above the top full block
/// of the column, `None` when the column is liquid or unsuitable.
pub fn level_respawn_pos(level: &mut dyn SpawnLevel, x: i32, z: i32) -> Option<(i32, i32, i32)> {
    let min_y = level.min_y();
    let top = if level.has_ceiling() { level.spawn_height() } else { level.chunk_height(Hm::MotionBlocking, x, z) };
    if top < min_y {
        return None;
    }
    let surface = level.chunk_height(Hm::WorldSurface, x, z);
    if surface <= top && surface > level.chunk_height(Hm::OceanFloor, x, z) {
        return None;
    }
    let mut y = top + 1;
    while y >= min_y {
        let s = level.block(x, y, z);
        if !s.fluid().is_empty() {
            return None;
        }
        if crate::feature::blocks::collision_face_full(s, crate::feature::blocks::Dir::Up) {
            return Some((x, y + 1, z));
        }
        y -= 1;
    }
    None
}

/// vanilla `PlayerSpawnFinder.getSpawnPosInChunk` (x outer, z inner).
pub fn spawn_pos_in_chunk(level: &mut dyn SpawnLevel, chunk: ChunkPos) -> Option<(i32, i32, i32)> {
    for x in chunk.x * 16..=chunk.x * 16 + 15 {
        for z in chunk.z * 16..=chunk.z * 16 + 15 {
            if let Some(p) = level_respawn_pos(level, x, z) {
                return Some(p);
            }
        }
    }
    None
}

/// The chunk offsets of vanilla `setInitialSpawn`'s spiral (121 steps, offsets within ±5).
pub fn spawn_spiral() -> Vec<(i32, i32)> {
    let (mut x, mut z, mut dx, mut dz) = (0i32, 0i32, 0i32, -1i32);
    let mut out = Vec::with_capacity(121);
    for _ in 0..121 {
        if (-5..=5).contains(&x) && (-5..=5).contains(&z) {
            out.push((x, z));
        }
        if x == z || (x < 0 && x == -z) || (x > 0 && x == 1 - z) {
            let old = dx;
            dx = -dz;
            dz = old;
        }
        x += dx;
        z += dz;
    }
    out
}

/// vanilla `MinecraftServer.setInitialSpawn` (non-debug worlds): the world spawn block position.
/// `origin` = `getOrigin` ([`find_origin`]); `world_surface_at` answers
/// `level.getHeight(WORLD_SURFACE, x, z)` (first free y) for the fallback when the spawn height
/// is below the world (never for vanilla dimensions).
pub fn initial_spawn(origin: ChunkPos, level: &mut dyn SpawnLevel) -> (i32, i32, i32) {
    let (bx, bz) = (origin.x * 16, origin.z * 16);
    let mut height = level.spawn_height();
    if height < level.min_y() {
        height = level.chunk_height(Hm::WorldSurface, bx + 8, bz + 8) + 1;
    }
    let mut spawn = (bx + 8, height, bz + 8);
    for (ox, oz) in spawn_spiral() {
        if let Some(p) = spawn_pos_in_chunk(level, ChunkPos::new(origin.x + ox, origin.z + oz)) {
            spawn = p;
            break;
        }
    }
    spawn
}

/// vanilla `PlayerSpawnFinder` candidate order around the world spawn: `radius` from the
/// `respawn_radius` game rule (already clamped to the world border by the caller), `offset` =
/// `RandomSource.createThreadLocalInstance().nextInt(candidate_count)` (unseeded in vanilla).
/// Each candidate column is tested with [`level_respawn_pos`] plus the player collision check;
/// after the last candidate vanilla falls back to the spawn suggestion with `fixupSpawnHeight`.
#[derive(Clone, Copy, Debug)]
pub struct PlayerSpawnCandidates {
    pub center: (i32, i32),
    pub radius: i32,
    pub count: i32,
    pub coprime: i32,
    pub offset: i32,
}

impl PlayerSpawnCandidates {
    pub fn new(center: (i32, i32), radius: i32, offset_random: impl FnOnce(i32) -> i32) -> Self {
        let radius = radius.max(0);
        let side = radius as i64 * 2 + 1;
        let count = (side * side).min(1024) as i32;
        let coprime = if count <= 16 { count - 1 } else { 17 };
        let offset = offset_random(count);
        PlayerSpawnCandidates { center, radius, count, coprime, offset }
    }
    /// Candidate `index` (`0..count`) as a block column.
    pub fn candidate(&self, index: i32) -> (i32, i32) {
        let value = (self.offset + self.coprime * index) % self.count;
        let w = self.radius * 2 + 1;
        (self.center.0 + value % w - self.radius, self.center.1 + value / w - self.radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spiral_matches_vanilla_order() {
        let s = spawn_spiral();
        assert_eq!(s.len(), 121);
        // hand trace of vanilla's loop (dx, dz start at 0, -1; turn at the diagonals)
        assert_eq!(&s[..10], &[(0, 0), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (2, -1)]);
        let mut all = s.clone();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 121);
    }

    #[test]
    fn player_candidates_cover_the_square() {
        let c = PlayerSpawnCandidates::new((100, -50), 10, |n| n / 3);
        let mut seen: Vec<(i32, i32)> = (0..c.count).map(|i| c.candidate(i)).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 441);
        assert!(seen.iter().all(|&(x, z)| (90..=110).contains(&x) && (-60..=-40).contains(&z)));
    }
}
