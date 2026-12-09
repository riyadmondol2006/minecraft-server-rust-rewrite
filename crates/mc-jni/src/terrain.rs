//! The vanilla `terrain` chunk status (`NoiseBasedChunkGenerator.buildTerrain`: `doFill` +
//! `buildSurface` + `generateCarvers`, sharing one `NoiseChunk`) driven by inputs the Java server
//! supplies, so the result does not depend on Rust recomputing anything Java already stored:
//!
//! * the biomes stored in the 3x3 neighbourhood (vanilla reads them through the `WorldGenRegion`),
//! * the carver biome of each of the 17x17 source chunks (vanilla `ChunkAccess.carverBiome`),
//! * the Beardifier pieces and junctions (vanilla `Beardifier.forStructuresInChunk`, run in Java).
//!
//! Wire formats are flat `int[]` in / `long[]` out (see [`INPUT_MAGIC`], [`OUTPUT_MAGIC`]).

use std::sync::Arc;

use mc_data::BlockState;
use mc_world::ChunkPos;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::density::ContextSampler;
use mc_worldgen::proto::{Hm, ProtoChunk};
use mc_worldgen::structure::beardifier::{Beardifier, Rigid};
use mc_worldgen::structure::data::TerrainAdjustment;
use mc_worldgen::structure::geom::BoundingBox;
use mc_worldgen::structure::jigsaw::{JigsawJunction, Projection};
use mc_worldgen::terrain::NoiseChunk;

/// First value of a `buildTerrain` input (`"MCT1"`); bumps with the layout.
pub const INPUT_MAGIC: i32 = 0x4d43_5431;
/// First value of a `buildTerrain` output (`"MCO1"`).
pub const OUTPUT_MAGIC: i64 = 0x4d43_4f31;
/// Section marker: more than 256 distinct states, raw state ids follow (4 per long).
pub const RAW_SECTION: i64 = -1;
/// Upper bounds on Beardifier inputs (vanilla never gets near; bounds untrusted input).
const MAX_RIGIDS: usize = 1 << 16;
const MAX_JUNCTIONS: usize = 1 << 16;

/// A generator for one level plus what the wire format needs.
pub struct NativeGenerator {
    pub generator: NoiseChunkGenerator,
    /// Quart biome entries per chunk (`height / 4 * 16`).
    pub quarts: usize,
    pub sections: usize,
    /// `bits[p]` = bits per entry of the stored block-state container for a palette of `p`
    /// entries (vanilla `Strategy.getConfigurationForPaletteSize(p).bitsInStorage()`), or -1 when
    /// that configuration stores global ids (sections then use the raw form).
    pub palette_bits: [i8; 257],
}

impl NativeGenerator {
    pub fn new(generator: NoiseChunkGenerator, palette_bits: &[i32]) -> Result<Self, String> {
        let core = &*generator.core;
        if core.dim_height <= 0 || core.dim_height % 16 != 0 {
            return Err(format!("bad dimension height {}", core.dim_height));
        }
        if palette_bits.len() != 257 {
            return Err("palette bit table must have 257 entries".into());
        }
        let mut bits = [-1i8; 257];
        for p in 1..=256usize {
            let b = palette_bits[p];
            bits[p] = match b {
                -1 => -1,
                0 if p == 1 => 0,
                1..=16 if (1usize << b) >= p => b as i8,
                _ => return Err(format!("palette bit table: {b} bits cannot index {p} entries")),
            };
        }
        let quarts = (core.dim_height as usize / 4) * 16;
        Ok(NativeGenerator { quarts, sections: core.dim_height as usize / 16, palette_bits: bits, generator })
    }

