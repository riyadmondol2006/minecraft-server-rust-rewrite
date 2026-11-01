//! vanilla: `StructureStart`, `Structure.generate`, `ChunkGenerator.createStructures` /
//! `tryGenerateStructure` / `createReferences`.

use mc_world::ChunkPos;

use super::climate::ClimateCtx;
use super::geom::BoundingBox;
use super::piece::{StructurePiece, pieces_bounding_box};
use super::rand::WorldgenRandom;
use super::{GenCtx, GenerationStub, StructureGenerator, StructureKind, StubPieces};

/// vanilla: `StructureStart` (only valid starts are represented; vanilla's `INVALID_START` is
/// `None` at the API level).
#[derive(Clone, Debug)]
pub struct StructureStart {
    /// Index into [`super::StructureRegistry::structures`].
    pub structure: usize,
    pub chunk: ChunkPos,
    pub references: i32,
    pub pieces: Vec<StructurePiece>,
}

impl StructureStart {
    /// vanilla: `StructureStart.getBoundingBox` (`Structure.adjustBoundingBox` of the pieces' box).
    pub fn bounding_box(&self, g: &StructureGenerator) -> BoundingBox {
        let bb = pieces_bounding_box(&self.pieces).expect("valid start has pieces");
        g.reg.structures[self.structure].adjust_bounding_box(bb)
    }
    pub fn is_valid(&self) -> bool {
        !self.pieces.is_empty()
    }
    /// vanilla: `canBeReferenced` (max references 1).
    pub fn can_be_referenced(&self) -> bool {
        self.references < 1
    }
}

/// vanilla: `Structure.findGenerationPoint` dispatch.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    use super::structures::*;
    let def = &ctx.g.reg.structures[ctx.structure];
    match &def.kind {
        StructureKind::Jigsaw(cfg) => super::jigsaw::find_generation_point(ctx, cfg.clone()),
        StructureKind::BuriedTreasure => buried_treasure::find_generation_point(ctx),
        StructureKind::DesertPyramid => scattered::find_single_piece(ctx, scattered::Kind::DesertPyramid),
        StructureKind::JungleTemple => scattered::find_single_piece(ctx, scattered::Kind::JungleTemple),
        StructureKind::SwampHut => scattered::find_swamp_hut(ctx),
        StructureKind::EndCity => end_city::find_generation_point(ctx),
        StructureKind::Fortress => fortress::find_generation_point(ctx),
        StructureKind::Igloo => igloo::find_generation_point(ctx),
        StructureKind::Mansion => mansion::find_generation_point(ctx),
        StructureKind::Mineshaft(t) => mineshaft::find_generation_point(ctx, *t),
        StructureKind::Monument => monument::find_generation_point(ctx),
        StructureKind::NetherFossil(h) => nether_fossil::find_generation_point(ctx, h.clone()),
        StructureKind::OceanRuin(c) => ocean_ruin::find_generation_point(ctx, *c),
        StructureKind::RuinedPortal(s) => ruined_portal::find_generation_point(ctx, s.clone()),
        StructureKind::Shipwreck { beached } => shipwreck::find_generation_point(ctx, *beached),
        StructureKind::Stronghold => stronghold::find_generation_point(ctx),
    }
}

/// vanilla: `Structure.findValidGenerationPoint` (generation point + biome check at its position).
pub fn find_valid_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let stub = find_generation_point(ctx)?;
    if ctx.is_valid_biome(stub.position) { Some(stub) } else { None }
}

/// vanilla: `Structure.generate`.
pub fn generate(
    g: &StructureGenerator,
    climate: &mut ClimateCtx,
    structure: usize,
    chunk: ChunkPos,
    references: i32,
) -> Option<StructureStart> {
    let mut ctx = GenCtx::new(g, climate, chunk, structure);
    let stub = find_valid_generation_point(&mut ctx)?;
    let pieces = match stub.pieces {
        StubPieces::Built(p) => p,
        StubPieces::Deferred(f) => f(&mut ctx),
    };
    if pieces.is_empty() {
        return None;
    }
    Some(StructureStart { structure, chunk, references, pieces })
}

/// vanilla: `ChunkGenerator.createStructures` for a fresh chunk.
pub fn create_structures(g: &StructureGenerator, pos: ChunkPos) -> Vec<StructureStart> {
    let mut out = Vec::new();
    if !g.generate_structures {
        return out;
    }
    let mut climate = ClimateCtx::new();
    for &set in &g.possible_sets {
        let def = &g.reg.sets[set];
        if !g.is_structure_chunk(set, pos.x, pos.z) {
            continue;
        }
        if def.structures.len() == 1 {
            if let Some(s) = generate(g, &mut climate, def.structures[0].0, pos, 0) {
                out.push(s);
            }
            continue;
        }
        let mut options = def.structures.clone();
        let mut random = WorldgenRandom::legacy(0);
        random.set_large_feature_seed(g.seed, pos.x, pos.z);
        let mut total: i32 = options.iter().map(|(_, w)| *w).sum();
        while !options.is_empty() {
            let mut choice = super::rand::Rng::next_int_bound(&mut random, total);
            let mut index = 0;
            for (_, w) in &options {
                choice -= w;
                if choice < 0 {
                    break;
                }
                index += 1;
            }
            let (s, w) = options[index];
            if let Some(start) = generate(g, &mut climate, s, pos, 0) {
                out.push(start);
                break;
            }
            options.remove(index);
            total -= w;
        }
    }
    out
}

