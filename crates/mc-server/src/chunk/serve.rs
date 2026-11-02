//! The chunk pipeline as the game drives it each tick (an `impl Game` block): tickets from
//! players and pre-generation, chunks becoming full / ticking-ready (vanilla
//! `ChunkMap.prepareTickingChunk` → `LevelChunk.postProcessGeneration` → `onChunkReadyToSend`),
//! light updates to clients (vanilla `ChunkHolder.broadcastChanges` light part).

use mc_protocol::packets::play;
use mc_protocol::types::BlockPos;
use mc_world::ChunkPos;

use super::level;
use super::tickets::{Owner, Ticket};
use crate::game::Game;
use crate::game::ctx::Ctx;
use crate::light::LightView;

/// vanilla `Block.UPDATE_INVISIBLE | UPDATE_KNOWN_SHAPE | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`
/// (`postProcessGeneration` flags 276).
const POST_PROCESS_FLAGS: i32 = 276;
/// Tick time spent making chunks ticking-ready (post-processing) at most.
const READY_BUDGET: std::time::Duration = std::time::Duration::from_millis(10);

impl Game {
    /// Tickets of level `li`: `PLAYER_LOADING` (level 31 on every chunk within the server view
    /// distance of a player; spectators only with `spectators_generate_chunks`, vanilla
    /// `ChunkMap.skipPlayer`) and pre-generation windows.
    pub fn level_tickets(&mut self, li: usize) -> Vec<Ticket> {
        let v = self.view_distance;
        let spectators = self.world.rules.bool("minecraft:spectators_generate_chunks");
        let mut out = Vec::new();
        let mut live = Vec::new();
        for p in self.players.iter().filter(|p| p.level == li && !p.removed && (spectators || !p.is_spectator())) {
            let c = p.chunk_pos();
            live.push(p.entity_id);
            let seq = match self.player_tickets.get(&p.entity_id) {
                Some(&(l, cc, s)) if l == li && cc == c => s,
                _ => {
                    let s = self.levels[li].pipeline.tickets.next_seq();
                    self.player_tickets.insert(p.entity_id, (li, c, s));
                    s
                }
            };
            out.push(Ticket {
                owner: Owner::Player(p.entity_id),
                seq,
                band: 0,
                level: level::PLAYER,
                x0: c.x - v,
                z0: c.z - v,
                x1: c.x + v,
                z1: c.z + v,
            });
        }
        self.player_tickets.retain(|id, (l, _, _)| *l != li || live.contains(id));
        out.extend(self.pregen.tickets(li));
        out
    }

    /// One pipeline tick for every level: generation/loading, promotion to full, ticking-ready
    /// chunks (post-processing), light updates.
    pub fn chunk_tick(&mut self) {
        for li in 0..self.levels.len() {
            let tickets = self.level_tickets(li);
            let (tick, gt) = (self.tick, self.world.game_time);
            let t0 = std::time::Instant::now();
            let loaded = self.levels[li].pipeline_tick(tick, gt, tickets);
            let t1 = std::time::Instant::now();
            let n = loaded.len();
            for (pos, entities) in loaded {
                self.on_chunk_loaded(li, pos, entities);
            }
            let t2 = std::time::Instant::now();
            self.make_ready(li);
            let t3 = std::time::Instant::now();
            if t3 - t0 > std::time::Duration::from_millis(25) {
                tracing::debug!(
                    "chunk tick {}: pipeline {:?}, {n} chunks loaded/promoted {:?}, ready {:?}",
                    self.levels[li].name,
                    t1 - t0,
                    t2 - t1,
                    t3 - t2
                );
            }
        }
    }

    /// Between ticks: collect finished jobs and start the work they unblock (no light, no
    /// promotion — those stay in the tick). Keeps the worker pool busy while the tick thread
    /// would idle (the z-then-x decoration order otherwise advances one wave per tick).
    pub fn pump_chunks(&mut self) {
        for li in 0..self.levels.len() {
            let tick = self.tick;
            let loaded = self.levels[li].pipeline_pump(tick);
            for (pos, entities) in loaded {
                self.on_chunk_loaded(li, pos, entities);
            }
        }
    }

