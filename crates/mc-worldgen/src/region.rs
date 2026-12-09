//! vanilla: `WorldGenRegion` for the `features` step — the centre chunk plus its 8 neighbours
//! (all at `terrain` or later), write radius 1.
//!
//! Reads outside the 3x3 neighbourhood: vanilla returns whatever the chunk at distance 2..8 holds
//! at that moment (scheduler dependent; at least `structure_starts`, i.e. possibly still empty)
//! and logs "Detected unsafe terrain read". mcrs answers them as an empty (all-air) chunk and
//! counts them in [`WorldGenRegion::far_reads`]; writes there are refused like vanilla.

use mc_data::{Block, BlockState};
use mc_world::ChunkPos;

use crate::feature::FeatureData;
use crate::feature::blocks::{self, Tags};
use crate::generator::GeneratorCore;
use crate::proto::{BlockEntity, GenEntity, Hm, ProtoChunk, ScheduledTick};
use crate::random::{RandomSource, Rng};
use crate::valueprov::GenContext;

/// `Block.UPDATE_*` flags used by worldgen writes.
pub const UPDATE_CLIENTS: i32 = 2;
pub const UPDATE_KNOWN_SHAPE: i32 = 16;

/// Counters of a decoration run (reads/writes vanilla would flag as unsafe / refuse).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionStats {
    pub far_reads: u32,
    pub far_writes: u32,
    /// Placements that reached a feature type this port does not implement (vanilla would have
    /// run it; see `FeatureData::unimplemented`).
    pub unimplemented_attempts: u32,
    /// Successful template feature placements (`fossil`, `template`), for test coverage reports.
    pub template_features: u32,
}

/// A world change made by a feature, recorded when [`WorldGenRegion::write_log`] is enabled
/// (gameplay placement on a live level replays them in order, see
/// `NoiseChunkGenerator::place_feature_live`).
#[derive(Clone, Debug, PartialEq)]
pub enum RegionWrite {
    Block {
        pos: (i32, i32, i32),
        state: BlockState,
        flags: i32,
    },
    BlockTick {
        pos: (i32, i32, i32),
        block: Block,
    },
    FluidTick {
        pos: (i32, i32, i32),
        fluid: &'static str,
    },
    /// `level.destroyBlock(pos, true)` (live placement only)
    Destroy {
        pos: (i32, i32, i32),
    },
}

/// A change a feature makes without `WorldGenRegion.setBlock` (vanilla `BulkSectionAccess` section
/// writes of ores, direct `markPosForPostProcessing` calls), recorded in
/// [`WorldGenRegion::side_log`] with the number of `write_log` entries before it.
#[derive(Clone, Debug, PartialEq)]
pub enum SideWrite {
    Section { pos: (i32, i32, i32), state: BlockState },
    PostProcess { pos: (i32, i32, i32) },
}

pub struct WorldGenRegion<'a> {
    pub core: &'a GeneratorCore,
    chunks: [&'a mut ProtoChunk; 9],
    center: ChunkPos,
    /// vanilla `WorldGenRegion.random` (`worldgen_region_random` positional factory at the
    /// centre chunk's world position), shared by every feature of the chunk.
    random: RandomSource,
    pub far_reads: std::cell::Cell<u32>,
    pub far_writes: u32,
    pub unimplemented_attempts: u32,
    pub template_features: u32,
    /// Placed feature currently being decorated (debug tracing only).
    pub current_feature: Option<String>,
    /// Record every write (live-level placement); `None` during world generation.
    pub write_log: Option<Vec<RegionWrite>>,
    /// Record the writes that bypass `set_block` (see [`SideWrite`]), each with the `write_log`
    /// length at that moment; `None` = off.
    pub side_log: Option<Vec<(usize, SideWrite)>>,
    /// Live-level semantics: blocks with a block entity get a real one (vanilla `ServerLevel`)
    /// instead of the `DUMMY` placeholder of proto chunks.
    pub live: bool,
}