    /// Run the terrain step for the chunk described by `input`; returns the encoded result.
    pub fn build_terrain(&self, input: &[i32]) -> Result<Vec<i64>, String> {
        let mut r = Reader { v: input, i: 0 };
        if r.next()? != INPUT_MAGIC {
            return Err("bad input magic".into());
        }
        let (cx, cz) = (r.next()?, r.next()?);
        let _flags = r.next()?;
        if r.next()? as usize != self.quarts {
            return Err("quart count does not match the generator's dimension".into());
        }
        let core = &*self.generator.core;
        let nb = core.biomes.len();
        let pos = ChunkPos::new(cx, cz);
        let mut region: Vec<ProtoChunk> = Vec::with_capacity(9);
        for i in 0..9i32 {
            let raw = r.take(self.quarts)?;
            let mut biomes = Vec::with_capacity(self.quarts);
            for &b in raw {
                if b < 0 || b as usize >= nb {
                    return Err(format!("biome index {b} out of range"));
                }
                biomes.push(b as u16);
            }
            let p = ChunkPos::new(cx + i % 3 - 1, cz + i / 3 - 1);
            region.push(ProtoChunk::biome_only(p, core.dim_min_y, core.dim_height, biomes));
        }
        let mut carver = [0u16; 289];
        for (d, &b) in carver.iter_mut().zip(r.take(289)?) {
            if b < 0 || b as usize >= nb {
                return Err(format!("carver biome index {b} out of range"));
            }
            *d = b as u16;
        }
        let beard = read_beardifier(&mut r)?;
        if r.i != input.len() {
            return Err("trailing input".into());
        }

        let mut center = self.generator.new_proto(pos);
        center.biomes = region[4].biomes.clone();
        if core.terrain.noise.height > 0 {
            // vanilla: createNoiseChunk (empty blender) + doFill
            let mut nc = NoiseChunk::new(&core.state, &core.terrain, pos);
            nc.ctx.beardifier = beard;
            nc.fill(&core.state, &core.terrain, &mut center);
            let region_fn = |x: i32, z: i32| -> Option<&ProtoChunk> {
                let (dx, dz) = (x - cx, z - cz);
                if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
                    return None;
                }
                Some(&region[((dz + 1) * 3 + (dx + 1)) as usize])
            };
            self.generator.build_surface(&mut center, &mut nc, &region_fn);
            let carver_biome = |p: ChunkPos| -> u16 {
                let (dx, dz) = (p.x - cx, p.z - cz);
                if (-8..=8).contains(&dx) && (-8..=8).contains(&dz) {
                    carver[((dx + 8) * 17 + (dz + 8)) as usize]
                } else {
                    core.carver_biome(p)
                }
            };
            mc_worldgen::carver::generate_carvers(core, &mut center, &mut nc, &carver_biome);
        }
        Ok(self.encode(&center))
    }

    /// vanilla `ChunkGenerator.doCreateBiomes` for chunk `(cx, cz)` (empty blender): the generator's
    /// biome index of every quart (`(qy * 4 + qz) * 4 + qx`), or `None` when the chunk's first
    /// R-tree lookup is a tie (vanilla resolves it with its thread's previous result).
    pub fn build_biomes(&self, cx: i32, cz: i32) -> Option<Vec<i32>> {
        let core = &*self.generator.core;
        let mut p = ProtoChunk::biome_only(ChunkPos::new(cx, cz), core.dim_min_y, core.dim_height, vec![0; self.quarts]);
        if !core.biome_source.fill_chunk_seeded(&core.state, &mut p) {
            return None;
        }
        Some(p.biomes.iter().map(|&b| b as i32).collect())
    }

    /// `[MAGIC, sections, (section)*, WORLD_SURFACE_WG[256], OCEAN_FLOOR_WG[256], n, (post)*n]`;
    /// a section is `p, ids[p], bits, longs[..]` (palette in first-occurrence order, storage in
    /// the vanilla `SimpleBitStorage` layout) or `RAW_SECTION, longs[1024]` (4 ids per long).
    fn encode(&self, c: &ProtoChunk) -> Vec<i64> {
        let mut out = Vec::with_capacity(2 + self.sections * 260 + 513);
        out.push(OUTPUT_MAGIC);
        out.push(self.sections as i64);
        let mut slot = vec![u16::MAX; BlockState::COUNT];
        let mut palette: Vec<u16> = Vec::with_capacity(256);
        let mut idx = vec![0u16; 4096];
        for s in 0..self.sections {
            let blocks = &c.blocks[s * 4096..(s + 1) * 4096];
            palette.clear();
            let mut overflow = false;
            for (i, &b) in blocks.iter().enumerate() {
                let mut k = slot[b as usize];
                if k == u16::MAX {
                    k = palette.len() as u16;
                    slot[b as usize] = k;
                    palette.push(b);
                }
                idx[i] = k;
            }
            for &b in &palette {
                slot[b as usize] = u16::MAX;
            }
            let p = palette.len();
            let bits = if p <= 256 { self.palette_bits[p] } else { -1 };
            if bits < 0 {
                overflow = true;
            }
            if overflow {
                out.push(RAW_SECTION);
                for q in blocks.chunks(4) {
                    let mut v = 0i64;
                    for (j, &b) in q.iter().enumerate() {
                        v |= (b as i64) << (16 * j);
                    }
                    out.push(v);
                }
                continue;
            }
            out.push(p as i64);
            out.extend(palette.iter().map(|&b| b as i64));
            out.push(bits as i64);
            if bits > 0 {
                let bits = bits as usize;
                let per_long = 64 / bits;
                let longs = 4096usize.div_ceil(per_long);
                let base = out.len();
                out.resize(base + longs, 0);
                for (i, &k) in idx.iter().enumerate() {
                    let w = &mut out[base + i / per_long];
                    *w = ((*w as u64) | ((k as u64) << ((i % per_long) * bits))) as i64;
                }
            }
        }
        for hm in [Hm::WorldSurfaceWg, Hm::OceanFloorWg] {
            match c.heightmap_values(hm) {
                Some(h) => out.extend(h.iter().map(|&v| v as i64)),
                // terrain did not run (noise height <= 0): Java writes nothing
                None => out.extend(std::iter::repeat_n(i64::MIN, 256)),
            }
        }
        let n: usize = c.post_processing.iter().map(|l| l.len()).sum();
        out.push(n as i64);
        for (sec, list) in c.post_processing.iter().enumerate() {
            for &p in list {
                out.push(((sec as i64) << 16) | p as i64);
            }
        }
        out
    }
}

