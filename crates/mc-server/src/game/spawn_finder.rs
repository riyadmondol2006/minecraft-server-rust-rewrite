//! vanilla `PlayerSpawnFinder`: where a new player (no saved position) and a player respawning
//! without a bed/anchor appear — a random safe column within `respawn_radius` (default 10) of the
//! world spawn, not the spawn block itself (QA-3, docs/qa-findings.md).
//!
//! Difference (documented): vanilla loads each candidate's chunk with a `SPAWN_SEARCH` ticket
//! and continues asynchronously; mcrs evaluates candidates synchronously and skips candidates in
//! chunks that are not loaded (the search then falls back to vanilla's final candidate, the
//! spawn suggestion with `fixupSpawnHeight`, exactly like vanilla when every candidate fails).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};
use mc_world::{ChunkPos, HeightmapType};

use super::level::Level;
use crate::physics::Aabb;

/// vanilla `PlayerSpawnFinder.ABSOLUTE_MAX_ATTEMPTS`
const MAX_CANDIDATES: i64 = 1024;

/// vanilla `PlayerSpawnFinder.getCoprime`
fn coprime(n: i32) -> i32 {
    if n <= 16 { n - 1 } else { 17 }
}

/// vanilla `ChunkAccess.getHeight(type, x, z)` (= first free y − 1); `None` if not loaded / no
/// such heightmap.
fn height(l: &Level, t: HeightmapType, x: i32, z: i32) -> Option<i32> {
    let c = l.chunks.get(&ChunkPos::new(x >> 4, z >> 4))?;
    let h = c.data.chunk.heightmap(t)?;
    Some(l.dim.min_y + h.get_relative((x & 15) as usize, (z & 15) as usize) as i32 - 1)
}

fn top_face_full(state: BlockState, pos: BlockPos) -> bool {
    let shape = crate::block::collision_shape(state, pos, &crate::physics::collide::CollisionContext::default());
    crate::block::shapes::is_face_full(&shape, Direction::Up)
}

/// vanilla `PlayerSpawnFinder.getLevelRespawnPos`.
fn level_respawn_pos(l: &Level, x: i32, z: i32) -> Option<BlockPos> {
    if l.dim.has_ceiling {
        // vanilla: generator.getSpawnHeight (cave worlds); respawning there needs a bed/anchor
        return None;
    }
    let top = height(l, HeightmapType::MotionBlocking, x, z)?;
    if top < l.dim.min_y {
        return None;
    }
    let surface = height(l, HeightmapType::WorldSurface, x, z)?;
    let floor = height(l, HeightmapType::OceanFloor, x, z)?;
    if surface <= top && surface > floor {
        return None;
    }
    for y in (l.dim.min_y..=top + 1).rev() {
        let state = l.get_block(x, y, z)?;
        if !state.fluid().is_empty() {
            return None;
        }
        let pos = BlockPos::new(x, y, z);
        if top_face_full(state, pos) {
            return Some(BlockPos::new(x, y + 1, z));
        }
    }
    None
}

/// vanilla `noCollisionNoLiquid`: the player's box at the bottom centre of `pos` touches no
/// collision shape and no fluid. Unloaded blocks count as blocked.
fn no_collision_no_liquid(l: &Level, pos: BlockPos) -> bool {
    let b = Aabb::for_entity(Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5), 0.6, 1.8);
    let (x0, x1) = ((b.min[0]).floor() as i32, (b.max[0]).floor() as i32);
    let (y0, y1) = ((b.min[1]).floor() as i32 - 1, (b.max[1]).floor() as i32);
    let (z0, z1) = ((b.min[2]).floor() as i32, (b.max[2]).floor() as i32);
    for x in x0..=x1 {
        for z in z0..=z1 {
            for y in y0..=y1 {
                let Some(state) = l.get_block(x, y, z) else { return false };
                let p = BlockPos::new(x, y, z);
                if y >= pos.y && !state.fluid().is_empty() {
                    return false;
                }
                if crate::block::collision_shape(state, p, &crate::physics::collide::CollisionContext::default()).intersects(&b) {
                    return false;
                }
            }
        }
    }
    true
}

/// vanilla `PlayerSpawnFinder.fixupSpawnHeight`.
fn fixup_spawn_height(l: &Level, spawn: BlockPos) -> Vec3 {
    let max_y = l.dim.min_y + l.dim.height as i32;
    let mut p = spawn;
    while !no_collision_no_liquid(l, p) && p.y < max_y {
        p.y += 1;
    }
    p.y -= 1;
    while no_collision_no_liquid(l, p) && p.y > l.dim.min_y {
        p.y -= 1;
    }
    p.y += 1;
    Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5)
}

/// vanilla `PlayerSpawnFinder.findSpawn` for a non-adventure world: `radius` is the
/// `respawn_radius` game rule (clamped to the border distance like vanilla), `offset_seed`
/// replaces vanilla's thread-local `nextInt(candidateCount)`.
pub fn find_spawn(l: &Level, spawn: BlockPos, radius: i32, adventure: bool, offset_seed: u64) -> Vec3 {
    if adventure {
        return fixup_spawn_height(l, spawn);
    }
    let mut radius = radius.max(0);
    let b = &l.border;
    let to_border = ((spawn.x as f64 - b.min_x).min(b.max_x - spawn.x as f64).min(spawn.z as f64 - b.min_z).min(b.max_z - spawn.z as f64))
        .floor() as i32;
    if to_border < radius {
        radius = to_border;
    }
    if to_border <= 1 {
        radius = 1;
    }
    let side = radius as i64 * 2 + 1;
    let count = (side * side).min(MAX_CANDIDATES) as i32;
    let cop = coprime(count);
    let offset = (offset_seed % count.max(1) as u64) as i32;
    for i in 0..count {
        let value = ((offset as i64 + cop as i64 * i as i64) % count as i64) as i32;
        let dx = value % (radius * 2 + 1);
        let dz = value / (radius * 2 + 1);
        let (x, z) = (spawn.x + dx - radius, spawn.z + dz - radius);
        if let Some(p) = level_respawn_pos(l, x, z)
            && no_collision_no_liquid(l, p)
        {
            return Vec3::new(p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5);
        }
    }
    if l.is_loaded(ChunkPos::new(spawn.x >> 4, spawn.z >> 4)) {
        fixup_spawn_height(l, spawn)
    } else {
        Vec3::new(spawn.x as f64 + 0.5, spawn.y as f64, spawn.z as f64 + 0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::coprime;

    #[test]
    fn candidate_order_visits_every_cell_once() {
        // vanilla: value = (offset + coprime * i) % count covers 0..count exactly once
        for radius in [0i32, 1, 2, 10] {
            let side = radius * 2 + 1;
            let count = (side * side).min(1024);
            let c = coprime(count);
            for offset in [0, 7, count - 1] {
                let mut seen = vec![false; count as usize];
                for i in 0..count {
                    let v = ((offset as i64 + c as i64 * i as i64) % count as i64) as usize;
                    assert!(!seen[v], "radius {radius} offset {offset}: {v} twice");
                    seen[v] = true;
                }
            }
        }
    }
}
