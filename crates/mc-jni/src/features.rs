//! The vanilla `features` chunk status (`ChunkGenerator.applyBiomeDecoration`) run natively on a
//! snapshot of the 3x3 neighbourhood the Java server sends, returning the decoration as an ordered
//! write log that the Java side replays through vanilla's own `WorldGenRegion` (block writes with
//! their flags, scheduled ticks), followed by the data of the block entities features filled in.
//! Replaying through vanilla keeps every side effect vanilla's write path has (heightmaps, POIs,
//! block-entity placeholders, post-processing marks) and the order of all of them.
//!
//! Anything this path does not reproduce makes the whole chunk fall back to vanilla before Java
//! applies anything: reads or writes outside the 3x3 area, unported feature types or block
//! behaviour, entities, block-entity data other than loot tables, spawner mobs and bees.
//! Structures are never placed here (the Java side only calls this without structure references).

use mc_data::BlockState;
use mc_world::ChunkPos;
use mc_worldgen::mth::{block_pos_as_long, block_pos_x, block_pos_y, block_pos_z};
use mc_worldgen::proto::{BlockEntity, ProtoChunk, ScheduledTick};
use mc_worldgen::region::{RegionStats, RegionWrite, SideWrite, WorldGenRegion};

use crate::terrain::{NativeGenerator, RAW_SECTION};

/// First value of a decoration input (`"MCF1"`).
pub const FEATURE_INPUT_MAGIC: i64 = 0x4d43_4631;
/// First value of a decoration output (`"MCG1"`).
pub const FEATURE_OUTPUT_MAGIC: i64 = 0x4d43_4731;

/// Output status codes (0 = apply the log; otherwise the Java side runs vanilla).
pub const OK: i64 = 0;
pub const FAR_ACCESS: i64 = 1;
pub const UNIMPLEMENTED: i64 = 2;
pub const ENTITIES: i64 = 3;
pub const UNSUPPORTED_BLOCK_ENTITY: i64 = 4;
pub const NO_FEATURES: i64 = 5;

/// Op kinds of the write log.
pub const OP_BLOCK: i64 = 1;
pub const OP_BLOCK_TICK: i64 = 2;
pub const OP_FLUID_TICK: i64 = 3;
/// A section write that bypasses `setBlock` (vanilla `OreFeature`'s `BulkSectionAccess`).
pub const OP_SECTION: i64 = 4;
/// A direct `markPosForPostProcessing` call.
pub const OP_POST_PROCESS: i64 = 5;

/// Block-entity data kinds.
pub const BE_REALIZED: i64 = 0;
pub const BE_LOOT: i64 = 1;
pub const BE_SPAWNER: i64 = 2;
pub const BE_BEES: i64 = 3;

/// Fluids by code (ticks).
pub const FLUIDS: [&str; 4] = ["minecraft:water", "minecraft:lava", "minecraft:flowing_water", "minecraft:flowing_lava"];

const MAX_LIST: i64 = 1 << 20;

struct Reader<'a> {
    v: &'a [i64],
    i: usize,
}

impl<'a> Reader<'a> {
    fn next(&mut self) -> Result<i64, String> {
        let x = *self.v.get(self.i).ok_or("truncated decoration input")?;
        self.i += 1;
        Ok(x)
    }
    fn take(&mut self, n: usize) -> Result<&'a [i64], String> {
        let end = self.i.checked_add(n).filter(|&e| e <= self.v.len()).ok_or("truncated decoration input")?;
        let s = &self.v[self.i..end];
        self.i = end;
        Ok(s)
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.next()?;
        if !(0..=MAX_LIST).contains(&n) {
            return Err(format!("bad list length {n}"));
        }
        Ok(n as usize)
    }
}

fn state(id: i64) -> Result<BlockState, String> {
    if id < 0 || id as usize >= BlockState::COUNT {
        return Err(format!("block state id {id} out of range"));
    }
    Ok(BlockState(id as u16))
}

fn pos(v: i64) -> (i32, i32, i32) {
    (block_pos_x(v), block_pos_y(v), block_pos_z(v))
}

fn push_str(out: &mut Vec<i64>, s: &str) {
    let b = s.as_bytes();
    out.push(b.len() as i64);
    for c in b.chunks(8) {
        let mut v = 0u64;
        for (j, &x) in c.iter().enumerate() {
            v |= (x as u64) << (8 * j);
        }
        out.push(v as i64);
    }
}

