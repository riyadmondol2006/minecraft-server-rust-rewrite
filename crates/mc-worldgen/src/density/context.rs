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

/// Per-task sampling state. Not shared between threads; create one per chunk task.
pub struct SamplerContext {
    cells: Option<Vec<CacheCell>>,
    pool: Vec<Vec<f32>>,
    /// vanilla `Beardifier.CONTEXT_KEY` field; `None` = `Beardifier.EMPTY` (the node's fallback).
    pub beardifier: Option<std::sync::Arc<dyn ContextSampler>>,
}

impl SamplerContext {
    /// `SamplerContext.builder().enableCaches().build()`.
    pub fn new_cached() -> Self {
        SamplerContext { cells: Some(Vec::new()), pool: Vec::new(), beardifier: None }
    }
    /// `SamplerContext.EMPTY_UNCACHED`.
    pub fn new_uncached() -> Self {
        SamplerContext { cells: None, pool: Vec::new(), beardifier: None }
    }

    /// Acquire a scratch buffer of exactly `size` elements (contents unspecified but initialized).
    #[inline]
    pub fn acquire(&mut self, size: usize) -> Vec<f32> {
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
