//! vanilla `Level.setBlock` / `LevelChunk.setBlockState` with update flags, change propagation
//! to clients (`ChunkHolder.blockChanged` batching), `destroyBlock`, scheduled ticks and block
//! events.
//!
//! OWNERSHIP: agent B; the `Ctx::set_block` pipeline and flag semantics are shared core — signature changes go through docs/STATUS.md.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};
use mc_world::ChunkPos;

use super::flags::*;
use super::{StateExt, UPDATE_SHAPE_ORDER, behaviour};
use crate::game::ctx::Ctx;
use crate::ticks::{FluidType, ScheduledTick, TickPriority};

/// vanilla `Level.isInValidBounds` / `isInWorldBoundsHorizontal`.
fn valid_bounds(ctx: &Ctx, pos: BlockPos) -> bool {
    let min = ctx.level.dim.min_y;
    let max = min + ctx.level.dim.height as i32;
    pos.y >= min && pos.y < max && (-30_000_000..30_000_000).contains(&pos.x) && (-30_000_000..30_000_000).contains(&pos.z)
}

/// vanilla `Block.updateOrDestroy`
pub fn update_or_destroy(ctx: &mut Ctx, old: BlockState, new: BlockState, pos: BlockPos, flags: i32, limit: i32) {
    if new != old {
        if new.is_air() {
            ctx.destroy_block(pos, flags & UPDATE_SUPPRESS_DROPS == 0, None, limit);
        } else {
            ctx.set_block_limit(pos, new, flags & !UPDATE_SUPPRESS_DROPS, limit);
        }
    }
}