impl NativeGenerator {
    /// Decorate the centre chunk of the snapshot (format: `FeatureInput` in the README).
    pub fn decorate(&self, input: &[i64]) -> Result<Vec<i64>, String> {
        let core = &*self.generator.core;
        if core.features.steps.is_empty() {
            return Ok(vec![FEATURE_OUTPUT_MAGIC, NO_FEATURES, 0]);
        }
        let run = self.run_decoration(input)?;
        let fail = |code: i64, n: i64| Ok(vec![FEATURE_OUTPUT_MAGIC, code, n]);
        if let Some((code, n)) = run.refusal() {
            return fail(code, n);
        }
        let mut out = Vec::with_capacity(16 + 3 * (run.log.len() + run.side.len()));
        out.extend_from_slice(&[FEATURE_OUTPUT_MAGIC, OK, 0, 0]);
        let mut side = run.side.iter().peekable();
        let mut ops = 0i64;
        for k in 0..=run.log.len() {
            while let Some((seq, w)) = side.peek() {
                if *seq != k {
                    break;
                }
                match *w {
                    SideWrite::Section { pos: (x, y, z), state } => {
                        out.extend_from_slice(&[OP_SECTION << 32, block_pos_as_long(x, y, z), state.0 as i64]);
                    }
                    SideWrite::PostProcess { pos: (x, y, z) } => {
                        out.extend_from_slice(&[OP_POST_PROCESS << 32, block_pos_as_long(x, y, z), 0])
                    }
                }
                ops += 1;
                side.next();
            }
            let Some(w) = run.log.get(k) else { break };
            match *w {
                RegionWrite::Block { pos: (x, y, z), state, flags } => {
                    out.extend_from_slice(&[(OP_BLOCK << 32) | (flags as u32 as i64), block_pos_as_long(x, y, z), state.0 as i64]);
                }
                RegionWrite::BlockTick { pos: (x, y, z), block } => {
                    out.extend_from_slice(&[OP_BLOCK_TICK << 32, block_pos_as_long(x, y, z), block.default_state().0 as i64]);
                }
                RegionWrite::FluidTick { pos: (x, y, z), fluid } => {
                    let Some(code) = FLUIDS.iter().position(|f| *f == fluid) else {
                        return fail(UNIMPLEMENTED, 1);
                    };
                    out.extend_from_slice(&[OP_FLUID_TICK << 32, block_pos_as_long(x, y, z), code as i64]);
                }
                RegionWrite::Destroy { .. } => return fail(UNIMPLEMENTED, 1),
            }
            ops += 1;
        }
        out[3] = ops;
        // block entities features filled in (placeholders made real by a feature's getBlockEntity)
        let n_at = out.len();
        out.push(0);
        let mut n = 0;
        for c in &run.chunks {
            for ((x, y, z), be) in &c.block_entities {
                if be.id.is_none() {
                    continue;
                }
                if !encode_block_entity(&mut out, block_pos_as_long(*x, *y, *z), be) {
                    return fail(UNSUPPORTED_BLOCK_ENTITY, 1);
                }
                n += 1;
            }
        }
        out[n_at] = n;
        Ok(out)
    }

    /// Verification: decorate `before` natively and compare the resulting nine chunks with `after`
    /// (the same chunks as vanilla left them): every block, the heightmaps present, block-entity
    /// positions, scheduled ticks (in order) and post-processing lists. `None` = identical or the
    /// native path refused the chunk (then vanilla's result stands anyway).
    pub fn compare_decoration(&self, before: &[i64], after: &[i64]) -> Result<Option<String>, String> {
        let run = self.run_decoration(before)?;
        if run.refusal().is_some() {
            return Ok(None);
        }
        let mut r = Reader { v: after, i: 0 };
        if r.next()? != FEATURE_INPUT_MAGIC {
            return Err("bad decoration input magic".into());
        }
        let (cx, cz, _) = (r.next()? as i32, r.next()? as i32, r.next()?);
        let nb = self.generator.core.biomes.len();
        for (i, n) in run.chunks.iter().enumerate() {
            let i = i as i32;
            let v = self.read_chunk(&mut r, ChunkPos::new(cx + i % 3 - 1, cz + i / 3 - 1), nb)?;
            let at = |k: usize| {
                let y = n.min_y + (k / 256) as i32;
                format!("({}, {y}, {})", n.pos.x * 16 + (k % 16) as i32, n.pos.z * 16 + ((k / 16) % 16) as i32)
            };
            if let Some(k) = (0..n.blocks.len()).find(|&k| n.blocks[k] != v.blocks[k]) {
                return Ok(Some(format!("block at {}: native {}, vanilla {}", at(k), BlockState(n.blocks[k]), BlockState(v.blocks[k]))));
            }
            for t in mc_worldgen::proto::Hm::ALL {
                if let Some(h) = v.heightmap_values(t)
                    && n.heightmap_values(t) != Some(h)
                {
                    return Ok(Some(format!("heightmap {} in chunk {:?}", t.serialization_key(), n.pos)));
                }
            }
            let mut a: Vec<_> = n.block_entities.iter().map(|(p, _)| *p).collect();
            let mut b: Vec<_> = v.block_entities.iter().map(|(p, _)| *p).collect();
            a.sort_unstable();
            b.sort_unstable();
            if a != b {
                return Ok(Some(format!("block-entity positions in chunk {:?}: native {}, vanilla {}", n.pos, a.len(), b.len())));
            }
            let ticks = |l: &[ScheduledTick]| l.iter().map(|t| (t.pos, t.kind)).collect::<Vec<_>>();
            if ticks(&n.block_ticks) != ticks(&v.block_ticks) || ticks(&n.fluid_ticks) != ticks(&v.fluid_ticks) {
                return Ok(Some(format!("scheduled ticks in chunk {:?}", n.pos)));
            }
            if n.post_processing != v.post_processing {
                return Ok(Some(format!("post-processing marks in chunk {:?}", n.pos)));
            }
        }
        Ok(None)
    }

