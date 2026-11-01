//! Biome lookups for structure generation with vanilla's sampler-context semantics.
//!
//! vanilla `createStructures` builds one `Climate.Sampler` over a cache-enabled
//! `SamplerContext` per chunk and shares it between the point resolver (`isValidBiome`,
//! `getBiomesWithin`) and the per-column volume resolver (`couldStructureExistInColumn`). Cache
//! cells may answer later point queries from a column's volume buffer, so the exact sequence of
//! samples is reproduced here on one context.

use crate::biome::BiomeSource;
use crate::climate::target;
use crate::density::SamplerContext;
use crate::generator::GeneratorCore;
use crate::mth;
use crate::volume::DensityVolume;

/// vanilla: a `Climate.Sampler` bound to one cache-enabled `SamplerContext`.
pub struct ClimateCtx {
    pub ctx: SamplerContext,
}

impl Default for ClimateCtx {
    fn default() -> Self {
        Self::new()
    }
}

impl ClimateCtx {
    /// `SamplerContext.builder().enableCaches().build()`.
    pub fn new() -> Self {
        ClimateCtx { ctx: SamplerContext::new_cached() }
    }

    /// vanilla: `TheEndBiomeSource.getNoiseBiome` through this context.
    fn end_biome(&mut self, core: &GeneratorCore, qx: i32, qy: i32, qz: i32) -> u16 {
        let BiomeSource::TheEnd { end, highlands, midlands, islands, barrens } = core.biome_source else { unreachable!() };
        let bx = mth::quart_to_block(qx);
        let by = mth::quart_to_block(qy);
        let bz = mth::quart_to_block(qz);
        let cx = (bx >> 4) as i64;
        let cz = (bz >> 4) as i64;
        if cx * cx + cz * cz <= 4096 {
            return end;
        }
        let wx = ((bx >> 4) * 2 + 1) * 8;
        let wz = ((bz >> 4) * 2 + 1) * 8;
        let h = core.state.program.sample_value(&mut self.ctx, core.state.router.erosion, wx, by, wz) as f64;
        if h > 0.25 {
            highlands
        } else if h >= -0.0625 {
            midlands
        } else if h < -0.21875 {
            islands
        } else {
            barrens
        }
    }

    /// vanilla: `biomeSource.createResolver(sampler).getNoiseBiome(qx, qy, qz)`.
    pub fn point(&mut self, core: &GeneratorCore, qx: i32, qy: i32, qz: i32) -> u16 {
        match &core.biome_source {
            BiomeSource::MultiNoise(list) => {
                let (bx, by, bz) = (qx << 2, qy << 2, qz << 2);
                let r = &core.state.router;
                let p = &*core.state.program;
                let mut v = [0f32; 6];
                for (i, n) in [r.temperature, r.vegetation, r.continents, r.erosion, r.depth, r.ridges].into_iter().enumerate() {
                    v[i] = p.sample_value(&mut self.ctx, n, bx, by, bz);
                }
                list.find(&target(v[0], v[1], v[2], v[3], v[4], v[5]))
            }
            BiomeSource::TheEnd { .. } => self.end_biome(core, qx, qy, qz),
            BiomeSource::Fixed(b) => *b,
        }
    }

    /// vanilla: `couldStructureExistInColumn` — `createResolverForChunk(sampler, qx, minQY, qz, 1,
    /// n, 1)` then a lazy bottom-up scan until `valid` holds.
    pub fn column_any(
        &mut self,
        core: &GeneratorCore,
        qx: i32,
        min_qy: i32,
        max_qy: i32,
        qz: i32,
        mut valid: impl FnMut(u16) -> bool,
    ) -> bool {
        match &core.biome_source {
            BiomeSource::MultiNoise(list) => {
                let n = max_qy - min_qy + 1;
                if n <= 0 {
                    return false;
                }
                let vol = DensityVolume::new(1, n, 1, qx << 2, min_qy << 2, qz << 2, 4, 4, 4);
                let r = &core.state.router;
                let p = &*core.state.program;
                let mut bufs: [Vec<f32>; 6] = Default::default();
                for (i, node) in [r.temperature, r.vegetation, r.continents, r.erosion, r.depth, r.ridges].into_iter().enumerate() {
                    let mut b = vec![0f32; vol.size()];
                    p.sample_volume(&mut self.ctx, node, &mut b, &vol);
                    bufs[i] = b;
                }
                for qy in min_qy..=max_qy {
                    let i = vol.index_unchecked(0, qy - min_qy, 0);
                    let b = list.find(&target(bufs[0][i], bufs[1][i], bufs[2][i], bufs[3][i], bufs[4][i], bufs[5][i]));
                    if valid(b) {
                        return true;
                    }
                }
                false
            }
            _ => {
                for qy in min_qy..=max_qy {
                    if valid(self.point(core, qx, qy, qz)) {
                        return true;
                    }
                }
                false
            }
        }
    }
}

/// vanilla: `BiomeSource.findBiomeHorizontal(x, y, z, radius, 1, allowed, random, false, randomState)`
/// with a fresh caching resolver (point queries only, so equal to uncached sampling).
pub fn find_biome_horizontal(
    core: &GeneratorCore,
    origin_x: i32,
    origin_y: i32,
    origin_z: i32,
    search_radius: i32,
    allowed: impl Fn(u16) -> bool,
    random: &mut dyn super::rand::Rng,
) -> Option<(i32, i32, i32)> {
    let ncx = origin_x >> 2;
    let ncz = origin_z >> 2;
    let radius = search_radius >> 2;
    let ny = origin_y >> 2;
    let mut climate = ClimateCtx::new();
    let mut result = None;
    let mut found = 0;
    let r = radius;
    for z in -r..=r {
        for x in -r..=r {
            let nx = ncx + x;
            let nz = ncz + z;
            let b = climate.point(core, nx, ny, nz);
            if allowed(b) {
                if result.is_none() || random.next_int_bound(found + 1) == 0 {
                    result = Some((nx << 2, origin_y, nz << 2));
                }
                found += 1;
            }
        }
    }
    result
}