/// Debug aid: `MCRS_WG_TRACE="x,y,z;x,y,z"` logs every region write to those positions.
fn trace_positions() -> &'static [(i32, i32, i32)] {
    static T: std::sync::OnceLock<Vec<(i32, i32, i32)>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        std::env::var("MCRS_WG_TRACE")
            .ok()
            .map(|v| {
                v.split(';')
                    .filter_map(|p| {
                        let n: Vec<i32> = p.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        (n.len() == 3).then(|| (n[0], n[1], n[2]))
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

impl<'a> WorldGenRegion<'a> {
    /// `chunks` in z-major order: index `(dz + 1) * 3 + (dx + 1)` for `dz, dx in -1..=1`.
    pub fn new(core: &'a GeneratorCore, chunks: [&'a mut ProtoChunk; 9]) -> Self {
        let center = chunks[4].pos;
        let random =
            core.state.random.from_hash_of("minecraft:worldgen_region_random").fork_positional().at(center.x * 16, 0, center.z * 16);
        WorldGenRegion {
            core,
            chunks,
            center,
            random,
            far_reads: std::cell::Cell::new(0),
            far_writes: 0,
            unimplemented_attempts: 0,
            template_features: 0,
            current_feature: None,
            write_log: None,
            side_log: None,
            live: false,
        }
    }

    pub fn stats(&self) -> RegionStats {
        RegionStats {
            far_reads: self.far_reads.get(),
            far_writes: self.far_writes,
            unimplemented_attempts: self.unimplemented_attempts,
            template_features: self.template_features,
        }
    }

    pub fn center(&self) -> ChunkPos {
        self.center
    }

    pub fn feature_data(&self) -> &'a FeatureData {
        &self.core.features
    }

    pub fn tags(&self) -> &'a Tags {
        &self.core.features.tags
    }

    /// vanilla `WorldGenRegion.getRandom()`.
    pub fn level_random(&mut self) -> &mut RandomSource {
        &mut self.random
    }

    #[inline]
    fn index(&self, cx: i32, cz: i32) -> Option<usize> {
        let dx = cx - self.center.x;
        let dz = cz - self.center.z;
        if (-1..=1).contains(&dx) && (-1..=1).contains(&dz) { Some(((dz + 1) * 3 + (dx + 1)) as usize) } else { None }
    }

    /// The chunk containing block (x, z) if it is part of the region.
    pub fn chunk(&self, x: i32, z: i32) -> Option<&ProtoChunk> {
        self.index(x >> 4, z >> 4).map(|i| &*self.chunks[i])
    }

    pub fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut ProtoChunk> {
        let i = self.index(x >> 4, z >> 4)?;
        Some(&mut *self.chunks[i])
    }

    /// Dimension (level) minimum y.
    pub fn min_y(&self) -> i32 {
        self.core.dim_min_y
    }

    pub fn height_total(&self) -> i32 {
        self.core.dim_height
    }

    /// vanilla `getMaxY()` (inclusive).
    pub fn max_y(&self) -> i32 {
        self.core.dim_min_y + self.core.dim_height - 1
    }

    pub fn sea_level(&self) -> i32 {
        self.core.settings.sea_level
    }

    pub fn seed(&self) -> i64 {
        self.core.seed
    }

    #[inline]
    pub fn is_outside_build_height(&self, y: i32) -> bool {
        y < self.core.dim_min_y || y >= self.core.dim_min_y + self.core.dim_height
    }

    /// `WorldGenerationContext.of(level)` for a generation region.
    pub fn gen_context(&self) -> GenContext {
        self.core.gen_context()
    }

    /// vanilla `getBlockState`.
    #[inline]
    pub fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        match self.index(x >> 4, z >> 4) {
            Some(i) => self.chunks[i].get(x & 15, y, z & 15),
            None => {
                // See module docs: counted, answered as an empty chunk.
                self.far_reads.set(self.far_reads.get() + 1);
                if self.is_outside_build_height(y) { blocks::blk().void_air.default_state() } else { BlockState::AIR }
            }
        }
    }

    /// vanilla `getHeight(type, x, z)` (`chunk.getHeight + 1`, priming on demand).
    pub fn height(&mut self, t: Hm, x: i32, z: i32) -> i32 {
        let preds = &self.core.terrain.motion;
        match self.index(x >> 4, z >> 4) {
            Some(i) => self.chunks[i].get_height(t, x & 15, z & 15, preds) + 1,
            None => {
                self.far_reads.set(self.far_reads.get() + 1);
                self.core.dim_min_y
            }
        }
    }

    /// vanilla `getBiome(pos)`: the region's `BiomeManager` zoom over the chunks' stored quart
    /// biomes (internal biome index).
    pub fn biome(&self, x: i32, y: i32, z: i32) -> u16 {
        let quart = |qx: i32, qy: i32, qz: i32| -> u16 {
            match self.index(qx >> 2, qz >> 2) {
                Some(i) => self.chunks[i].noise_biome(qx, qy, qz),
                // vanilla throws for biomes outside the 3x3 (no BIOMES-status chunk there).
                None => self.core.biome_source.biome_at(&self.core.state, qx, qy, qz),
            }
        };
        crate::material::zoom_biome(self.core.material.zoom_seed(), x, y, z, &quart)
    }

    /// vanilla `ensureCanWrite`.
    #[inline]
    pub fn ensure_can_write(&self, x: i32, z: i32) -> bool {
        self.index(x >> 4, z >> 4).is_some()
    }

    /// vanilla `WorldGenRegion.setBlock(pos, state, flags)`: proto chunk write (heightmaps of the
    /// chunk's status), block-entity placeholder bookkeeping and post-processing marks.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, s: BlockState, flags: i32) -> bool {
        if !trace_positions().is_empty() && trace_positions().contains(&(x, y, z)) {
            eprintln!(
                "trace: chunk {:?} set ({x},{y},{z}) {} -> {} by {:?}",
                (self.center.x, self.center.z),
                self.block(x, y, z),
                s,
                self.current_feature
            );
        }
        let Some(i) = self.index(x >> 4, z >> 4) else {
            self.far_writes += 1;
            return false;
        };
        let preds = &self.core.terrain.motion;
        if let Some(log) = self.write_log.as_mut() {
            log.push(RegionWrite::Block { pos: (x, y, z), state: s, flags });
        }
        let live = self.live;
        let chunk = &mut *self.chunks[i];
        let old = chunk.set_block_state(x, y, z, s, preds);
        let pos = (x, y, z);
        if live && blocks::has_block_entity(s) {
            // ServerLevel.setBlock: a fresh block entity of the state's type
            chunk.remove_block_entity(pos);
            let mut be = BlockEntity::dummy();
            be.id = s.physical().block_entity_type;
            chunk.set_block_entity(pos, be);
        } else if blocks::has_block_entity(s) {
            // ChunkAccess.setBlockEntityNbt(DUMMY): ignored when a real block entity exists.
            if !chunk.block_entities.iter().any(|(p, be)| *p == pos && be.id.is_some()) {
                chunk.set_block_entity(pos, BlockEntity::dummy());
            }
        } else if blocks::has_block_entity(old) {
            chunk.remove_block_entity(pos);
        }
        if flags & UPDATE_KNOWN_SHAPE == 0
            && let Some(p) = crate::feature::survive::post_process_pos(self, s, x, y, z)
            && let Some(c) = self.chunk_mut(p.0, p.2)
        {
            c.mark_post_processing(p.0, p.1, p.2);
        }
        true
    }

    /// vanilla `ChunkAccess.markPosForPostProcessing` of the chunk containing the position (a
    /// direct call by a feature; `set_block`'s own marks are not side writes).
    pub fn mark_post_processing(&mut self, x: i32, y: i32, z: i32) {
        self.log_side(SideWrite::PostProcess { pos: (x, y, z) });
        if let Some(c) = self.chunk_mut(x, z) {
            c.mark_post_processing(x, y, z);
        }
    }

    /// Record a write that bypasses `set_block` (when [`Self::side_log`] is on).
    pub fn log_side(&mut self, w: SideWrite) {
        if let Some(l) = self.side_log.as_mut() {
            let seq = self.write_log.as_ref().map_or(0, |w| w.len());
            l.push((seq, w));
        }
    }

    /// vanilla `WorldGenRegion.getBlockEntity`: a placeholder becomes a real block entity.
    pub fn block_entity_mut(&mut self, x: i32, y: i32, z: i32) -> Option<&mut BlockEntity> {
        let state = self.block(x, y, z);
        let chunk = self.chunk_mut(x, z)?;
        let pos = (x, y, z);
        let idx = chunk.block_entities.iter().position(|(p, _)| *p == pos)?;
        if chunk.block_entities[idx].1.id.is_none() {
            if !blocks::has_block_entity(state) {
                return None;
            }
            chunk.block_entities[idx].1.id = state.physical().block_entity_type;
            chunk.block_entities[idx].1.id?;
        }
        Some(&mut chunk.block_entities[idx].1)
    }

    /// vanilla `scheduleTick(pos, block, delay)`.
    pub fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, block: Block) {
        if let Some(log) = self.write_log.as_mut() {
            log.push(RegionWrite::BlockTick { pos: (x, y, z), block });
        }
        if let Some(c) = self.chunk_mut(x, z) {
            c.schedule_tick(false, ScheduledTick { pos: (x, y, z), kind: block.name(), priority: 0 });
        }
    }

    /// vanilla `LevelAccessor.destroyBlock(pos, dropBlock = true)` for live-level placement: the
    /// block becomes its fluid's legacy block here and the destruction (drops, level event) is
    /// recorded for the caller to replay.
    pub fn destroy_block(&mut self, x: i32, y: i32, z: i32) {
        if let Some(log) = self.write_log.as_mut() {
            log.push(RegionWrite::Destroy { pos: (x, y, z) });
        }
        let old = self.block(x, y, z);
        let fluid = old.fluid();
        let after = if !fluid.is_empty() && fluid.source {
            let name = if fluid.kind.contains("lava") { "minecraft:lava" } else { "minecraft:water" };
            Block::from_name(name).map(|b| b.default_state()).unwrap_or(BlockState::AIR)
        } else {
            BlockState::AIR
        };
        let Some(i) = self.index(x >> 4, z >> 4) else { return };
        let preds = &self.core.terrain.motion;
        self.chunks[i].set_block_state(x, y, z, after, preds);
    }

    /// vanilla `getBlockTicks().hasScheduledTick(pos, block)` (`ProtoChunkTicks`).
    pub fn has_scheduled_block_tick(&self, x: i32, y: i32, z: i32, block: Block) -> bool {
        let name = block.name();
        self.chunk(x, z).is_some_and(|c| c.block_ticks.iter().any(|t| t.pos == (x, y, z) && t.kind == name))
    }

    /// vanilla `scheduleTick(pos, fluid, delay)` (fluid by registry name).
    pub fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, fluid: &'static str) {
        if let Some(log) = self.write_log.as_mut() {
            log.push(RegionWrite::FluidTick { pos: (x, y, z), fluid });
        }
        if let Some(c) = self.chunk_mut(x, z) {
            c.schedule_tick(true, ScheduledTick { pos: (x, y, z), kind: fluid, priority: 0 });
        }
    }

    /// vanilla `addFreshEntity` (stored in the chunk containing the entity).
    pub fn add_entity(&mut self, e: GenEntity) {
        let (x, z) = (e.pos.0.floor() as i32, e.pos.2.floor() as i32);
        if let Some(c) = self.chunk_mut(x, z) {
            c.entities.push(e);
        }
    }

    /// vanilla `isEmptyBlock` (`getBlockState(pos).isAir()`).
    #[inline]
    pub fn is_empty_block(&self, x: i32, y: i32, z: i32) -> bool {
        self.block(x, y, z).is_air()
    }

    /// vanilla `getRawBrightness(pos, darkening)` during decoration: light is not computed yet,
    /// so block light is 0 and the sky engine (only in dimensions with sky light) reports 15.
    pub fn raw_brightness(&self, _x: i32, _y: i32, _z: i32, darkening: i32) -> i32 {
        if self.core.has_skylight { (15 - darkening).max(0) } else { 0 }
    }

    /// Next random int of the region random (helper for block placement code).
    pub fn level_random_dyn(&mut self) -> &mut dyn Rng {
        &mut self.random
    }
}