    fn run_decoration(&self, input: &[i64]) -> Result<Decoration, String> {
        let core = &*self.generator.core;
        let mut r = Reader { v: input, i: 0 };
        if r.next()? != FEATURE_INPUT_MAGIC {
            return Err("bad decoration input magic".into());
        }
        let cx = i32::try_from(r.next()?).map_err(|_| "chunk x")?;
        let cz = i32::try_from(r.next()?).map_err(|_| "chunk z")?;
        let _flags = r.next()?;
        let nb = core.biomes.len();
        let mut chunks: Vec<ProtoChunk> = Vec::with_capacity(9);
        for i in 0..9i32 {
            let p = ChunkPos::new(cx + i % 3 - 1, cz + i / 3 - 1);
            chunks.push(self.read_chunk(&mut r, p, nb)?);
        }
        if r.i != input.len() {
            return Err("trailing decoration input".into());
        }
        let unimplemented_before = mc_worldgen::feature::unimplemented_events();
        let mut it = chunks.iter_mut();
        let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().expect("nine chunks"));
        let mut region = WorldGenRegion::new(core, refs);
        region.write_log = Some(Vec::new());
        region.side_log = Some(Vec::new());
        mc_worldgen::feature::apply_biome_decoration(&mut region, None);
        let stats = region.stats();
        let log = region.write_log.take().unwrap_or_default();
        let side = region.side_log.take().unwrap_or_default();
        drop(region);
        let unimplemented = mc_worldgen::feature::unimplemented_events() - unimplemented_before;
        Ok(Decoration { chunks, log, side, stats, unimplemented })
    }

    /// One chunk of the snapshot: heightmaps, status, sections, biomes, block-entity positions,
    /// scheduled block and fluid ticks.
    fn read_chunk(&self, r: &mut Reader, p: ChunkPos, nb: usize) -> Result<ProtoChunk, String> {
        let core = &*self.generator.core;
        let hm_mask = r.next()?;
        let mut heightmaps: [Option<Box<[i32; 256]>>; 6] = Default::default();
        for (t, slot) in heightmaps.iter_mut().enumerate() {
            if hm_mask & (1 << t) != 0 {
                let mut h = Box::new([0i32; 256]);
                for (k, &v) in r.take(128)?.iter().enumerate() {
                    h[2 * k] = v as i32;
                    h[2 * k + 1] = (v >> 32) as i32;
                }
                *slot = Some(h);
            }
        }
        let final_heightmaps = r.next()? != 0;
        let mut blocks = vec![0u16; self.sections * 4096];
        for s in 0..self.sections {
            let dst = &mut blocks[s * 4096..(s + 1) * 4096];
            let p_len = r.next()?;
            if p_len == 0 {
                continue; // all air
            }
            if p_len == RAW_SECTION {
                for (k, &v) in r.take(1024)?.iter().enumerate() {
                    for j in 0..4 {
                        dst[4 * k + j] = state((v >> (16 * j)) & 0xffff)?.0;
                    }
                }
                continue;
            }
            if !(1..=4096).contains(&p_len) {
                return Err(format!("bad palette size {p_len}"));
            }
            let mut palette = Vec::with_capacity(p_len as usize);
            for &id in r.take(p_len as usize)? {
                palette.push(state(id)?.0);
            }
            let bits = r.next()?;
            let longs = r.count()?;
            let data = r.take(longs)?;
            if bits == 0 {
                dst.fill(palette[0]);
                continue;
            }
            if !(1..=16).contains(&bits) {
                return Err(format!("bad bit count {bits}"));
            }
            let bits = bits as usize;
            let per_long = 64 / bits;
            if longs != 4096usize.div_ceil(per_long) {
                return Err("bad section storage length".into());
            }
            let mask = (1u64 << bits) - 1;
            for (out, &w) in dst.chunks_mut(per_long).zip(data) {
                let mut w = w as u64;
                for d in out {
                    *d = *palette.get((w & mask) as usize).ok_or("palette index out of range")?;
                    w >>= bits;
                }
            }
        }
        let mut biomes = Vec::with_capacity(self.quarts);
        for &v in r.take(self.quarts.div_ceil(4))? {
            for j in 0..4 {
                if biomes.len() < self.quarts {
                    let b = ((v >> (16 * j)) & 0xffff) as usize;
                    if b >= nb {
                        return Err(format!("biome index {b} out of range"));
                    }
                    biomes.push(b as u16);
                }
            }
        }
        let mut c = ProtoChunk::from_snapshot(p, core.dim_min_y, core.dim_height, blocks, biomes, heightmaps, final_heightmaps);
        let n = r.count()?;
        for &v in r.take(n)? {
            c.block_entities.push((pos(v), BlockEntity::dummy()));
        }
        let n = r.count()?;
        for pair in r.take(2 * n)?.chunks(2) {
            let kind = state(pair[1])?.block().name();
            c.block_ticks.push(ScheduledTick { pos: pos(pair[0]), kind, priority: 0 });
        }
        let n = r.count()?;
        for pair in r.take(2 * n)?.chunks(2) {
            let kind = *FLUIDS.get(pair[1] as usize).ok_or("bad fluid code")?;
            c.fluid_ticks.push(ScheduledTick { pos: pos(pair[0]), kind, priority: 0 });
        }
        let n = r.count()?;
        for &e in r.take(n)? {
            let sec = (e >> 16) as usize;
            let list = c.post_processing.get_mut(sec).ok_or("bad post-processing section")?;
            list.push((e & 0xffff) as u16);
        }
        Ok(c)
    }
}

