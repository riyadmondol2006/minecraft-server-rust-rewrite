//! vanilla: `RandomState` — seed-dependent noise instances and compiled density samplers.

use std::sync::Arc;

use crate::density::compile::{CompileEnv, Compiler};
use crate::density::{DfArc, DfError, NodeId, NoiseRef, Program, SamplerContext};
use crate::random::{PositionalRandomFactory, RandomSource};
use crate::settings::NoiseGeneratorSettings;

#[derive(Clone, Copy, Debug)]
pub struct RouterNodes {
    pub temperature: NodeId,
    pub vegetation: NodeId,
    pub continents: NodeId,
    pub erosion: NodeId,
    pub depth: NodeId,
    pub ridges: NodeId,
    pub chunk_surface_level: NodeId,
    pub final_density: NodeId,
}

#[derive(Clone, Copy, Debug)]
pub struct AquiferNodes {
    pub barrier: NodeId,
    pub floodedness: NodeId,
    pub spread: NodeId,
    pub lava: NodeId,
    pub exclusion: NodeId,
    pub surface_level: NodeId,
}

/// `!state.getFluidState().isEmpty()` through a per-state table (the `mc_data` lookup compares
/// fluid names; this is on the per-block paths of terrain).
#[inline]
pub fn has_fluid(s: mc_data::BlockState) -> bool {
    static TABLE: std::sync::OnceLock<Box<[bool]>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| (0..mc_data::BlockState::COUNT).map(|i| mc_data::BlockState(i as u16).has_fluid()).collect());
    t.get(s.0 as usize).copied().unwrap_or(false)
}

/// Builder that compiles roots; vanilla compiles lazily, results are identical.
pub struct StateBuilder {
    pub compiler: Compiler,
    pub seed: i64,
    pub legacy: bool,
    pub random: PositionalRandomFactory,
}

impl StateBuilder {
    pub fn new(seed: i64, legacy: bool) -> Self {
        let random = RandomSource::new(legacy, seed).fork_positional();
        let compiler = Compiler::new(CompileEnv { seed, legacy_random: legacy, random });
        StateBuilder { compiler, seed, legacy, random }
    }
    pub fn sampler(&mut self, f: &DfArc) -> Result<NodeId, DfError> {
        self.compiler.sampler(f)
    }
    pub fn noise(&mut self, nr: &NoiseRef) -> Result<u32, DfError> {
        self.compiler.get_or_create_noise(nr)
    }
}

/// Immutable, thread-shareable compiled state for one dimension + seed.
pub struct NoiseState {
    pub seed: i64,
    pub legacy: bool,
    pub random: PositionalRandomFactory,
    pub program: Arc<Program>,
    pub router: RouterNodes,
    pub aquifer: Option<AquiferNodes>,
}

impl NoiseState {
    /// Compile router and aquifer functions; `extra` compiles additional roots (e.g. material
    /// rule density functions and noises) before freezing.
    pub fn build<T>(
        settings: &NoiseGeneratorSettings,
        seed: i64,
        extra: impl FnOnce(&mut StateBuilder) -> Result<T, DfError>,
    ) -> Result<(NoiseState, T), DfError> {
        let mut b = StateBuilder::new(seed, settings.legacy_random_source);
        let r = &settings.router;
        let router = RouterNodes {
            temperature: b.sampler(&r.temperature)?,
            vegetation: b.sampler(&r.vegetation)?,
            continents: b.sampler(&r.continents)?,
            erosion: b.sampler(&r.erosion)?,
            depth: b.sampler(&r.depth)?,
            ridges: b.sampler(&r.ridges)?,
            chunk_surface_level: b.sampler(&r.chunk_surface_level)?,
            final_density: b.sampler(&r.final_density)?,
        };
        let aquifer = match &settings.aquifers {
            None => None,
            Some(a) => Some(AquiferNodes {
                barrier: b.sampler(&a.barrier)?,
                floodedness: b.sampler(&a.floodedness)?,
                spread: b.sampler(&a.spread)?,
                lava: b.sampler(&a.lava)?,
                exclusion: b.sampler(&a.exclusion)?,
                surface_level: b.sampler(&a.surface_level)?,
            }),
        };
        let t = extra(&mut b)?;
        let state = NoiseState { seed, legacy: b.legacy, random: b.random, program: Arc::new(b.compiler.program), router, aquifer };
        Ok((state, t))
    }

    /// vanilla: `RandomState.sampleBlockValueUncached`.
    pub fn sample_uncached(&self, node: NodeId, x: i32, y: i32, z: i32) -> f32 {
        let mut ctx = SamplerContext::new_uncached();
        self.program.sample_value(&mut ctx, node, x, y, z)
    }
}