struct Reader<'a> {
    v: &'a [i32],
    i: usize,
}

impl<'a> Reader<'a> {
    fn next(&mut self) -> Result<i32, String> {
        let x = *self.v.get(self.i).ok_or("truncated input")?;
        self.i += 1;
        Ok(x)
    }
    fn take(&mut self, n: usize) -> Result<&'a [i32], String> {
        let end = self.i.checked_add(n).filter(|&e| e <= self.v.len()).ok_or("truncated input")?;
        let s = &self.v[self.i..end];
        self.i = end;
        Ok(s)
    }
}

/// `has, [affected box 6, rigids n, (minX minY minZ maxX maxY maxZ adjustment groundLevelDelta)*n,
/// junctions m, (sourceX sourceGroundY sourceZ)*m]` — the fields of a vanilla `Beardifier`.
fn read_beardifier(r: &mut Reader) -> Result<Option<Arc<dyn ContextSampler>>, String> {
    match r.next()? {
        0 => return Ok(None),
        1 => {}
        _ => return Err("bad beardifier flag".into()),
    }
    let bb = |v: &[i32]| BoundingBox { min_x: v[0], min_y: v[1], min_z: v[2], max_x: v[3], max_y: v[4], max_z: v[5] };
    let affected = bb(r.take(6)?);
    let n = r.next()?;
    if n < 0 || n as usize > MAX_RIGIDS {
        return Err("bad rigid count".into());
    }
    let mut pieces = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let v = r.take(8)?;
        let adjustment = match v[6] {
            0 => TerrainAdjustment::None,
            1 => TerrainAdjustment::Bury,
            2 => TerrainAdjustment::BeardThin,
            3 => TerrainAdjustment::BeardBox,
            4 => TerrainAdjustment::Encapsulate,
            o => return Err(format!("unknown terrain adjustment {o}")),
        };
        pieces.push(Rigid { bb: bb(v), adjustment, ground_level_delta: v[7] });
    }
    let m = r.next()?;
    if m < 0 || m as usize > MAX_JUNCTIONS {
        return Err("bad junction count".into());
    }
    let mut junctions = Vec::with_capacity(m as usize);
    for _ in 0..m {
        let v = r.take(3)?;
        // delta_y / dest_projection are not read by the Beardifier
        junctions.push(JigsawJunction {
            source_x: v[0],
            source_ground_y: v[1],
            source_z: v[2],
            delta_y: 0,
            dest_projection: Projection::Rigid,
        });
    }
    Ok(Some(Arc::new(Beardifier { pieces, junctions, affected })))
}

/// Canonical text key of a block state: `ns:block[k=v,...]` with properties sorted by name
/// (the Java side builds the same keys for its own states).
pub fn state_key(s: BlockState) -> String {
    let mut props: Vec<(&str, &str)> = s.properties().collect();
    if props.is_empty() {
        return s.block().name().to_owned();
    }
    props.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut k = String::with_capacity(64);
    k.push_str(s.block().name());
    k.push('[');
    for (i, (n, v)) in props.iter().enumerate() {
        if i > 0 {
            k.push(',');
        }
        k.push_str(n);
        k.push('=');
        k.push_str(v);
    }
    k.push(']');
    k
}