impl Ctx<'_> {
    /// vanilla `Level.setBlock(pos, state, flags)` (update limit 512).
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: i32) -> bool {
        self.set_block_limit(pos, state, flags, UPDATE_LIMIT)
    }
    /// vanilla `Level.setBlockAndUpdate` (UPDATE_ALL).
    pub fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) -> bool {
        self.set_block(pos, state, UPDATE_ALL)
    }

    /// vanilla `Level.setBlock(pos, state, flags, updateLimit)`. Returns false if nothing was
    /// set (out of bounds, chunk not loaded, or same state).
    pub fn set_block_limit(&mut self, pos: BlockPos, state: BlockState, flags: i32, limit: i32) -> bool {
        if !valid_bounds(self, pos) {
            return false;
        }
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        if !self.level.is_loaded(cp) {
            return false;
        }
        let Some(old) = self.chunk_set_block_state(pos, state, flags) else { return false };
        let new = self.block_state(pos);
        if new == state {
            if flags & UPDATE_CLIENTS != 0 && self.level.is_block_ticking(cp) {
                self.send_block_updated(pos, old, state, flags);
            }
            if flags & UPDATE_NEIGHBORS != 0 {
                self.update_neighbors_at(pos, old.block());
                if behaviour(state.block()).has_analog_output_signal(state) {
                    self.update_neighbour_for_output_signal(pos, state.block());
                }
            }
            if flags & UPDATE_KNOWN_SHAPE == 0 && limit > 0 {
                let nflags = flags & !(UPDATE_NEIGHBORS | UPDATE_SUPPRESS_DROPS);
                behaviour(old.block()).update_indirect_neighbour_shapes(old, self, pos, nflags, limit - 1);
                self.update_neighbour_shapes(state, pos, nflags, limit - 1);
                behaviour(state.block()).update_indirect_neighbour_shapes(state, self, pos, nflags, limit - 1);
            }
            // vanilla updatePOIOnBlockStateChange (agent A2 hook)
            crate::entity::poi::on_block_state_change(self.level, pos, old, new);
        }
        true
    }

    /// vanilla `BlockStateBase.updateNeighbourShapes` (UPDATE_SHAPE_ORDER).
    pub fn update_neighbour_shapes(&mut self, state: BlockState, pos: BlockPos, flags: i32, limit: i32) {
        for d in UPDATE_SHAPE_ORDER {
            let n = pos.relative(d);
            self.neighbor_shape_changed(d.opposite(), n, pos, state, flags, limit);
        }
    }

    /// vanilla `LevelChunk.setBlockState` — returns the old state, or `None` if unchanged.
    fn chunk_set_block_state(&mut self, pos: BlockPos, state: BlockState, flags: i32) -> Option<BlockState> {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let section_was_empty = self.level.section_is_empty(pos);
        if section_was_empty && state.is_air() {
            return None;
        }
        let old = self.level.raw_set_block(pos, state)?;
        if old == state {
            return None;
        }
        // vanilla: heightmaps (raw_set_block) → light engine section status / checkBlock
        self.level.light_block_changed(pos, old, state, section_was_empty);
        let block = state.block();
        let block_changed = old.block() != block;
        let moved_by_piston = flags & UPDATE_MOVE_BY_PISTON != 0;
        let side_effects = flags & UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS == 0;
        if block_changed && old.physical().block_entity {
            if side_effects {
                crate::block_entity::pre_remove_side_effects(self, pos, old);
            }
            self.level.remove_block_entity(pos);
        }
        if (block_changed || super::registry::is_instance(block, "BaseRailBlock")) && (flags & UPDATE_NEIGHBORS != 0 || moved_by_piston) {
            behaviour(old.block()).affect_neighbors_after_removal(old, self, pos, moved_by_piston);
        }
        if self.block_state(pos).block() != block {
            return None;
        }
        if flags & UPDATE_SKIP_ON_PLACE == 0 {
            behaviour(block).on_place(state, self, pos, old, moved_by_piston);
        }
        if state.physical().block_entity && self.block_state(pos).block() == block {
            crate::block_entity::ensure_for_state(self, pos, state);
        }
        self.level.mark_dirty(cp);
        Some(old)
    }

    /// vanilla `ServerLevel.sendBlockUpdated` → `ChunkHolder.blockChanged` (batched, sent by
    /// [`Ctx::broadcast_changed_chunks`] during the level tick).
    pub fn send_block_updated(&mut self, pos: BlockPos, _old: BlockState, _new: BlockState, _flags: i32) {
        self.level.block_changed(pos);
    }

    /// vanilla `Level.removeBlock`
    pub fn remove_block(&mut self, pos: BlockPos, moved_by_piston: bool) -> bool {
        let fluid = crate::block::behaviours::legacy_fluid_block(self.block_state(pos));
        self.set_block(pos, fluid, UPDATE_ALL | if moved_by_piston { UPDATE_MOVE_BY_PISTON } else { 0 })
    }

    /// vanilla `Level.destroyBlock(pos, dropResources, breaker, updateLimit)`; `breaker` is a
    /// player index.
    pub fn destroy_block(&mut self, pos: BlockPos, drop: bool, breaker: Option<usize>, limit: i32) -> bool {
        let state = self.block_state(pos);
        if state.is_air() {
            return false;
        }
        // vanilla spawnDestroyParticles → levelEvent 2001 to everyone nearby except the breaker
        self.level_event(breaker, 2001, pos, state.0 as i32);
        if drop {
            // vanilla dropResources(state, this, pos, blockEntity, breaker, ItemStack.EMPTY)
            let be = crate::block::behaviours::capture_block_entity(self, pos);
            crate::block::behaviours::drop_resources_with(self, state, pos, be, &crate::item::ItemStack::EMPTY, breaker);
        }
        let fluid = crate::block::behaviours::legacy_fluid_block(state);
        self.set_block_limit(pos, fluid, UPDATE_ALL, limit)
    }

    /// vanilla `Level.updateNeighbourForOutputSignal` (comparators next to containers).
    pub fn update_neighbour_for_output_signal(&mut self, pos: BlockPos, changed: Block) {
        let comparator = super::block("minecraft:comparator");
        for d in super::HORIZONTAL {
            let rel = pos.relative(d);
            if !self.is_loaded(rel) {
                continue;
            }
            let s = self.block_state(rel);
            if s.is(comparator) {
                self.neighbor_changed_full(s, rel, changed, None, false);
            } else if s.physical().redstone_conductor {
                let rel2 = rel.relative(d);
                let s2 = self.block_state(rel2);
                if s2.is(comparator) {
                    self.neighbor_changed_full(s2, rel2, changed, None, false);
                }
            }
        }
    }

    // ---- scheduled ticks ---------------------------------------------------------------------------

    /// vanilla `Level.nextSubTickCount`
    pub fn next_sub_tick_count(&mut self) -> i64 {
        let v = self.level.sub_tick_count;
        self.level.sub_tick_count += 1;
        v
    }
    /// vanilla `LevelAccessor.scheduleTick(pos, block, delay)`
    pub fn schedule_tick(&mut self, pos: BlockPos, block: Block, delay: i32) {
        self.schedule_tick_priority(pos, block, delay, TickPriority::Normal);
    }
    pub fn schedule_tick_priority(&mut self, pos: BlockPos, block: Block, delay: i32, priority: TickPriority) {
        let sub = self.next_sub_tick_count();
        let t = ScheduledTick { kind: block, pos, trigger_tick: self.game_time() + delay as i64, priority, sub_tick_order: sub };
        self.level.block_ticks.schedule(t);
    }
    /// vanilla `LevelAccessor.scheduleTick(pos, fluid, delay)`
    pub fn schedule_fluid_tick(&mut self, pos: BlockPos, fluid: FluidType, delay: i32) {
        let sub = self.next_sub_tick_count();
        let t = ScheduledTick {
            kind: fluid,
            pos,
            trigger_tick: self.game_time() + delay as i64,
            priority: TickPriority::Normal,
            sub_tick_order: sub,
        };
        self.level.fluid_ticks.schedule(t);
    }
    pub fn has_scheduled_tick(&self, pos: BlockPos, block: Block) -> bool {
        self.level.block_ticks.has_scheduled_tick(pos, block)
    }

    /// vanilla `ServerLevel.blockEvent` (deduplicated, run in `run_block_events`).
    pub fn block_event(&mut self, pos: BlockPos, block: Block, b0: i32, b1: i32) {
        let e = crate::game::level::BlockEventData { pos, block, b0, b1 };
        if !self.level.block_events.contains(&e) {
            self.level.block_events.push_back(e);
        }
    }

    /// Players on the client side of `pos`'s chunk get `pkt` (vanilla `broadcast(players, p)`).
    pub fn send_to_chunk<P: mc_protocol::Packet>(&self, chunk: ChunkPos, pkt: &P) {
        let payload = mc_protocol::encode_packet(pkt);
        for i in self.chunk_viewers(chunk) {
            self.players[i].out.send_payload(payload.clone());
        }
    }

    /// vanilla `ServerChunkCache.broadcastChangedChunks` → `ChunkHolder.broadcastChanges`: one
    /// block update per section with a single change, else a section-blocks update; block
    /// entities that changed with them send their update packet.
    pub fn broadcast_changed_chunks(&mut self) {
        use mc_protocol::packets::play::{BlockUpdate, SectionBlocksUpdate};
        let chunks = self.level.take_changed_chunks();
        for cp in chunks {
            let Some(sections) = self.level.take_section_changes(cp) else { continue };
            let viewers = self.chunk_viewers(cp);
            let min_section = self.level.dim.min_y >> 4;
            for (si, changes) in sections.into_iter().enumerate() {
                let Some(changes) = changes else { continue };
                if viewers.is_empty() {
                    continue;
                }
                let sy = min_section + si as i32;
                let mut be_positions = Vec::new();
                let payload = if changes.len() == 1 {
                    let rel = changes[0];
                    let pos = BlockPos::new(
                        cp.x * 16 + ((rel >> 8) & 15) as i32,
                        sy * 16 + (rel & 15) as i32,
                        cp.z * 16 + ((rel >> 4) & 15) as i32,
                    );
                    let state = self.block_state(pos);
                    if state.physical().block_entity {
                        be_positions.push(pos);
                    }
                    mc_protocol::encode_packet(&BlockUpdate { pos, state: state.0 as i32 })
                } else {
                    let mut list = Vec::with_capacity(changes.len());
                    for rel in &changes {
                        let pos = BlockPos::new(
                            cp.x * 16 + ((rel >> 8) & 15) as i32,
                            sy * 16 + (rel & 15) as i32,
                            cp.z * 16 + ((rel >> 4) & 15) as i32,
                        );
                        let state = self.block_state(pos);
                        if state.physical().block_entity {
                            be_positions.push(pos);
                        }
                        list.push((*rel, state.0 as i32));
                    }
                    let section_pos = ((cp.x as i64 & 0x3F_FFFF) << 42) | ((cp.z as i64 & 0x3F_FFFF) << 20) | (sy as i64 & 0xF_FFFF);
                    mc_protocol::encode_packet(&SectionBlocksUpdate { section_pos, changes: list })
                };
                for &v in &viewers {
                    self.players[v].out.send_payload(payload.clone());
                }
                for pos in be_positions {
                    if let Some(pkt) = crate::block_entity::update_packet(self, pos) {
                        let bytes = mc_protocol::encode_packet(&pkt);
                        for &v in &viewers {
                            self.players[v].out.send_payload(bytes.clone());
                        }
                    }
                }
            }
        }
    }
}

/// vanilla `Direction.getNearest`-free helper: the direction from `a` to adjacent `b`.
pub fn direction_between(a: BlockPos, b: BlockPos) -> Option<Direction> {
    Direction::ALL.into_iter().find(|d| a.relative(*d) == b)
}

impl crate::game::level::Level {
    /// **Light hook (agent D):** called by `Ctx::chunk_set_block_state` for every stored block
    /// change, at vanilla's point in `LevelChunk.setBlockState` (after the section and
    /// heightmaps changed, before block-entity side effects, `affectNeighborsAfterRemoval` and
    /// `onPlace`): vanilla `lightEngine.updateSectionStatus(pos, isEmpty)` when the section's
    /// emptiness changed, then `skyLightSources.update` + `lightEngine.checkBlock(pos)` when
    /// `LightEngine.hasDifferentLightProperties(old, new)`. Replace this body with the
    /// `mc-light` calls (`LevelLight::block_changed(&chunk, x, y, z, old, new,
    /// section_was_empty)`), or move the method into `game/level.rs` and delete this one.
    #[inline]
    pub fn light_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState, section_was_empty: bool) {
        let _ = (pos, old, new, section_was_empty);
    }
}
