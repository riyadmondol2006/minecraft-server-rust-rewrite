//! World spawn and bonus chest for new worlds, run on the server's own chunks:
//!
//! * vanilla `MinecraftServer.setInitialSpawn`: mc-worldgen's port (`spawn::initial_spawn`:
//!   `NoiseSpawnFinder` origin + the 11x11 `PlayerSpawnFinder.getSpawnPosInChunk` spiral) over a
//!   [`SpawnLevel`] that makes chunks full through the normal pipeline, synchronously, like
//!   vanilla's spawn preparation (the chunks it inspects are the world's own).
//! * vanilla `BonusChestFeature.place` (mc-worldgen `place_bonus_chest`) at the spawn with the
//!   level random, once the spawn chunk is ready (`world_gen_settings.dat` `bonus_chest`, or
//!   `mcrs.toml` `[world] bonus-chest` for new worlds — dedicated servers have no property).

use std::time::{Duration, Instant};

use mc_data::BlockState;
use mc_nbt::Tag;
use mc_protocol::types::BlockPos;
use mc_world::{ChunkPos, HeightmapType};
use mc_worldgen::proto::Hm;

use crate::game::Game;
use crate::game::ctx::Ctx;

/// Forced-ticket id used while searching the spawn.
const SPAWN_TICKET: u32 = u32::MAX - 1;

fn world_type(hm: Hm) -> HeightmapType {
    hm.world_type()
}

/// Block entity types implementing vanilla `RandomizableContainer`.
fn randomizable(id: &str) -> bool {
    matches!(
        id,
        "minecraft:chest"
            | "minecraft:trapped_chest"
            | "minecraft:barrel"
            | "minecraft:shulker_box"
            | "minecraft:dispenser"
            | "minecraft:dropper"
            | "minecraft:hopper"
            | "minecraft:decorated_pot"
            | "minecraft:crafter"
    )
}

struct CtxBonusLevel<'c, 'a> {
    ctx: &'c mut Ctx<'a>,
}

impl mc_worldgen::feature::f_bonus::BonusChestLevel for CtxBonusLevel<'_, '_> {
    fn height(&mut self, hm: Hm, x: i32, z: i32) -> i32 {
        let min_y = self.ctx.level.dim.min_y;
        self.ctx
            .level
            .chunks
            .get(&ChunkPos::new(x >> 4, z >> 4))
            .and_then(|c| {
                c.data.chunk.heightmap(world_type(hm)).map(|h| min_y + h.get_relative((x & 15) as usize, (z & 15) as usize) as i32)
            })
            .unwrap_or(min_y)
    }
    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.ctx.block_state(BlockPos::new(x, y, z))
    }
    fn set_block(&mut self, x: i32, y: i32, z: i32, s: BlockState, flags: i32) -> bool {
        self.ctx.set_block(BlockPos::new(x, y, z), s, flags)
    }
    fn set_loot_table(&mut self, x: i32, y: i32, z: i32, table: &str, seed: i64) -> bool {
        match self.ctx.level.block_entity_mut(BlockPos::new(x, y, z)) {
            Some(be) if randomizable(be.type_name()) => {
                be.raw.insert("LootTable".into(), Tag::String(table.into()));
                be.raw.insert("LootTableSeed".into(), Tag::Long(seed));
                self.ctx.level.mark_dirty(ChunkPos::new(x >> 4, z >> 4));
                true
            }
            _ => false,
        }
    }
    fn has_container(&mut self, x: i32, y: i32, z: i32) -> bool {
        self.ctx.level.block_entity(BlockPos::new(x, y, z)).is_some_and(|be| randomizable(be.type_name()))
    }
}

