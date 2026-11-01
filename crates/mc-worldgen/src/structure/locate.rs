//! vanilla: `ChunkGenerator.findNearestMapStructure` (`/locate structure`, explorer maps, eyes
//! of ender) with `createReference = false`. Candidate chunks are checked with real starts from
//! the [`StructureManager`] (vanilla first asks `StructureCheck`, whose answers agree with the
//! starts for new chunks).

use mc_world::ChunkPos;

use super::data::{PlacementDef, PlacementKind};
use super::geom::BlockPos;
use super::integration::StructureManager;
use super::placement::{locate_pos, potential_structure_chunk};

/// vanilla: `getStructureGeneratingAt` (first wanted structure with a valid start in `chunk`).
fn generating_at(m: &StructureManager, structures: &[usize], def: &PlacementDef, chunk: ChunkPos) -> Option<(BlockPos, usize)> {
    let starts = m.starts_at(chunk);
    for &s in structures {
        let found = starts.iter().any(|st| {
            let st = st.lock().unwrap_or_else(|e| e.into_inner());
            st.structure == s && st.is_valid()
        });
        if found {
            return Some((locate_pos(def, chunk), s));
        }
    }
    None
}

/// vanilla: `findNearestMapStructure(level, wanted, pos, maxSearchRadius, false)`; `wanted` are
/// structure registry indices. Returns the locate position and the structure found.
pub fn find_nearest_map_structure(
    m: &StructureManager,
    wanted: &[usize],
    pos: BlockPos,
    max_search_radius: i32,
) -> Option<(BlockPos, usize)> {
    let g = &m.g;
    if !g.generate_structures {
        return None;
    }
    // placement -> structures, in first-seen order (vanilla Object2ObjectArrayMap)
    let mut by_set: Vec<(usize, Vec<usize>)> = Vec::new();
    for &s in wanted {
        for &set in g.placements_for_structure.get(s).map_or(&[][..], |v| &v[..]) {
            match by_set.iter_mut().find(|(k, _)| *k == set) {
                Some((_, v)) => {
                    if !v.contains(&s) {
                        v.push(s)
                    }
                }
                None => by_set.push((set, vec![s])),
            }
        }
    }
    let mut nearest: Option<(BlockPos, usize)> = None;
    let mut dist = f64::MAX;
    let mut spread: Vec<(usize, &Vec<usize>)> = Vec::new();
    for (set, structures) in &by_set {
        let def = &g.reg.sets[*set].placement;
        match def {
            PlacementDef::Spreading(_, PlacementKind::ConcentricRings { .. }) => {
                let Some(positions) = g.ring_positions(*set) else { continue };
                let mut closest: Option<(BlockPos, usize)> = None;
                let mut closest_d = f64::MAX;
                for c in positions {
                    let p = BlockPos::new((c.x << 4) + 8, 32, (c.z << 4) + 8);
                    let d = p.dist_sqr(pos);
                    if (closest.is_none() || d < closest_d)
                        && let Some(found) = generating_at(m, structures, def, *c)
                    {
                        closest = Some(found);
                        closest_d = d;
                    }
                }
                if let Some(found) = closest {
                    let d = pos.dist_sqr(found.0);
                    if d < dist {
                        dist = d;
                        nearest = Some(found);
                    }
                }
            }
            PlacementDef::Spreading(_, PlacementKind::RandomSpread { .. }) => spread.push((*set, structures)),
            PlacementDef::DimensionOrigin => {}
        }
    }
    if spread.is_empty() {
        return nearest;
    }
    let (ox, oz) = (pos.x >> 4, pos.z >> 4);
    for radius in 0..=max_search_radius {
        let mut found_something = false;
        for (set, structures) in &spread {
            let def = &g.reg.sets[*set].placement;
            let PlacementDef::Spreading(sp, PlacementKind::RandomSpread { spacing, separation, spread }) = def else { continue };
            let mut hit = None;
            'ring: for x in -radius..=radius {
                let x_edge = x == -radius || x == radius;
                for z in -radius..=radius {
                    let z_edge = z == -radius || z == radius;
                    if !(x_edge || z_edge) {
                        continue;
                    }
                    let (sx, sz) = (ox.wrapping_add(spacing.wrapping_mul(x)), oz.wrapping_add(spacing.wrapping_mul(z)));
                    let target = potential_structure_chunk(g.seed, sp.salt, *spacing, *separation, *spread, sx, sz);
                    if let Some(found) = generating_at(m, structures, def, target) {
                        hit = Some(found);
                        break 'ring;
                    }
                }
            }
            if let Some(found) = hit {
                found_something = true;
                let d = pos.dist_sqr(found.0);
                if d < dist {
                    dist = d;
                    nearest = Some(found);
                }
            }
        }
        if found_something {
            return nearest;
        }
    }
    nearest
}