/// vanilla: `ChunkGenerator.createReferences`: (structure, source chunk) for every valid start
/// within 8 chunks whose bounding box intersects this chunk's columns. `starts_at` returns the
/// starts stored in a chunk (generating them if needed).
pub fn create_references<'a>(
    g: &StructureGenerator,
    pos: ChunkPos,
    mut starts_at: impl FnMut(ChunkPos) -> Vec<&'a StructureStart>,
) -> Vec<(usize, ChunkPos)> {
    let (bx, bz) = (pos.x << 4, pos.z << 4);
    let mut out = Vec::new();
    for sx in pos.x - 8..=pos.x + 8 {
        for sz in pos.z - 8..=pos.z + 8 {
            for start in starts_at(ChunkPos::new(sx, sz)) {
                if start.is_valid() && start.bounding_box(g).intersects_xz(bx, bz, bx + 15, bz + 15) {
                    out.push((start.structure, ChunkPos::new(sx, sz)));
                }
            }
        }
    }
    out
}

/// A chunk's structure references (vanilla `ChunkAccess.structuresRefences`): per structure the
/// referenced start chunks, in the iteration order of the vanilla `LongOpenHashSet` they are
/// added to. Structures are in registry order (vanilla uses a `HashMap<Structure, _>` whose order
/// depends on identity hash codes, i.e. is not reproducible between JVM runs).
pub type ChunkReferences = Vec<(usize, Vec<ChunkPos>)>;

/// Group `create_references` output by structure (see [`ChunkReferences`]).
pub fn group_references(refs: &[(usize, ChunkPos)]) -> ChunkReferences {
    let mut by: std::collections::BTreeMap<usize, Vec<i64>> = std::collections::BTreeMap::new();
    for (s, p) in refs {
        by.entry(*s).or_default().push(pack_chunk(*p));
    }
    by.into_iter().map(|(s, keys)| (s, long_open_hash_set_order(&keys).into_iter().map(unpack_chunk).collect())).collect()
}

/// vanilla: `ChunkPos.pack`.
pub fn pack_chunk(p: ChunkPos) -> i64 {
    (p.x as i64 & 0xFFFF_FFFF) | ((p.z as i64 & 0xFFFF_FFFF) << 32)
}

/// vanilla: `ChunkPos.unpack`.
pub fn unpack_chunk(k: i64) -> ChunkPos {
    ChunkPos::new(k as i32, (k >> 32) as i32)
}

/// Iteration order of a fastutil `LongOpenHashSet` (default constructor: 16 expected, load factor
/// 0.75) after `add`ing `keys` in order: the `0` key first, then slots from the top down.
pub fn long_open_hash_set_order(keys: &[i64]) -> Vec<i64> {
    long_open_hash_set_order_sized(keys, 16)
}

/// Like [`long_open_hash_set_order`] for a set created with `expected` capacity (vanilla
/// `new LongOpenHashSet(long[])` uses the array length).
pub fn long_open_hash_set_order_sized(keys: &[i64], expected: usize) -> Vec<i64> {
    // fastutil HashCommon.mix / arraySize / maxFill
    fn mix(x: i64) -> i64 {
        let h = x.wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as i64);
        let h = h ^ ((h as u64) >> 32) as i64;
        h ^ ((h as u64) >> 16) as i64
    }
    fn array_size(expected: usize) -> usize {
        let s = ((expected as f32 / 0.75f32) as f64).ceil() as u64;
        s.next_power_of_two().max(2) as usize
    }
    fn max_fill(n: usize) -> usize {
        (((n as f32 * 0.75f32) as f64).ceil() as usize).min(n - 1)
    }
    fn insert(table: &mut [i64], mask: usize, k: i64) {
        let mut pos = mix(k) as usize & mask;
        while table[pos] != 0 {
            pos = (pos + 1) & mask;
        }
        table[pos] = k;
    }
    let mut n = array_size(expected);
    let mut table = vec![0i64; n];
    let mut has_null = false;
    let mut size = 0usize;
    let mut fill = max_fill(n);
    for &k in keys {
        if k == 0 {
            if has_null {
                continue;
            }
            has_null = true;
        } else {
            let mask = n - 1;
            let mut pos = mix(k) as usize & mask;
            let mut dup = false;
            while table[pos] != 0 {
                if table[pos] == k {
                    dup = true;
                    break;
                }
                pos = (pos + 1) & mask;
            }
            if dup {
                continue;
            }
            table[pos] = k;
        }
        let old = size;
        size += 1;
        if old >= fill {
            // vanilla rehash: re-insert from the highest slot down
            let new_n = array_size(size + 1);
            let mut new_table = vec![0i64; new_n];
            for i in (0..n).rev() {
                if table[i] != 0 {
                    insert(&mut new_table, new_n - 1, table[i]);
                }
            }
            n = new_n;
            table = new_table;
            fill = max_fill(n);
        }
    }
    let mut out = Vec::with_capacity(size);
    if has_null {
        out.push(0);
    }
    out.extend(table.iter().rev().copied().filter(|&k| k != 0));
    out
}
