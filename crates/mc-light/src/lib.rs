//! Vanilla-exact Minecraft Java Edition 26.3 light engine.
//!
//! A port of `net.minecraft.world.level.lighting` (`LevelLightEngine`, `LightEngine`,
//! `BlockLightEngine`, `SkyLightEngine`, their section storages and `ChunkSkyLightSources`)
//! plus the chunk-status entry points of `ThreadedLevelLightEngine`. One [`LevelLight`] per
//! dimension owns all light data (like vanilla), including the extra light sections one below
//! and one above the world. Chunks are read through [`LightChunkGetter`].
//!
//! Call protocol (see `README.md` for the mc-server integration guide):
//! - generation: [`LevelLight::initialize_light`] when a chunk reaches `initialize_light`, then
//!   [`LevelLight::light_chunks`] once its 8 neighbours are initialized;
//! - block change: [`LevelLight::block_changed`] then [`LevelLight::run_updates`];
//! - load: [`LevelLight::load_chunk_light`] + [`LevelLight::initialize_light`] (`lighted`);
//! - unload: save (read [`LevelLight::saved_sections`]) then [`LevelLight::unload_chunk`];
//! - network: [`LevelLight::packet_data`] and [`LevelLight::take_affected_sections`].

mod columns;
mod engine;
mod generated;
mod hash;
mod layer;
#[cfg(feature = "parallel")]
mod parallel;
pub mod props;
mod sources;

pub use engine::{LevelLight, LightChunkGetter, LightLayer, NoChunks};
pub use layer::{DataLayer, LAYER_BYTES};
pub use sources::{NEGATIVE_INFINITY, SkyLightSources};

use mc_data::BlockState;
use mc_world::{Chunk, ChunkPos};

/// Light of one section as vanilla writes it to disk (`SerializableChunkData.copyOf`): a
/// layer is written unless it is absent or "empty" (unmaterialized zeros).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSection {
    /// Section y (from `min_light_section()` to `max_light_section() - 1`).
    pub y: i32,
    pub block_light: Option<Box<[u8; LAYER_BYTES]>>,
    pub sky_light: Option<Box<[u8; LAYER_BYTES]>>,
}

/// Light part of `ClientboundLevelChunkWithLightPacket` / `ClientboundLightUpdatePacket`
/// (vanilla `ClientboundLightUpdatePacketData`). Masks are `java.util.BitSet` words (bit i =
/// light section `min_light_section() + i`), directly usable as `mc_protocol::types::BitSet`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightPacketData {
    pub sky_y_mask: Vec<u64>,
    pub block_y_mask: Vec<u64>,
    pub empty_sky_y_mask: Vec<u64>,
    pub empty_block_y_mask: Vec<u64>,
    pub sky_updates: Vec<Vec<u8>>,
    pub block_updates: Vec<Vec<u8>>,
}

fn bit_set(words: &mut Vec<u64>, i: usize) {
    let w = i / 64;
    if words.len() <= w {
        words.resize(w + 1, 0);
    }
    words[w] |= 1 << (i % 64);
}

fn bit_get(words: &[u64], i: usize) -> bool {
    words.get(i / 64).is_some_and(|w| w & (1 << (i % 64)) != 0)
}

impl LevelLight {
    /// First half of vanilla `ChunkStatusTasks.initializeLight`: compute the chunk's sky light
    /// sources and register its non-empty sections (`updateSectionStatus(.., false)`).
    pub fn initialize_light_pre(&mut self, chunk: &Chunk) {
        self.initialize_sources(chunk);
        let base = chunk.min_section_y();
        for (i, s) in chunk.sections.iter().enumerate() {
            if !s.has_only_air() {
                self.update_section_status(chunk.pos.x, base + i as i32, chunk.pos.z, false);
            }
        }
    }

    /// Second half (vanilla POST_UPDATE task, after a `run_updates`): `setLightEnabled(lighted)`
    /// and `retainData(false)`.
    pub fn initialize_light_post(&mut self, pos: ChunkPos, lighted: bool) {
        self.set_light_enabled(pos, lighted);
        self.retain_data(pos, false);
    }

    /// vanilla `initialize_light` status for a batch of chunks, in one light batch:
    /// pre tasks, `runLightUpdates`, post tasks. `lighted` = the chunk was saved at status
    /// `light` or later with `isLightOn` (its light was queued by [`Self::load_chunk_light`]).
    pub fn initialize_light<G: LightChunkGetter + ?Sized>(&mut self, chunks: &[(&Chunk, bool)], getter: &G) {
        for (c, _) in chunks {
            self.initialize_light_pre(c);
        }
        self.run_updates(getter);
        for (c, lighted) in chunks {
            self.initialize_light_post(c.pos, *lighted);
        }
    }

    /// vanilla `light` status (`ThreadedLevelLightEngine.lightChunk`) for a batch: chunks that
    /// are not yet lighted get `propagateLightSources`, then one `runLightUpdates`. Each chunk's
    /// 8 neighbours must have passed `initialize_light` (vanilla's pyramid requirement).
    pub fn light_chunks<G: LightChunkGetter + ?Sized>(&mut self, chunks: &[(ChunkPos, bool)], getter: &G) -> usize {
        for &(pos, lighted) in chunks {
            if !lighted {
                self.propagate_light_sources(pos, getter);
            }
        }
        self.run_updates(getter)
    }