    /// vanilla `prepareTickingChunk`: post-process, then the chunk may be sent.
    fn make_ready(&mut self, li: usize) {
        let ready = self.levels[li].ready_candidates();
        if ready.is_empty() {
            return;
        }
        // bounded per tick (a joining player can make hundreds ready at once); the rest follows
        let started = std::time::Instant::now();
        for pos in ready {
            if started.elapsed() >= READY_BUDGET {
                break;
            }
            {
                let mut ctx = self.ctx(li);
                post_process_generation(&mut ctx, pos);
            }
            let l = &mut self.levels[li];
            l.not_ready.remove(&pos);
            if let Some(c) = l.chunks.get_mut(&pos) {
                c.ready = true;
                c.cacheable = true;
            }
        }
        self.apply_deferred();
    }

    /// vanilla `ThreadedLevelLightEngine.runLightUpdates` + the light part of
    /// `ChunkHolder.broadcastChanges`: changed light sections go to the players that have the
    /// chunk as `light_update` packets; cached chunk packets are dropped.
    pub fn light_tick(&mut self) {
        for li in 0..self.levels.len() {
            let changed = {
                let l = &mut self.levels[li];
                let view = LightView { full: &l.chunks, entries: &l.pipeline.entries };
                l.light.run_updates(&view);
                l.light.take_changed_filters()
            };
            for (pos, sky, block) in changed {
                // vanilla ChunkHolder.sectionLightChanged: chunks at initialize_light or later
                // become unsaved (without this, light a neighbour added after the chunk was
                // saved never reached the disk: dark seams at chunk borders after a reload)
                let l = &mut self.levels[li];
                if l.chunks.contains_key(&pos) {
                    l.mark_dirty(pos);
                } else if let Some(e) = l.pipeline.entries.get_mut(&pos)
                    && matches!(e.status, crate::chunk::Status::InitLight | crate::chunk::Status::Light)
                {
                    e.dirty = true;
                }
                let ready = self.levels[li].chunks.get(&pos).is_some_and(|c| c.ready);
                if !ready {
                    continue;
                }
                let viewers = self.chunk_viewers(li, pos);
                if viewers.is_empty() {
                    continue;
                }
                let light = crate::light::packet_light(self.levels[li].light.packet_data(pos, Some(&sky), Some(&block)));
                let payload = mc_protocol::encode_packet(&play::LightUpdate { x: pos.x, z: pos.z, light });
                for i in viewers {
                    self.players[i].out.send_payload(payload.clone());
                }
            }
        }
    }
}

/// vanilla `LevelChunk.postProcessGeneration`: fluids at the marked positions tick, liquid
/// blocks tick, every other marked block is updated from its neighbours' shapes.
pub fn post_process_generation(ctx: &mut Ctx, cp: ChunkPos) {
    let Some(c) = ctx.level.chunks.get_mut(&cp) else { return };
    let n = c.data.chunk.sections.len();
    let raw = {
        let mut tmp = mc_nbt::Compound::new();
        if let Some(t) = c.data.raw_extra.get("PostProcessing").cloned() {
            tmp.insert("PostProcessing".into(), t);
        }
        tmp
    };
    let sections = super::proto_io::post_processing_from_nbt(&raw, n);
    if sections.iter().all(|s| s.is_empty()) {
        return;
    }
    c.data.raw_extra.insert("PostProcessing".into(), super::proto_io::post_processing_nbt(&vec![Vec::new(); n]));
    c.dirty = true;
    if c.data.raw_extra.get("UpgradeData").and_then(|t| t.as_compound()).is_some_and(|u| !u.is_empty()) {
        tracing::warn!("unimplemented: UpgradeData of chunk {cp} (pre-1.13 block upgrades) is not applied");
    }
    let min_y = ctx.level.dim.min_y;
    for (si, list) in sections.into_iter().enumerate() {
        for p in list {
            let pos = BlockPos::new(
                cp.x * 16 + (p & 15) as i32,
                min_y + si as i32 * 16 + ((p >> 4) & 15) as i32,
                cp.z * 16 + ((p >> 8) & 15) as i32,
            );
            let state = ctx.block_state(pos);
            let fluid = state.fluid();
            if !fluid.kind.is_empty()
                && fluid.kind != "minecraft:empty"
                && let Some(kind) = crate::ticks::FluidType::by_name(fluid.kind)
            {
                crate::block::fluid_tick(ctx, pos, state, kind);
            }
            if crate::block::registry::is_instance(state.block(), "LiquidBlock") {
                crate::block::behaviour(state.block()).tick(state, ctx, pos);
            } else {
                let new = crate::block::commands::update_from_neighbour_shapes(ctx, state, pos);
                if new != state {
                    ctx.set_block(pos, new, POST_PROCESS_FLAGS);
                }
            }
        }
    }
}
