//! vanilla: `NoiseChunk` + `NoiseBasedChunkGenerator.doFill` (the noise half of the `terrain` step).

use mc_data::BlockState;
use mc_world::ChunkPos;

use crate::aquifer::{Aquifer, Blocks, FluidPicker, NoiseAquifer};
use crate::density::SamplerContext;
use crate::proto::{Hm, ProtoChunk};
use crate::random::PositionalRandomFactory;
use crate::settings::NoiseSettings;
use crate::state::NoiseState;
use crate::volume::DensityVolume;

/// Shared, immutable terrain configuration.
pub struct TerrainConfig {
    pub noise: NoiseSettings,
    pub default_block: BlockState,
    pub picker: FluidPicker,
    pub blocks: Blocks,
    /// Heightmap predicates (`blocks_motion_in_heightmap[_no_leaves]`).
    pub motion: crate::proto::HmPreds,
    pub aquifer_random: PositionalRandomFactory,
}

/// vanilla: `NoiseChunk` — per-chunk sampling context, volume and aquifer.
pub struct NoiseChunk {
    pub ctx: SamplerContext,
    pub volume: DensityVolume,
    pub aquifer: Aquifer,
}

impl NoiseChunk {
    /// vanilla: `NoiseBasedChunkGenerator.createNoiseChunk` (`Blender.empty()`; the generator puts
    /// the structure module's beardifier into `ctx.beardifier`, `Beardifier.EMPTY` when absent).
    pub fn new(state: &NoiseState, cfg: &TerrainConfig, pos: ChunkPos) -> NoiseChunk {
        let volume = DensityVolume::unit(16, cfg.noise.height, 16, pos.x * 16, cfg.noise.min_y, pos.z * 16);
        Self::with_volume(state, cfg, volume)
    }

    pub fn with_volume(state: &NoiseState, cfg: &TerrainConfig, volume: DensityVolume) -> NoiseChunk {
        let mut ctx = SamplerContext::new_cached();
        let aquifer = match state.aquifer {
            Some(nodes) => Aquifer::Noise(Box::new(NoiseAquifer::new(
                &state.program,
                &mut ctx,
                nodes,
                cfg.aquifer_random,
                &volume,
                cfg.picker,
                cfg.blocks,
            ))),
            None => Aquifer::Disabled(cfg.picker),
        };
        NoiseChunk { ctx, volume, aquifer }
    }

    /// vanilla: `NoiseBasedChunkGenerator.doFill`.
    pub fn fill(&mut self, state: &NoiseState, cfg: &TerrainConfig, chunk: &mut ProtoChunk) {
        chunk.create_heightmap_unprimed(Hm::OceanFloorWg);
        chunk.create_heightmap_unprimed(Hm::WorldSurfaceWg);
        let vol = self.volume;
        let prog = &*state.program;
        let mut density = self.ctx.acquire(vol.size());
        prog.sample_volume(&mut self.ctx, state.router.final_density, &mut density, &vol);
        for z in 0..vol.size_z {
            let bz = vol.block_z(z);
            for x in 0..vol.size_x {
                let bx = vol.block_x(x);
                for y in (0..vol.size_y).rev() {
                    let by = vol.block_y(y);
                    let d = density[vol.index_unchecked(x, y, z)];
                    let s = self
                        .aquifer
                        .compute_substance(prog, &mut self.ctx, bx, by, bz, d as f64)
                        .unwrap_or(cfg.default_block);
                    if s != BlockState::AIR {
                        chunk.set_raw(x, by, z, s);
                        chunk.heightmap_update(Hm::OceanFloorWg, x, by, z, s, &cfg.motion);
                        chunk.heightmap_update(Hm::WorldSurfaceWg, x, by, z, s, &cfg.motion);
                        if self.aquifer.should_schedule_fluid_update() && s.has_fluid() {
                            chunk.mark_post_processing(bx, by, bz);
                        }
                    }
                }
            }
        }
        self.ctx.release(density);
    }
}

/// vanilla: `NoiseBasedChunkGenerator.iterateNoiseColumn` for `getBaseHeight`.
pub fn base_height(state: &NoiseState, cfg: &TerrainConfig, x: i32, z: i32, opaque: impl Fn(BlockState) -> bool) -> Option<i32> {
    if cfg.noise.height <= 0 {
        return None;
    }
    let vol = DensityVolume::unit(1, cfg.noise.height, 1, x, cfg.noise.min_y, z);
    let mut nc = NoiseChunk::with_volume(state, cfg, vol);
    let prog = &*state.program;
    let mut density = nc.ctx.acquire(vol.size());
    prog.sample_volume(&mut nc.ctx, state.router.final_density, &mut density, &vol);
    for y in (0..vol.size_y).rev() {
        let d = density[vol.index_unchecked(0, y, 0)];
        let by = vol.block_y(y);
        let s = nc.aquifer.compute_substance(prog, &mut nc.ctx, x, by, z, d as f64).unwrap_or(cfg.default_block);
        if opaque(s) {
            return Some(by + 1);
        }
    }
    None
}