/// Place the bonus chest once the spawn chunk is ticking-ready.
pub fn try_place(g: &mut Game) {
    let (sx, sy, sz) = g.world.spawn;
    let cp = ChunkPos::new(sx >> 4, sz >> 4);
    if g.levels.is_empty() || !g.levels[0].is_sendable(cp) {
        return;
    }
    g.bonus_chest_pending = false;
    let mut ctx = g.ctx(0);
    // vanilla: feature.place(level, generator, level.getRandom(), spawn)
    let mut random = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    let placed = {
        let mut lvl = CtxBonusLevel { ctx: &mut ctx };
        mc_worldgen::feature::f_bonus::place_bonus_chest(&mut lvl, &mut random, (sx, sy, sz))
    };
    ctx.level.random = random;
    if placed {
        tracing::info!("Placed the bonus chest near the world spawn");
    } else {
        tracing::warn!("no place for the bonus chest in the spawn chunk {cp}");
    }
}

/// [`mc_worldgen::spawn::SpawnLevel`] over the overworld: chunks become full on demand (the
/// pipeline runs synchronously; startup only).
struct PipelineSpawnLevel<'g> {
    g: &'g mut Game,
    deadline: Instant,
    failed: bool,
}

impl PipelineSpawnLevel<'_> {
    fn ensure_full(&mut self, cp: ChunkPos) -> bool {
        if self.g.levels[0].is_loaded(cp) {
            return true;
        }
        if self.failed {
            return false;
        }
        self.g.levels[0].force_area(SPAWN_TICKET, cp.x, cp.z, cp.x, cp.z);
        while !self.g.levels[0].is_loaded(cp) {
            if Instant::now() > self.deadline || self.g.levels[0].pipeline.failed.contains(&cp) {
                tracing::error!("spawn search: chunk {cp} did not become full; using the best position found so far");
                self.failed = true;
                return false;
            }
            self.g.tick += 1;
            self.g.chunk_tick();
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

impl mc_worldgen::spawn::SpawnLevel for PipelineSpawnLevel<'_> {
    fn min_y(&self) -> i32 {
        self.g.levels[0].dim.min_y
    }
    fn has_ceiling(&self) -> bool {
        self.g.levels[0].dim.has_ceiling
    }
    fn spawn_height(&self) -> i32 {
        // vanilla ChunkGenerator.getSpawnHeight (noise generators do not override it)
        64
    }
    fn chunk_height(&mut self, hm: Hm, x: i32, z: i32) -> i32 {
        let cp = ChunkPos::new(x >> 4, z >> 4);
        let min_y = self.min_y();
        if !self.ensure_full(cp) {
            return min_y - 1;
        }
        self.g.levels[0]
            .chunks
            .get(&cp)
            .and_then(|c| {
                c.data.chunk.heightmap(world_type(hm)).map(|h| min_y + h.get_relative((x & 15) as usize, (z & 15) as usize) as i32 - 1)
            })
            .unwrap_or(min_y - 1)
    }
    fn block(&mut self, x: i32, y: i32, z: i32) -> BlockState {
        let cp = ChunkPos::new(x >> 4, z >> 4);
        if !self.ensure_full(cp) {
            return BlockState::AIR;
        }
        self.g.levels[0].get_block(x, y, z).unwrap_or(BlockState::AIR)
    }
}

/// vanilla `setInitialSpawn` for a new world on the overworld's pipeline. `None` for generators
/// without a noise router (superflat: the caller keeps its column search).
pub fn initial_spawn(g: &mut Game) -> Option<(i32, i32, i32)> {
    let noise = g.levels.first()?.wg.noise.clone()?;
    let started = Instant::now();
    let origin = noise.spawn_origin();
    let spawn = {
        let mut lvl = PipelineSpawnLevel { g, deadline: Instant::now() + Duration::from_secs(300), failed: false };
        mc_worldgen::spawn::initial_spawn(origin, &mut lvl)
    };
    g.levels[0].unforce_area(SPAWN_TICKET);
    tracing::info!("Spawn search: origin chunk {origin}, spawn {spawn:?} ({:.1}s)", started.elapsed().as_secs_f64());
    Some(spawn)
}
