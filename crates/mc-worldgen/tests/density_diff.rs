//! Differential test of compiled density functions against vanilla's uncached samplers.
//! Requires `reference/generated` and dumps from `run/worldgen/run.sh density ...`
//! (skipped with a message when absent).

use std::path::Path;

use mc_registry::DirSource;
use mc_worldgen::density::SamplerContext;
use mc_worldgen::density::parse::Loader;
use mc_worldgen::settings::{NoiseGeneratorSettings, load_dimension};
use mc_worldgen::state::NoiseState;
use mc_worldgen::volume::DensityVolume;

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}
impl Reader<'_> {
    fn utf(&mut self) -> Option<String> {
        if self.p + 2 > self.b.len() {
            return None;
        }
        let n = u16::from_be_bytes([self.b[self.p], self.b[self.p + 1]]) as usize;
        self.p += 2;
        let s = String::from_utf8(self.b[self.p..self.p + n].to_vec()).unwrap();
        self.p += n;
        Some(s)
    }
    fn floats(&mut self) -> Vec<f32> {
        let n = i32::from_le_bytes(self.b[self.p..self.p + 4].try_into().unwrap()) as usize;
        self.p += 4;
        let v = (0..n).map(|i| f32::from_le_bytes(self.b[self.p + i * 4..self.p + i * 4 + 4].try_into().unwrap())).collect();
        self.p += n * 4;
        v
    }
}

fn check(dim: &str, seed: i64) {
    let dump = root().join(format!("run/worldgen/dumps/density_{}_{seed}.bin", dim.trim_start_matches("minecraft:")));
    let generated = root().join("reference/generated");
    if !dump.exists() || !generated.exists() {
        eprintln!("skipping: {} or reference data missing", dump.display());
        return;
    }
    let src = DirSource::new(generated);
    let loader = Loader::new(&src);
    let d = load_dimension(&loader, "minecraft:normal", dim).unwrap();
    let settings = NoiseGeneratorSettings::load(&loader, &d.settings_name).unwrap();
    let (state, _) = NoiseState::build(&settings, seed, |_| Ok(())).unwrap();
    let r = state.router;
    let mut names = vec![
        ("temperature", r.temperature),
        ("vegetation", r.vegetation),
        ("continents", r.continents),
        ("erosion", r.erosion),
        ("depth", r.depth),
        ("ridges", r.ridges),
        ("chunk_surface_level", r.chunk_surface_level),
        ("final_density", r.final_density),
    ];
    if let Some(a) = state.aquifer {
        names.extend([
            ("aquifer.barrier", a.barrier),
            ("aquifer.floodedness", a.floodedness),
            ("aquifer.spread", a.spread),
            ("aquifer.lava", a.lava),
            ("aquifer.exclusion", a.exclusion),
            ("aquifer.surface_level", a.surface_level),
        ]);
    }
    let pts =
        [[0, 0, 0], [5, 64, -9], [-100, -50, 300], [1234, 120, -5678], [-3, 200, 7], [17, -63, 33], [100000, 30, -250000], [-1, 70, -1]];
    let (min_y, h) = (settings.noise.min_y, settings.noise.height);
    let vols = [
        DensityVolume::unit(16, h, 16, 32, min_y, -48),
        DensityVolume::new(4, h / 4, 4, -64, min_y, 16, 4, 4, 4),
        DensityVolume::unit(5, 3, 6, -13, 37, 21),
        DensityVolume::new(2, 2, 2, 8, 0, 4, 4, 8, 4),
    ];
    let bytes = std::fs::read(&dump).unwrap();
    let mut rd = Reader { b: &bytes, p: 0 };
    let mut failures = Vec::new();
    let mut compared = 0usize;
    while let Some(name) = rd.utf() {
        compared += 1;
        let node = names.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("unknown {name}")).1;
        let pv = rd.floats();
        for (i, p) in pts.iter().enumerate() {
            let got = state.sample_uncached(node, p[0], p[1], p[2]);
            if got.to_bits() != pv[i].to_bits() {
                failures.push(format!("{dim} {name} point {p:?}: rust {got} java {}", pv[i]));
            }
        }
        for v in &vols {
            let jv = rd.floats();
            let mut out = vec![0f32; v.size()];
            let mut ctx = SamplerContext::new_uncached();
            state.program.sample_volume(&mut ctx, node, &mut out, v);
            let bad: Vec<usize> = (0..out.len()).filter(|&i| out[i].to_bits() != jv[i].to_bits()).collect();
            if !bad.is_empty() {
                let i = bad[0];
                failures.push(format!(
                    "{dim} {name} volume {v:?}: {} of {} differ, first #{i}: rust {} java {}",
                    bad.len(),
                    out.len(),
                    out[i],
                    jv[i]
                ));
            }
        }
    }
    assert_eq!(compared, names.len(), "every router/aquifer function must be compared");
    eprintln!("{dim}: compared {compared} functions (8 points + 4 volumes each)");
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn overworld_density_matches_vanilla() {
    check("minecraft:overworld", 12345);
}

#[test]
fn nether_density_matches_vanilla() {
    check("minecraft:the_nether", 12345);
}

#[test]
fn end_density_matches_vanilla() {
    check("minecraft:the_end", 12345);
}