struct Decoration {
    chunks: Vec<ProtoChunk>,
    log: Vec<RegionWrite>,
    side: Vec<(usize, SideWrite)>,
    stats: RegionStats,
    unimplemented: u64,
}

impl Decoration {
    /// Why the result must not be used (status code, detail), or `None`.
    fn refusal(&self) -> Option<(i64, i64)> {
        let s = &self.stats;
        if s.far_reads > 0 || s.far_writes > 0 {
            return Some((FAR_ACCESS, (s.far_reads + s.far_writes) as i64));
        }
        if s.unimplemented_attempts > 0 || self.unimplemented > 0 {
            return Some((UNIMPLEMENTED, s.unimplemented_attempts as i64 + self.unimplemented as i64));
        }
        let entities: usize = self.chunks.iter().map(|c| c.entities.len()).sum();
        if entities > 0 {
            return Some((ENTITIES, entities as i64));
        }
        None
    }
}

/// `pos, kind, data` of one block entity; false if it carries data this path does not replay.
fn encode_block_entity(out: &mut Vec<i64>, pos: i64, be: &BlockEntity) -> bool {
    let bees: Vec<i64> = be.extra.iter().filter(|(k, _)| k == "bee_ticks_in_hive").filter_map(|(_, v)| v.parse().ok()).collect();
    if bees.len() != be.extra.len() {
        return false; // other extra data (templates, gateways, ...)
    }
    let kinds = be.loot_table.is_some() as u8 + be.spawner_entity.is_some() as u8 + !bees.is_empty() as u8;
    if kinds > 1 {
        return false;
    }
    out.push(pos);
    if let Some(t) = &be.loot_table {
        out.push(BE_LOOT);
        push_str(out, t);
        out.push(be.loot_table_seed);
    } else if let Some(e) = &be.spawner_entity {
        out.push(BE_SPAWNER);
        push_str(out, e);
    } else if !bees.is_empty() {
        out.push(BE_BEES);
        out.push(bees.len() as i64);
        out.extend_from_slice(&bees);
    } else {
        out.push(BE_REALIZED);
    }
    true
}
