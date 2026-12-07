//! Mirror mode: the engine as a propagation core for an external owner of vanilla's section
//! storage (e.g. a running vanilla server whose `LayerLightSectionStorage` stays authoritative).
//!
//! The owner keeps vanilla's bookkeeping (section states, queued/retained data, `toRemove`,
//! `markNewInconsistencies`, `swapSectionMap`) and pushes the resulting storage *state* here:
//! stored layers ([`LevelLight::mirror_set_layer`]), `columnsWithSources`, sky `topSections` and
//! `currentLowestY`, and each chunk's `ChunkSkyLightSources`. [`LevelLight::mirror_propagate`]
//! then runs the first half of vanilla `LightEngine.runLightUpdates` (`checkNode` in the
//! owner's iteration order, then the decrease and increase queues, including entries the owner
//! queued before) and [`LevelLight::mirror_take_changes`] reports which layers it wrote and
//! which sections `setStoredLevel` marked as affected. None of the bookkeeping methods
//! (`update_section_status`, `queue_section_data`, ...) may be mixed with mirror calls.

use mc_data::BlockState;

use super::{Column, LevelLight, LightChunkGetter, LightLayer, column_key, section_key};
use crate::layer::DataLayer;
use crate::props::LightTable;
use crate::sources::SkyLightSources;

/// What one [`LevelLight::mirror_propagate`] changed in a layer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorChanges {
    /// Section keys (vanilla `SectionPos.asLong`) whose layer was written by `setStoredLevel`.
    pub written: Vec<i64>,
    /// vanilla `sectionsAffectedByLightUpdates` added by those writes (`aroundAndAtBlockPos`).
    pub affected: Vec<i64>,
}

/// Bit of the section itself in a 27-bit affected mask (`(dx+1)*9 + (dy+1)*3 + (dz+1)`).
const CENTER_BIT: u32 = 1 << 13;

impl LevelLight {
    /// An engine whose block-state ids index `table` (e.g. a table built from a running
    /// server's own block-state registry). `bedrock` is what absent chunks read as, `air` the
    /// state of `FLAG_FROM_EMPTY_SHAPE` queue entries.
    pub fn with_table(min_y: i32, height: u32, has_sky: bool, table: &'static LightTable, bedrock: BlockState, air: BlockState) -> Self {
        let mut light = LevelLight::new(min_y, height, has_sky);
        light.t = table;
        light.bedrock = *table.get(bedrock);
        light.air = *table.get(air);
        light
    }

    /// Set or remove the stored layer of a section (vanilla `updatingSectionData`).
    pub fn mirror_set_layer(&mut self, l: LightLayer, cx: i32, sy: i32, cz: i32, layer: Option<DataLayer>) {
        if l == LightLayer::Sky && !self.has_sky {
            return;
        }
        let Some(i) = self.light_index(sy) else { return };
        match layer {
            Some(d) => self.col_or_insert(cx, cz).layers[l as usize][i] = Some(d),
            None => {
                if let Some(c) = self.col_mut(cx, cz) {
                    c.layers[l as usize][i] = None;
                }
                self.mirror_drop_if_unused(cx, cz);
            }
        }
    }

    /// The stored layer of a section, if any.
    pub fn mirror_layer(&self, l: LightLayer, cx: i32, sy: i32, cz: i32) -> Option<&DataLayer> {
        self.layer(l, cx, sy, cz)
    }

    /// vanilla `columnsWithSources` (one flag for both layers; vanilla keeps equal copies).
    pub fn mirror_set_light_on(&mut self, cx: i32, cz: i32, on: bool) {
        self.set_light_on(cx, cz, on);
        if !on {
            self.mirror_drop_if_unused(cx, cz);
        }
    }

    /// vanilla `SkyDataLayerStorageMap.topSections` entry of a column (`None` = no entry, the
    /// map's default `currentLowestY` applies).
    pub fn mirror_set_sky_top(&mut self, cx: i32, cz: i32, top: Option<i32>) {
        match top {
            Some(t) => self.col_or_insert(cx, cz).sky_top = Some(t),
            None => {
                if let Some(c) = self.col_mut(cx, cz) {
                    c.sky_top = None;
                }
                self.mirror_drop_if_unused(cx, cz);
            }
        }
    }