    /// vanilla `ThreadedLevelLightEngine.updateChunkStatus` (chunk unload): forget the column's
    /// light (queued data, enabled flag, retained data, section registrations, sky sources).
    /// Save the chunk's light first. Follow with [`Self::run_updates`].
    pub fn unload_chunk(&mut self, pos: ChunkPos) {
        self.retain_data(pos, false);
        self.set_light_enabled(pos, false);
        for sy in self.min_light_section()..self.max_light_section() {
            self.queue_section_data(LightLayer::Block, pos.x, sy, pos.z, None);
            self.queue_section_data(LightLayer::Sky, pos.x, sy, pos.z, None);
        }
        let min = self.min_light_section() + 1;
        for sy in min..self.max_light_section() - 1 {
            self.update_section_status(pos.x, sy, pos.z, true);
        }
        self.drop_sources(pos);
    }

    /// vanilla `SerializableChunkData.read` light part: queue the saved layers of a chunk read
    /// from disk (call before [`Self::initialize_light`] with `lighted = true`).
    pub fn load_chunk_light<I>(&mut self, pos: ChunkPos, sections: I)
    where
        I: IntoIterator<Item = (i32, Option<DataLayer>, Option<DataLayer>)>,
    {
        let mut any = false;
        for (sy, block, sky) in sections {
            let sky = if self.has_sky() { sky } else { None };
            if block.is_none() && sky.is_none() {
                continue;
            }
            if !any {
                self.retain_data(pos, true);
                any = true;
            }
            if let Some(b) = block {
                self.queue_section_data(LightLayer::Block, pos.x, sy, pos.z, Some(b));
            }
            if let Some(s) = sky {
                self.queue_section_data(LightLayer::Sky, pos.x, sy, pos.z, Some(s));
            }
        }
    }

    /// vanilla `LevelChunk.setBlockState` light hooks for a block at `x, y, z` (world
    /// coordinates) that changed from `old` to `new`. `chunk` must already contain `new`;
    /// `section_was_empty` = the section had only air before the change. Call
    /// [`Self::run_updates`] afterwards (once per tick is enough).
    #[allow(clippy::too_many_arguments)] // mirrors the inputs of vanilla setBlockState
    pub fn block_changed(&mut self, chunk: &Chunk, x: i32, y: i32, z: i32, old: BlockState, new: BlockState, section_was_empty: bool) {
        if old == new {
            return;
        }
        let si = (y - chunk.min_y) >> 4;
        if si < 0 || si as usize >= chunk.sections.len() {
            return;
        }
        let is_empty = chunk.sections[si as usize].has_only_air();
        if is_empty != section_was_empty {
            self.update_section_status(chunk.pos.x, y >> 4, chunk.pos.z, is_empty);
        }
        if props::has_different_light_properties(old, new) {
            self.update_sources(chunk, (x & 15) as usize, y, (z & 15) as usize);
            self.check_block(x, y, z);
        }
    }

    /// The light vanilla would save for a chunk (sections with at least one layer).
    pub fn saved_sections(&self, pos: ChunkPos) -> Vec<SavedSection> {
        let mut out = Vec::new();
        for sy in self.min_light_section()..self.max_light_section() {
            let get = |l| {
                self.data_layer(l, pos.x, sy, pos.z)
                    .filter(|d| !d.is_empty())
                    .map(|d| d.to_bytes())
            };
            let (block_light, sky_light) = (get(LightLayer::Block), get(LightLayer::Sky));
            if block_light.is_some() || sky_light.is_some() {
                out.push(SavedSection { y: sy, block_light, sky_light });
            }
        }
        out
    }

    /// vanilla `ClientboundLightUpdatePacketData(pos, engine, skyFilter, blockFilter)`; `None`
    /// filters = all sections (chunk packets). Filter bits use light-section indices.
    pub fn packet_data(&self, pos: ChunkPos, sky_filter: Option<&[u64]>, block_filter: Option<&[u64]>) -> LightPacketData {
        let mut p = LightPacketData::default();
        for i in 0..self.light_section_count() {
            let sy = self.min_light_section() + i as i32;
            if sky_filter.is_none_or(|f| bit_get(f, i))
                && let Some(d) = self.data_layer(LightLayer::Sky, pos.x, sy, pos.z)
            {
                if d.is_empty() {
                    bit_set(&mut p.empty_sky_y_mask, i);
                } else {
                    bit_set(&mut p.sky_y_mask, i);
                    p.sky_updates.push(d.to_bytes().to_vec());
                }
            }
            if block_filter.is_none_or(|f| bit_get(f, i))
                && let Some(d) = self.data_layer(LightLayer::Block, pos.x, sy, pos.z)
            {
                if d.is_empty() {
                    bit_set(&mut p.empty_block_y_mask, i);
                } else {
                    bit_set(&mut p.block_y_mask, i);
                    p.block_updates.push(d.to_bytes().to_vec());
                }
            }
        }
        p
    }

    /// Group affected sections of both layers by chunk into vanilla `ChunkHolder` change
    /// filters (bit = light-section index), for `ClientboundLightUpdatePacket`s. Sections
    /// outside the light range are dropped like `ChunkHolder.sectionLightChanged`.
    pub fn take_changed_filters(&mut self) -> Vec<(ChunkPos, Vec<u64>, Vec<u64>)> {
        let mut map: std::collections::BTreeMap<(i32, i32), (Vec<u64>, Vec<u64>)> = Default::default();
        let (min, max) = (self.min_light_section(), self.max_light_section());
        for (li, l) in [LightLayer::Sky, LightLayer::Block].into_iter().enumerate() {
            for (cx, sy, cz) in self.take_affected_sections(l) {
                // vanilla: `chunkY > maxLightSection` is the bound (inclusive of max)
                if sy < min || sy > max {
                    continue;
                }
                let e = map.entry((cx, cz)).or_default();
                let words = if li == 0 { &mut e.0 } else { &mut e.1 };
                bit_set(words, (sy - min) as usize);
            }
        }
        map.into_iter().map(|((x, z), (s, b))| (ChunkPos::new(x, z), s, b)).collect()
    }
}
