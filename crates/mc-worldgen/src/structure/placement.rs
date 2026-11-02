//! vanilla: `StructurePlacement` implementations and `ChunkGeneratorStructureState`'s ring
//! positions (`RandomSpreadStructurePlacement`, `ConcentricRingsStructurePlacement`,
//! `DimensionOriginStructurePlacement`).

use std::collections::HashMap;

use mc_world::ChunkPos;

use super::StructureGenerator;
use super::data::{PlacementDef, PlacementKind};
use super::geom::BlockPos;
use super::rand::WorldgenRandom;
use crate::random::{LegacyRandom, RandomSource};

/// vanilla: `RandomSpreadStructurePlacement.getPotentialStructureChunk`.
pub fn potential_structure_chunk(
    seed: i64,
    salt: i32,
    spacing: i32,
    separation: i32,
    spread: super::data::SpreadType,
    x: i32,
    z: i32,
) -> ChunkPos {
    let gx = crate::mth::floor_div(x, spacing);
    let gz = crate::mth::floor_div(z, spacing);
    let mut r = WorldgenRandom::legacy(0);
    r.set_large_feature_with_salt(seed, gx, gz, salt);
    let limit = spacing - separation;
    let sx = spread.evaluate(&mut r, limit);
    let sz = spread.evaluate(&mut r, limit);
    ChunkPos::new(gx.wrapping_mul(spacing).wrapping_add(sx), gz.wrapping_mul(spacing).wrapping_add(sz))
}

/// vanilla: `StructurePlacement.isStructureChunk` for structure set `set`.
pub fn is_structure_chunk(g: &StructureGenerator, set: usize, x: i32, z: i32) -> bool {
    match &g.reg.sets[set].placement {
        // vanilla `getDimensionOrigin` = `ChunkGenerator.getOrigin` (the `NoiseSpawnFinder` chunk
        // for noise settings with a `spawn_target`, `ChunkPos.ZERO` otherwise)
        PlacementDef::DimensionOrigin => {
            let o = g.noise.spawn_origin();
            x == o.x && z == o.z
        }
        PlacementDef::Spreading(sp, kind) => {
            let placement = match kind {
                PlacementKind::RandomSpread { spacing, separation, spread } => {
                    let c = potential_structure_chunk(g.seed, sp.salt, *spacing, *separation, *spread, x, z);
                    c.x == x && c.z == z
                }
                PlacementKind::ConcentricRings { .. } => g.ring_positions(set).is_some_and(|v| v.iter().any(|c| c.x == x && c.z == z)),
            };
            placement
                && apply_additional_chunk_restrictions(g, set, x, z)
                && match &sp.exclusion_zone {
                    None => true,
                    Some((other, count)) => {
                        let other = g.reg.set_by_name[other];
                        !has_structure_chunk_in_range(g, other, x, z, *count)
                    }
                }
        }
    }
}

/// vanilla: `StructurePlacement.applyAdditionalChunkRestrictions` (frequency reduction).
pub fn apply_additional_chunk_restrictions(g: &StructureGenerator, set: usize, x: i32, z: i32) -> bool {
    match &g.reg.sets[set].placement {
        PlacementDef::DimensionOrigin => true,
        PlacementDef::Spreading(sp, _) => {
            sp.frequency >= 1.0 || sp.frequency_reduction.should_generate(g.seed, sp.salt, x, z, sp.frequency)
        }
    }
}

/// vanilla: `ChunkGeneratorStructureState.hasStructureChunkInRange`.
pub fn has_structure_chunk_in_range(g: &StructureGenerator, set: usize, x: i32, z: i32, range: i32) -> bool {
    for tx in x - range..=x + range {
        for tz in z - range..=z + range {
            if is_structure_chunk(g, set, tx, tz) {
                return true;
            }
        }
    }
    false
}

/// vanilla: `StructurePlacement.getLocatePos`.
pub fn locate_pos(def: &PlacementDef, c: ChunkPos) -> BlockPos {
    let (ox, oy, oz) = def.locate_offset();
    BlockPos::new((c.x << 4) + ox, oy, (c.z << 4) + oz)
}

/// vanilla: `ChunkGeneratorStructureState.generatePositions` (ring sets only).
pub fn generate_all_ring_positions(g: &StructureGenerator) -> HashMap<usize, Vec<ChunkPos>> {
    let mut out = HashMap::new();
    for &set in &g.possible_sets {
        let def = &g.reg.sets[set];
        let any = def.structures.iter().any(|&(s, _)| !g.placements_for_structure[s].is_empty());
        if !any {
            continue;
        }
        if let PlacementDef::Spreading(_, PlacementKind::ConcentricRings { distance, spread, count, preferred_biomes }) = &def.placement {
            let core = g.core();
            let mut pref = vec![false; core.biomes.len()];
            for b in &preferred_biomes.0 {
                if let Some(i) = core.biomes.get(b) {
                    pref[i as usize] = true;
                }
            }
            out.insert(set, ring_positions(g, *distance, *spread, *count, &pref));
        }
    }
    out
}

/// vanilla: `ChunkGeneratorStructureState.generateRingPositions` (concentric rings seed =
/// level seed for normal worlds).
fn ring_positions(g: &StructureGenerator, distance: i32, mut spread: i32, count: i32, preferred: &[bool]) -> Vec<ChunkPos> {
    if count == 0 {
        return Vec::new();
    }
    let mut random = RandomSource::Legacy(LegacyRandom::new(g.seed));
    let mut angle = random.next_double() * std::f64::consts::PI * 2.0;
    let mut position_in_circle = 0;
    let mut circle = 0;
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let dist = (4 * distance + distance * circle * 6) as f64 + (random.next_double() - 0.5) * distance as f64 * 2.5;
        let initial_x = java_round(angle.cos() * dist) as i32;
        let initial_z = java_round(angle.sin() * dist) as i32;
        let mut search = random.fork();
        let found = super::climate::find_biome_horizontal(
            g.core(),
            (initial_x << 4) + 8,
            0,
            (initial_z << 4) + 8,
            112,
            |b| preferred.get(b as usize).copied().unwrap_or(false),
            &mut search,
        );
        out.push(match found {
            Some((x, _, z)) => ChunkPos::new(x >> 4, z >> 4),
            None => ChunkPos::new(initial_x, initial_z),
        });
        angle += std::f64::consts::PI * 2.0 / spread as f64;
        position_in_circle += 1;
        if position_in_circle == spread {
            circle += 1;
            position_in_circle = 0;
            spread = (spread + 2 * spread / (circle + 1)).min(count - i);
            angle += random.next_double() * std::f64::consts::PI * 2.0;
        }
    }
    out
}

/// `Math.round(double)` (JDK algorithm: ties round up, exact for all inputs).
pub fn java_round(a: f64) -> i64 {
    let bits = a.to_bits() as i64;
    let biased_exp = (bits & 0x7FF0_0000_0000_0000) >> 52;
    let shift = (53 - 2 + 1023) - biased_exp;
    if shift & -64 == 0 {
        let mut r = (bits & 0x000F_FFFF_FFFF_FFFF) | 0x0010_0000_0000_0000;
        if bits < 0 {
            r = -r;
        }
        ((r >> shift) + 1) >> 1
    } else {
        a as i64
    }
}
