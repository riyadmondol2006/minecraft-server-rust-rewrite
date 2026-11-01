//! `mcrs.toml`: engine-only tuning next to `server.properties` (spec: docs/mcrs-toml.md).
//! Missing keys mean "engine default"; unknown sections (e.g. `[skins]`) are ignored here.

use std::path::Path;

use serde::Deserialize;
use tracing::warn;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Threads {
    /// async network workers; 0 = number of CPU cores
    pub worker_threads: usize,
    /// world generation workers; 0 = cores - 1 (min 1)
    pub chunk_gen_threads: usize,
    /// region file write threads (chunk serialization + region writes)
    pub io_threads: usize,
    /// light engine workers (accepted; mcrs lights on the tick thread and uses the worker pool
    /// for large batches, so this has no effect)
    pub lighting_threads: usize,
}

impl Default for Threads {
    fn default() -> Self {
        Threads { worker_threads: 0, chunk_gen_threads: 0, io_threads: 2, lighting_threads: 0 }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Cache {
    /// chunks kept loaded after leaving every player's view
    pub chunk_cache_size: usize,
    /// open region file handles per storage (mc-anvil LRU, vanilla 256)
    pub region_cache_size: usize,
}

impl Default for Cache {
    fn default() -> Self {
        Cache { chunk_cache_size: 4096, region_cache_size: 256 }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Storage {
    /// deflate level 0-9 for chunk data (gzip/zlib region compression)
    pub compression_level: u32,
    /// zlib level for compressed packets, 1-9
    pub network_compression_level: u32,
}

impl Default for Storage {
    fn default() -> Self {
        Storage { compression_level: 6, network_compression_level: 6 }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Limits {
    /// max view/simulation distance accepted, 2-64 (vanilla clamps at 32)
    pub view_distance_cap: i32,
    /// largest radius (chunks) accepted by mcrs:pregen/start
    pub max_pregen_radius: i64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { view_distance_cap: 32, max_pregen_radius: 4000 }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MetricsCfg {
    pub enabled: bool,
}

impl Default for MetricsCfg {
    fn default() -> Self {
        MetricsCfg { enabled: true }
    }
}

/// New-world options vanilla's dedicated server has no property for.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct WorldCfg {
    /// vanilla `WorldOptions.generateBonusChest` for worlds created by mcrs (existing worlds use
    /// `world_gen_settings.dat`).
    pub bonus_chest: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct EngineConfig {
    pub threads: Threads,
    pub cache: Cache,
    pub storage: Storage,
    pub limits: Limits,
    pub metrics: MetricsCfg,
    pub world: WorldCfg,
}

impl EngineConfig {
    /// Load `mcrs.toml` (absent → defaults). Out-of-range values are clamped with a warning.
    pub fn load(dir: &Path) -> anyhow::Result<EngineConfig> {
        let path = dir.join("mcrs.toml");
        let mut c: EngineConfig = match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => EngineConfig::default(),
            Err(e) => return Err(e.into()),
        };
        let clamp = |name: &str, v: &mut i64, lo: i64, hi: i64| {
            if *v < lo || *v > hi {
                warn!("mcrs.toml: {name}={v} out of range {lo}..={hi}; clamping");
                *v = (*v).clamp(lo, hi);
            }
        };
        let mut v = c.limits.view_distance_cap as i64;
        clamp("limits.view-distance-cap", &mut v, 2, 64);
        c.limits.view_distance_cap = v as i32;
        clamp("limits.max-pregen-radius", &mut c.limits.max_pregen_radius, 0, 100_000);
        let mut l = c.storage.network_compression_level as i64;
        clamp("storage.network-compression-level", &mut l, 1, 9);
        c.storage.network_compression_level = l as u32;
        let mut cc = c.cache.chunk_cache_size as i64;
        clamp("cache.chunk-cache-size", &mut cc, 0, 1_000_000);
        c.cache.chunk_cache_size = cc as usize;
        Ok(c)
    }

    pub fn net_threads(&self, cores: usize) -> usize {
        if self.threads.worker_threads == 0 { cores } else { self.threads.worker_threads }.clamp(1, 256)
    }

    pub fn gen_threads(&self, cores: usize) -> usize {
        if self.threads.chunk_gen_threads == 0 { cores.saturating_sub(1).max(1) } else { self.threads.chunk_gen_threads }
            .clamp(1, 256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panel_spec_and_keeps_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mcrs.toml"),
            "[threads]\nchunk-gen-threads = 3\n[limits]\nview-distance-cap = 99\n[skins]\nenabled = true\n",
        )
        .unwrap();
        let c = EngineConfig::load(dir.path()).unwrap();
        assert_eq!(c.threads.chunk_gen_threads, 3);
        assert_eq!(c.limits.view_distance_cap, 64, "clamped to 2..=64");
        assert_eq!(c.limits.max_pregen_radius, 4000);
        assert!(c.metrics.enabled);
        assert_eq!(c.gen_threads(16), 3);
        let d = EngineConfig::load(tempfile::tempdir().unwrap().path()).unwrap();
        assert_eq!(d.gen_threads(16), 15);
        assert_eq!(d.limits.view_distance_cap, 32);
    }
}
