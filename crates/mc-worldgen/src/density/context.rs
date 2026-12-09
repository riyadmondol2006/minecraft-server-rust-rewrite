//! vanilla: `SamplerContext` — per-generation-task mutable state for sampling: cache cells for
//! `minecraft:cache` nodes (one volume buffer + one point value each) and a buffer pool.

use crate::mth::block_pos_as_long;
use crate::volume::DensityVolume;

#[derive(Default)]
pub(crate) struct CacheCell {
    pub volume: Option<DensityVolume>,
    pub buffer: Vec<f32>,
    pub value_key: i64,
    pub value: f32,
}

impl CacheCell {
    fn new() -> Self {
        CacheCell { volume: None, buffer: Vec::new(), value_key: 0, value: f32::NAN }
    }
}

/// A sampler bound into the sampling context (vanilla `ContextBoundSampler` user field such as
/// `Beardifier.CONTEXT_KEY`); the structure module implements it for the beardifier. Same trait
/// as `crate::hooks::ContextSampler`, so `StructureHooks::beardifier` results plug in directly.
pub use crate::hooks::ContextSampler;

// Scratch buffers outlive a chunk on their thread, so the next chunk's samplers reuse them instead
// of allocating and zero-filling ~400 KB volumes again (contents are unspecified either way).
const POOL_KEEP_BUFFERS: usize = 64;
const POOL_KEEP_FLOATS: usize = 1 << 22;
thread_local! {
    static THREAD_POOL: std::cell::RefCell<Vec<Vec<f32>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn take_thread_pool() -> Vec<Vec<f32>> {
    THREAD_POOL.try_with(|p| std::mem::take(&mut *p.borrow_mut())).unwrap_or_default()
}

/// Per-task sampling state. Not shared between threads; create one per chunk task.
pub struct SamplerContext {
    cells: Option<Vec<CacheCell>>,
    pool: Vec<Vec<f32>>,
    /// vanilla `Beardifier.CONTEXT_KEY` field; `None` = `Beardifier.EMPTY` (the node's fallback).
    pub beardifier: Option<std::sync::Arc<dyn ContextSampler>>,
    /// Set while `Program::sample_volume_tiled` evaluates one slab (see there).
    pub(crate) tile: Option<Box<super::sampler::TileState>>,
}

impl SamplerContext {
    /// `SamplerContext.builder().enableCaches().build()`.
    pub fn new_cached() -> Self {
        SamplerContext { cells: Some(Vec::new()), pool: take_thread_pool(), beardifier: None, tile: None }
    }
    /// `SamplerContext.EMPTY_UNCACHED`.
    pub fn new_uncached() -> Self {
        SamplerContext { cells: None, pool: take_thread_pool(), beardifier: None, tile: None }
    }

    /// Acquire a scratch buffer of exactly `size` elements (contents unspecified but initialized).
    #[inline]
    pub fn acquire(&mut self, size: usize) -> Vec<f32> {
        // a pooled buffer of exactly this length needs neither truncation nor zero-filling
        if let Some(i) = self.pool.iter().rposition(|v| v.len() == size) {
            return self.pool.swap_remove(i);
        }
        match self.pool.pop() {
            // Every sampler fully writes its output before reading it (as in vanilla, whose pooled
            // buffers are not cleared either), so stale contents are never observed.
            Some(mut v) => {
                if v.len() >= size {
                    v.truncate(size);
                } else {
                    v.resize(size, 0.0);
                }
                v
            }
            None => vec![0.0; size],
        }
    }
    #[inline]
    pub fn release(&mut self, v: Vec<f32>) {
        if self.pool.len() < 256 {
            self.pool.push(v);
        }
    }

    #[inline]
    pub(crate) fn caches_enabled(&self) -> bool {
        self.cells.is_some()
    }

    #[inline]
    pub(crate) fn cell(&mut self, id: u32) -> &mut CacheCell {
        let cells = self.cells.as_mut().expect("caches enabled");
        let id = id as usize;
        if id >= cells.len() {
            let new_len = crate::mth::round_toward(id as i32 + 1, 16) as usize;
            cells.resize_with(new_len, CacheCell::new);
        }
        &mut cells[id]
    }

    /// Every cache cell's volume and buffer bits (tests compare evaluation paths with it).
    #[doc(hidden)]
    pub fn cache_fingerprint(&self) -> Vec<(Option<DensityVolume>, Vec<u32>)> {
        self.cells
            .iter()
            .flatten()
            .map(|c| (c.volume, if c.volume.is_some() { c.buffer.iter().map(|v| v.to_bits()).collect() } else { Vec::new() }))
            .collect()
    }

    /// The volume a cache cell currently holds.
    #[inline]
    pub(crate) fn cell_volume(&self, id: u32) -> Option<DensityVolume> {
        self.cells.as_ref().and_then(|c| c.get(id as usize)).and_then(|c| c.volume)
    }

    /// Point lookup part of `sampleValueCached`: `Ok(value)` on hit, `Err(key)` on miss.
    #[inline]
    pub(crate) fn cached_point(&mut self, id: u32, x: i32, y: i32, z: i32) -> Result<f32, i64> {
        let key = block_pos_as_long(x, y, z);
        let cell = self.cell(id);
        if cell.value_key == key && !cell.value.is_nan() {
            return Ok(cell.value);
        }
        if let Some(vol) = &cell.volume
            && let Some(i) = vol.index_of_block(x, y, z)
        {
            return Ok(cell.buffer[i]);
        }
        Err(key)
    }

    #[inline]
    pub(crate) fn store_point(&mut self, id: u32, key: i64, value: f32) {
        let cell = self.cell(id);
        cell.value_key = key;
        cell.value = value;
    }
}

impl Drop for SamplerContext {
    fn drop(&mut self) {
        let mut pool = std::mem::take(&mut self.pool);
        let _ = THREAD_POOL.try_with(|p| {
            let mut kept = p.borrow_mut();
            pool.append(&mut kept);
            pool.sort_unstable_by_key(|v| std::cmp::Reverse(v.len()));
            let mut floats = 0usize;
            pool.retain(|v| {
                floats += v.len();
                floats <= POOL_KEEP_FLOATS
            });
            pool.truncate(POOL_KEEP_BUFFERS);
            *kept = pool;
        });
    }
}
