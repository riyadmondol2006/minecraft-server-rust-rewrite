//! `Program::sample_volume_tiled` equals `sample_volume`: same output bits and the same cache
//! cell state afterwards, for every node of every dimension's compiled graph, over a chunk
//! volume and a narrowed one, starting from an empty context and from one where the chunk's
//! final density was already sampled.
use std::path::Path;

use mc_registry::DirSource;
use mc_worldgen::NoiseChunkGenerator;
use mc_worldgen::density::SamplerContext;
use mc_worldgen::volume::DensityVolume;

#[test]
fn tiled_volume_sampling_matches_untiled() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
    if !root.join("data/minecraft/worldgen").exists() {
        eprintln!("skipping: reference/generated missing");
        return;
    }
    let src = DirSource::new(&root);
    for (dim, chunks) in
        [("minecraft:overworld", &[(0, 0), (-7, 12)][..]), ("minecraft:the_nether", &[(3, -2)][..]), ("minecraft:the_end", &[(60, 2)][..])]
    {
        let g = NoiseChunkGenerator::new(&src, dim, 12345, |_| Some(0)).expect("generator");
        let core = &*g.core;
        let prog = &*core.state.program;
        let n = prog.nodes.len() as u32;
        let mut tiled_used = 0;
        for &(cx, cz) in chunks {
            let full = DensityVolume::unit(16, core.dim_height, 16, cx * 16, core.dim_min_y, cz * 16);
            let narrow = DensityVolume::unit(16, (core.dim_height / 2 / 16) * 16, 16, cx * 16, core.dim_min_y, cz * 16);
            for vol in [full, narrow] {
                for warm in [false, true] {
                    for node in 0..n {
                        let mut a = SamplerContext::new_cached();
                        let mut b = SamplerContext::new_cached();
                        if warm {
                            let mut t = vec![0f32; full.size()];
                            prog.sample_volume(&mut a, core.state.router.final_density, &mut t, &full);
                            prog.sample_volume(&mut b, core.state.router.final_density, &mut t, &full);
                        }
                        let mut oa = vec![0f32; vol.size()];
                        let mut ob = vec![0f32; vol.size()];
                        prog.sample_volume(&mut a, node, &mut oa, &vol);
                        if prog.tiling_applies_for(&b, node, &vol) {
                            tiled_used += 1;
                        }
                        prog.sample_volume_tiled(&mut b, node, &mut ob, &vol);
                        assert!(oa.iter().zip(&ob).all(|(x, y)| x.to_bits() == y.to_bits()), "{dim} node {node} output differs");
                        let (fa, fb) = (a.cache_fingerprint(), b.cache_fingerprint());
                        let len = fa.len().max(fb.len());
                        for i in 0..len {
                            let ea = fa.get(i).cloned().unwrap_or((None, Vec::new()));
                            let eb = fb.get(i).cloned().unwrap_or((None, Vec::new()));
                            assert!(ea == eb, "{dim} node {node}: cache cell {i} differs after tiled sampling");
                        }
                    }
                }
            }
        }
        eprintln!("{dim}: {tiled_used} tiled evaluations");
        assert!(tiled_used > 0);
        let full = DensityVolume::unit(16, core.dim_height, 16, 0, core.dim_min_y, 0);
        if dim == "minecraft:overworld" {
            assert!(
                prog.tiling_applies_for(&SamplerContext::new_cached(), core.state.router.final_density, &full),
                "overworld final density must tile"
            );
        }
    }
}