    /// vanilla `SkyDataLayerStorageMap.currentLowestY`.
    pub fn mirror_set_lowest_y(&mut self, y: i32) {
        self.current_lowest_y = y;
    }

    /// The chunk's `ChunkSkyLightSources` (`None` = forget them).
    pub fn mirror_set_sources(&mut self, cx: i32, cz: i32, sources: Option<SkyLightSources>) {
        match sources {
            Some(s) => self.col_or_insert(cx, cz).sources = Some(Box::new(s)),
            None => {
                if let Some(c) = self.col_mut(cx, cz) {
                    c.sources = None;
                }
                self.mirror_drop_if_unused(cx, cz);
            }
        }
    }

    /// Mutable access to a chunk's mirrored sources.
    pub fn mirror_sources_mut(&mut self, cx: i32, cz: i32) -> Option<&mut SkyLightSources> {
        self.col_mut(cx, cz).and_then(|c| c.sources.as_deref_mut())
    }

    /// First half of vanilla `LightEngine.runLightUpdates` for one layer: `checkNode` for each
    /// of `nodes` (in the given order — vanilla iterates its `blockNodesToCheck` hash set),
    /// then the decrease and increase queues, which start with `decrease` / `increase` (entries
    /// queued before the run, e.g. by `propagateLightSources`). Returns the number of processed
    /// queue entries, like vanilla.
    pub fn mirror_propagate<G: LightChunkGetter + ?Sized>(
        &mut self,
        l: LightLayer,
        decrease: &[(i64, u64)],
        increase: &[(i64, u64)],
        nodes: &[i64],
        getter: &G,
    ) -> usize {
        if l == LightLayer::Sky && !self.has_sky {
            return 0;
        }
        let li = l as usize;
        self.decrease[li].clear();
        self.increase[li].clear();
        self.decrease[li].extend(decrease.iter().copied());
        self.increase[li].extend(increase.iter().copied());
        self.propagate_changes(l, nodes, getter)
    }

    /// Drain the sections written and marked affected since the last call (one layer).
    pub fn mirror_take_changes(&mut self, l: LightLayer) -> MirrorChanges {
        let li = l as usize;
        let keys = std::mem::take(&mut self.g[li].dirty_cols);
        let min = self.min_light_section();
        let mut out = MirrorChanges::default();
        let mut affected = crate::hash::Set::default();
        for key in keys {
            let Some(c) = self.cols.get_mut(key) else { continue };
            if !c.dirty[li] {
                continue;
            }
            c.dirty[li] = false;
            let (cx, cz) = (key as i32, (key >> 32) as i32);
            for (i, m) in c.affected[li].iter_mut().enumerate() {
                let mut mask = std::mem::take(m);
                if mask == 0 {
                    continue;
                }
                let sy = min + i as i32;
                if mask & CENTER_BIT != 0 {
                    out.written.push(section_key(cx, sy, cz));
                }
                while mask != 0 {
                    let b = mask.trailing_zeros() as i32;
                    mask &= mask - 1;
                    affected.insert(section_key(cx + b / 9 - 1, sy + (b / 3) % 3 - 1, cz + b % 3 - 1));
                }
            }
        }
        out.affected = affected.into_iter().collect();
        out.written.sort_unstable();
        out.affected.sort_unstable();
        out
    }

    /// Drop a column that no longer holds any mirrored state.
    pub fn mirror_drop_if_unused(&mut self, cx: i32, cz: i32) {
        let key = column_key(cx, cz);
        if self.cols.get(key).is_some_and(Column::is_unused) {
            self.cols.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_world::{Chunk, ChunkPos};

    use super::*;
    use crate::props;

    fn st(s: &str) -> BlockState {
        BlockState::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    /// A small world lit by the normal engine, then mirrored state-by-state into a second
    /// engine: the same torch placement must give identical layers and affected sections.
    #[test]
    fn mirror_propagation_matches_the_owning_engine() {
        let mut chunks = std::collections::HashMap::new();
        for cx in -1..=1 {
            for cz in -1..=1 {
                let mut c = Chunk::new(ChunkPos::new(cx, cz), 0, 64, 0);
                for x in 0..16 {
                    for z in 0..16 {
                        for y in 0..20 {
                            c.set_block(x, y, z, st("minecraft:stone"));
                        }
                    }
                }
                chunks.insert(c.pos, c);
            }
        }
        let mut owner = LevelLight::new(0, 64, true);
        let list: Vec<(&Chunk, bool)> = chunks.values().map(|c| (c, false)).collect();
        owner.initialize_light(&list, &chunks);
        let positions: Vec<(ChunkPos, bool)> = chunks.keys().map(|&p| (p, false)).collect();
        owner.light_chunks(&positions, &chunks);
        let _ = owner.take_changed_filters();

        let mut mirror = LevelLight::with_table(0, 64, true, props::table(), st("minecraft:bedrock"), BlockState::AIR);
        for (&pos, c) in &chunks {
            for l in [LightLayer::Block, LightLayer::Sky] {
                for sy in owner.min_light_section()..owner.max_light_section() {
                    mirror.mirror_set_layer(l, pos.x, sy, pos.z, owner.mirror_layer(l, pos.x, sy, pos.z).cloned());
                }
            }
            mirror.mirror_set_light_on(pos.x, pos.z, owner.light_on_in_column(pos));
            mirror.mirror_set_sky_top(pos.x, pos.z, owner.col(pos.x, pos.z).and_then(|c| c.sky_top));
            let _ = c;
            mirror.mirror_set_sources(pos.x, pos.z, owner.sky_sources(pos).cloned());
        }
        mirror.mirror_set_lowest_y(owner.current_lowest_y);

        // dig a hole to the surface and place a torch at the bottom (block + sky changes)
        let mut edits = Vec::new();
        for y in 15..20 {
            edits.push((3, y, 4, BlockState::AIR));
        }
        edits.push((3, 15, 4, st("minecraft:torch")));
        for &(x, y, z, s) in &edits {
            let c = chunks.get_mut(&ChunkPos::new(0, 0)).unwrap();
            let old = c.get_block(x as u32, y, z as u32);
            c.set_block(x as u32, y, z as u32, s);
            let c = &chunks[&ChunkPos::new(0, 0)];
            owner.block_changed(c, x, y, z, old, s, false);
            mirror.mirror_sources_mut(0, 0).unwrap().update(props::table(), c, x as usize, y, z as usize);
        }
        // the owner's check order (sorted); the mirror gets the same order explicitly
        let mut nodes: Vec<i64> = edits.iter().map(|&(x, y, z, _)| super::super::pack(x, y, z)).collect();
        nodes.sort_unstable();
        nodes.dedup();
        let owner_count = owner.run_updates(&chunks);
        let mut mirror_count = 0;
        let mut changes = Vec::new();
        for l in [LightLayer::Block, LightLayer::Sky] {
            mirror_count += mirror.mirror_propagate(l, &[], &[], &nodes, &chunks);
            changes.push(mirror.mirror_take_changes(l));
        }
        assert_eq!(owner_count, mirror_count);
        assert!(!changes[0].written.is_empty() && !changes[1].written.is_empty());
        for (li, l) in [LightLayer::Block, LightLayer::Sky].into_iter().enumerate() {
            let owner_affected: Vec<i64> = {
                let mut v: Vec<i64> = owner.take_affected_sections(l).into_iter().map(|(x, y, z)| section_key(x, y, z)).collect();
                v.sort_unstable();
                v
            };
            assert_eq!(owner_affected, changes[li].affected, "{l:?} affected sections");
            for &pos in chunks.keys() {
                for sy in owner.min_light_section()..owner.max_light_section() {
                    assert_eq!(owner.mirror_layer(l, pos.x, sy, pos.z), mirror.mirror_layer(l, pos.x, sy, pos.z), "{l:?} {pos:?} {sy}");
                }
            }
        }
    }
}
