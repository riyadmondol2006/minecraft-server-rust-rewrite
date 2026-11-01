//! The world tick in vanilla order.
//!
//! OWNERSHIP: architect (core). Agents plug into the hooks (behaviours, entity logic, block
//! entity tickers), not into this file.
//!
//! `MinecraftServer.tickChildren`: levels in order (overworld, nether, end) → connections
//! (`ServerGamePacketListenerImpl.tick` → `ServerPlayer.doTick`) → player list → chunk sending.
//! `ServerLevel.tick`: world border → weather → time → scheduled block ticks → fluid ticks →
//! chunk source (random ticks, changed-chunk broadcast, entity tracking) → block events →
//! entities (players' `ServerPlayer.tick` first, then the entity tick list in insertion order;
//! vanilla interleaves players in that list by join order) → block entities.

use mc_data::{Block, BlockState};
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Vec3};
use mc_world::ChunkPos;

use super::Game;
use super::ctx::Ctx;
use crate::block::behaviour;
use crate::ticks::FluidType;

/// vanilla LevelTicks max ticks per run
const MAX_TICKS: usize = 65536;

impl Game {
    /// A [`Ctx`] over level `li`.
    pub fn ctx(&mut self, li: usize) -> Ctx<'_> {
        Ctx {
            li,
            level: &mut self.levels[li],
            players: &mut self.players,
            world: &mut self.world,
            shared: &self.shared,
            ids: &mut self.ids,
            tick: self.tick,
            deferred: &mut self.deferred,
        }
    }

    /// vanilla tickChildren "levels": every level's `ServerLevel.tick`.
    pub(super) fn tick_levels(&mut self) {
        let sim = self.simulation_distance;
        let spectators_generate = self.world.rules.bool("minecraft:spectators_generate_chunks");
        for li in 0..self.levels.len() {
            // vanilla PLAYER_SIMULATION tickets (spectators only if the rule allows)
            let chunks: Vec<ChunkPos> = self
                .players
                .iter()
                .filter(|p| p.level == li && !p.removed && (spectators_generate || !p.is_spectator()))
                .map(|p| p.chunk_pos())
                .collect();
            self.levels[li].update_ticking(&chunks, sim);
            {
                let mut ctx = self.ctx(li);
                tick_level(&mut ctx);
            }
            self.apply_deferred();
        }
    }
}

/// vanilla `ServerLevel.tick`.
pub fn tick_level(ctx: &mut Ctx) {
    // world border: static extent (lerping borders are not implemented)
    tick_weather(ctx);
    // time: the overworld's tickTime runs in Game::tick_server (shared by all levels)
    let now = ctx.game_time();
    run_block_ticks(ctx, now);
    run_fluid_ticks(ctx, now);
    // chunk source: tickChunks (random ticks) → broadcastChangedChunks → chunkMap.tick
    tick_chunks(ctx);
    ctx.broadcast_changed_chunks();
    ctx.track_entities();
    ctx.track_players();
    run_block_events(ctx);
    tick_entities(ctx);
    crate::block_entity::tick_block_entities(ctx);
    // changes made by entities/block entities go out with the next broadcast (vanilla: same)
}

// ---- weather -------------------------------------------------------------------------------

/// vanilla `ServerLevel.advanceWeatherCycle` (the weather data is shared by all levels).
fn tick_weather(ctx: &mut Ctx) {
    let was_raining = ctx.level.is_raining();
    if ctx.level.can_have_weather() {
        if ctx.rule_bool("minecraft:advance_weather") {
            let w = &mut ctx.world.weather;
            let (mut clear, thunder_time, rain_time) = (w.clear_weather_time, w.thunder_time, w.rain_time);
            let (mut thundering, mut raining) = (w.thundering, w.raining);
            let (new_thunder, new_rain);
            let r = &mut ctx.level.random;
            // vanilla UniformInt.sample = nextInt(max - min + 1) + min
            let uniform = |r: &mut mc_worldgen::random::LegacyRandom, min: i32, max: i32| r.next_int_bound(max - min + 1) + min;
            if clear > 0 {
                clear -= 1;
                new_thunder = if thundering { 0 } else { 1 };
                new_rain = if raining { 0 } else { 1 };
                thundering = false;
                raining = false;
            } else {
                if thunder_time > 0 {
                    new_thunder = thunder_time - 1;
                    if new_thunder == 0 {
                        thundering = !thundering;
                    }
                } else {
                    new_thunder = if thundering { uniform(r, 3600, 15600) } else { uniform(r, 12000, 180000) };
                }
                if rain_time > 0 {
                    new_rain = rain_time - 1;
                    if new_rain == 0 {
                        raining = !raining;
                    }
                } else {
                    new_rain = if raining { uniform(r, 12000, 24000) } else { uniform(r, 12000, 180000) };
                }
            }
            let w = &mut ctx.world.weather;
            w.thunder_time = new_thunder;
            w.rain_time = new_rain;
            w.clear_weather_time = clear;
            w.thundering = thundering;
            w.raining = raining;
        }
        let (raining, thundering) = (ctx.world.weather.raining, ctx.world.weather.thundering);
        let l = &mut *ctx.level;
        l.o_thunder_level = l.thunder_level;
        l.thunder_level = (l.thunder_level + if thundering { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
        l.o_rain_level = l.rain_level;
        l.rain_level = (l.rain_level + if raining { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
    }
    let li = ctx.li;
    let (rain, thunder) = (ctx.level.rain_level, ctx.level.thunder_level);
    let in_level = |ctx: &Ctx, payload: Vec<u8>| {
        for pl in ctx.players.iter().filter(|pl| pl.level == li) {
            pl.out.send_payload(payload.clone());
        }
    };
    if ctx.level.o_rain_level != rain {
        in_level(ctx, mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::RAIN_LEVEL_CHANGE, param: rain }));
    }
    if ctx.level.o_thunder_level != thunder {
        in_level(ctx, mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::THUNDER_LEVEL_CHANGE, param: thunder }));
    }
    if was_raining != ctx.level.is_raining() {
        // vanilla broadcastAll: every player, any dimension
        let ev = if was_raining { play::game_event::STOP_RAINING } else { play::game_event::START_RAINING };
        let pkts = [
            mc_protocol::encode_packet(&play::GameEvent { event: ev, param: 0.0 }),
            mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::RAIN_LEVEL_CHANGE, param: rain }),
            mc_protocol::encode_packet(&play::GameEvent { event: play::game_event::THUNDER_LEVEL_CHANGE, param: thunder }),
        ];
        for pl in ctx.players.iter() {
            for p in &pkts {
                pl.out.send_payload(p.clone());
            }
        }
    }
}

// ---- scheduled ticks ------------------------------------------------------------------------

/// vanilla `blockTicks.tick(gameTime, 65536, this::tickBlock)`
fn run_block_ticks(ctx: &mut Ctx, now: i64) {
    let ticks = {
        let l = &mut *ctx.level;
        let ticking = l.entity_ticking_set().clone();
        l.block_ticks.collect(now, MAX_TICKS, |cp| ticking.contains(&cp))
    };
    for t in ticks {
        // vanilla tickBlock: only if the block is still the scheduled one
        let state = ctx.block_state(t.pos);
        if state.block() == t.kind {
            behaviour(state.block()).tick(state, ctx, t.pos);
        }
    }
}

/// vanilla `fluidTicks.tick(gameTime, 65536, this::tickFluid)`. Fluid flow (`FlowingFluid.tick`)
/// is agent B's; until then due fluid ticks are drained and reported once.
fn run_fluid_ticks(ctx: &mut Ctx, now: i64) {
    let ticks = {
        let l = &mut *ctx.level;
        let ticking = l.entity_ticking_set().clone();
        l.fluid_ticks.collect(now, MAX_TICKS, |cp| ticking.contains(&cp))
    };
    for t in ticks {
        let state = ctx.block_state(t.pos);
        let f = state.fluid();
        if FluidType::by_name(f.kind) == Some(t.kind) || (f.kind.starts_with("minecraft:flowing_") && FluidType::by_name(&f.kind.replace("flowing_", "")) == Some(t.kind)) {
            crate::block::fluid_tick(ctx, t.pos, state, t.kind);
        }
    }
}

// ---- chunk ticking (random ticks) ------------------------------------------------------------

/// vanilla `ServerChunkCache.tickChunks` → `ServerLevel.tickChunk` for entity-ticking chunks.
/// Mob spawning (`tickSpawningChunk`) and lightning are agent A's hooks.
fn tick_chunks(ctx: &mut Ctx) {
    let speed = ctx.rule_int("minecraft:random_tick_speed");
    for cp in ctx.level.entity_ticking_chunks() {
        tick_chunk(ctx, cp, speed);
    }
}

/// vanilla `ServerLevel.tickChunk(chunk, tickSpeed)`
fn tick_chunk(ctx: &mut Ctx, cp: ChunkPos, speed: i32) {
    let (min_x, min_z) = (cp.x * 16, cp.z * 16);
    for _ in 0..speed.max(0) {
        if ctx.level.random.next_int_bound(48) == 0 {
            // vanilla tickPrecipitation(getBlockRandomPos(minX, 0, minZ, 15)): snow/ice and
            // cauldron filling are agent B's; the position draw is kept for the LCG sequence
            let _ = block_random_pos(ctx, min_x, 0, min_z, 15);
        }
    }
    if speed <= 0 {
        return;
    }
    let sections = ctx.level.randomly_ticking_sections(cp);
    let min_section = ctx.level.dim.min_y >> 4;
    for (si, ticking) in sections.into_iter().enumerate() {
        if !ticking {
            continue;
        }
        let min_y = (min_section + si as i32) * 16;
        for _ in 0..speed {
            let pos = block_random_pos(ctx, min_x, min_y, min_z, 15);
            let state = ctx.block_state(pos);
            let b = behaviour(state.block());
            if b.is_randomly_ticking(state) {
                b.random_tick(state, ctx, pos);
            }
            // vanilla FluidState.randomTick (lava fire spread) is agent B's
        }
    }
}

/// vanilla `Level.getBlockRandomPos` (LCG on `randValue`).
pub fn block_random_pos(ctx: &mut Ctx, x: i32, y: i32, z: i32, y_mask: i32) -> BlockPos {
    let l = &mut *ctx.level;
    l.rand_value = l.rand_value.wrapping_mul(3).wrapping_add(1013904223);
    let val = l.rand_value >> 2;
    BlockPos::new(x + (val & 15), y + ((val >> 16) & y_mask), z + ((val >> 8) & 15))
}

// ---- block events -----------------------------------------------------------------------------

/// vanilla `ServerLevel.runBlockEvents`: events in block-ticking chunks run (queued again if
/// they add more); a successful `triggerEvent` is broadcast within 64 blocks.
fn run_block_events(ctx: &mut Ctx) {
    let mut kept = std::collections::VecDeque::new();
    while let Some(e) = ctx.level.block_events.pop_front() {
        let cp = ChunkPos::new(e.pos.x >> 4, e.pos.z >> 4);
        if !ctx.level.is_block_ticking(cp) {
            kept.push_back(e);
            continue;
        }
        let state = ctx.block_state(e.pos);
        if state.block() == e.block && behaviour(state.block()).trigger_event(state, ctx, e.pos, e.b0, e.b1) {
            let center = Vec3::new(e.pos.x as f64, e.pos.y as f64, e.pos.z as f64);
            let pkt = play::BlockEvent { pos: e.pos, b0: e.b0 as u8, b1: e.b1 as u8, block: e.block.0 as i32 };
            ctx.broadcast_near(None, center, 64.0, &pkt);
        }
    }
    ctx.level.block_events = kept;
}

// ---- entities -------------------------------------------------------------------------------------

/// The entity phase: players (`ServerPlayer.tick`), then stored entities in tick order.
fn tick_entities(ctx: &mut Ctx) {
    let players: Vec<usize> = ctx.level_players().collect();
    for i in players {
        server_player_tick(ctx, i);
    }
    for h in ctx.level.entities.tick_snapshot() {
        let Some(e) = ctx.level.entities.get(h) else { continue };
        if e.base.removed.is_some() || !e.logic.ticks() {
            continue;
        }
        // vanilla: non-players tick only inside entity-ticking chunks
        if !ctx.level.is_entity_ticking(e.base.chunk_pos()) {
            continue;
        }
        let Some(mut e) = ctx.level.entities.take(h) else { continue };
        e.tick(ctx);
        let removed = e.base.removed.is_some();
        ctx.level.entities.put_back(h, e);
        if removed {
            ctx.remove_entity(h);
        }
    }
}

/// vanilla `ServerPlayer.tick` (the level-phase part): menu sync and validity.
fn server_player_tick(ctx: &mut Ctx, i: usize) {
    super::gamemode::tick(ctx, i);
    let mut m = ctx.players[i].take_menu();
    m.broadcast_changes(ctx, i);
    let valid = m.still_valid(ctx, i);
    ctx.players[i].put_menu(m);
    if !valid {
        crate::menu::chest::close_container(ctx, i);
    }
}

/// vanilla `ServerPlayer.doTick` → `Player.tick`/`aiStep` parts mcrs models: xp pickup delay,
/// swing state, item/xp touching, menu validity, experience sync.
pub fn player_do_tick(ctx: &mut Ctx, i: usize) {
    {
        let p = &mut ctx.players[i];
        if p.take_xp_delay > 0 {
            p.take_xp_delay -= 1;
        }
        p.swing.tick();
    }
    // vanilla Player.aiStep: touch entities in bb.inflate(1, 0.5, 1) (not spectators / dead)
    if ctx.players[i].health > 0.0 && !ctx.players[i].is_spectator() {
        let area = ctx.players[i].bounding_box().inflate(1.0, 0.5, 1.0);
        let orb_kind = crate::entity::types::kind("minecraft:experience_orb");
        let mut touched = Vec::new();
        let mut orbs = Vec::new();
        ctx.level.entities.query(&area, |h, e| {
            if e.base.bb().intersects(&area) {
                if e.base.kind == orb_kind {
                    orbs.push(h);
                } else if e.base.removed.is_none() {
                    touched.push(h);
                }
            }
            true
        });
        for h in touched {
            touch(ctx, i, h);
        }
        if !orbs.is_empty() {
            // vanilla Util.getRandom(orbs, player random)
            let k = ctx.players[i].random.next_int_bound(orbs.len() as i32) as usize;
            touch(ctx, i, orbs[k]);
        }
        // vanilla ServerPlayer.take → containerMenu.broadcastChanges()
        let mut m = ctx.players[i].take_menu();
        m.broadcast_changes(ctx, i);
        ctx.players[i].put_menu(m);
    }
    // vanilla doTick: stillValid → closeContainer
    let valid = {
        let m = ctx.players[i].take_menu();
        let v = m.still_valid(ctx, i);
        ctx.players[i].put_menu(m);
        v
    };
    if !valid {
        crate::menu::chest::close_container(ctx, i);
    }
    detect_equipment_updates(ctx, i);
    // vanilla doTick: experience sync
    let p = &mut ctx.players[i];
    if p.total_experience != p.last_sent_exp {
        p.last_sent_exp = p.total_experience;
        p.send(&play::SetExperience { progress: p.experience_progress, level: p.experience_level, total: p.total_experience });
    }
}

/// vanilla `LivingEntity.detectEquipmentUpdates`: changed equipment goes to the trackers
/// (EquipmentSlot order: mainhand, offhand, feet, legs, chest, head).
fn detect_equipment_updates(ctx: &mut Ctx, i: usize) {
    use super::player::OFFHAND_SLOT;
    let p = &ctx.players[i];
    let cur = [p.held_item().clone(), p.inventory[OFFHAND_SLOT].clone(), p.inventory[8].clone(), p.inventory[7].clone(), p.inventory[6].clone(), p.inventory[5].clone()];
    let mut changed = Vec::new();
    let p = &mut ctx.players[i];
    if p.last_equipment.len() != cur.len() {
        p.last_equipment = vec![crate::item::ItemStack::EMPTY; cur.len()];
    }
    for (slot, s) in cur.into_iter().enumerate() {
        if p.last_equipment[slot] != s {
            p.last_equipment[slot] = s.clone();
            changed.push((slot as u8, s));
        }
    }
    if changed.is_empty() {
        return;
    }
    let reg: &crate::data::GameData = &ctx.shared.data;
    let id = ctx.players[i].entity_id;
    let pkt = play::SetEquipment { id, slots: changed.into_iter().map(|(k, s)| (k, s.to_network(reg))).collect() };
    let payload = mc_protocol::encode_packet(&pkt);
    for (j, o) in ctx.players.iter().enumerate() {
        if j != i && o.tracking.contains(&id) {
            o.out.send_payload(payload.clone());
        }
    }
}

/// vanilla `Player.touch(entity)` → `entity.playerTouch(player)`.
fn touch(ctx: &mut Ctx, i: usize, h: crate::entity::Handle) {
    let Some(mut e) = ctx.level.entities.take(h) else { return };
    if e.base.removed.is_none() {
        e.logic.player_touch(&mut e.base, ctx, i);
    }
    let removed = e.base.removed.is_some();
    ctx.level.entities.put_back(h, e);
    if removed {
        ctx.remove_entity(h);
    }
}

/// A block as seen by scheduled-tick code (helper for tests).
pub fn scheduled_block_at(ctx: &Ctx, pos: BlockPos) -> (Block, BlockState) {
    let s = ctx.block_state(pos);
    (s.block(), s)
}

#[cfg(test)]
mod bench {
    //! MSPT with ~2,000 item entities: the real `Game` (vanilla data from the repository's
    //! `server.jar`), a 9×9 chunk flat area in entity-ticking range, 2,000 full stacks (no
    //! merging), `tick_level` timed in-process (no players → no network I/O). Ignored by default:
    //! `cargo test -p mc-server --lib -- --ignored mspt_2000_items --nocapture`.
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use mc_protocol::types::Vec3;
    use mc_world::ChunkPos;

    use crate::game::Game;
    use crate::item::ItemStack;

    #[test]
    #[ignore]
    fn mspt_2000_items() {
        let jar = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
        if !jar.is_file() {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("server.properties"), "level-type=minecraft\\:flat\nlevel-seed=1\nview-distance=4\nsimulation-distance=4\n").unwrap();
        let props = crate::config::properties::ServerProperties::load(&dir.path().join("server.properties")).unwrap();
        let lists = crate::config::lists::UserLists::load(dir.path()).unwrap();
        let engine = crate::config::engine::EngineConfig::load(dir.path()).unwrap();
        let (data, source) = crate::data::GameData::load(&jar).unwrap();
        let keypair = mc_protocol::crypto::ServerKeyPair::generate().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let metrics = Arc::new(crate::metrics::Metrics::new());
        let shared = Arc::new(crate::shared::Shared::new(dir.path().to_path_buf(), props, lists, data, keypair, None, None, tx, metrics, engine));
        let mut g = Game::new(shared, rx, 4, source.as_ref()).unwrap();
        // load the area
        let area: Vec<ChunkPos> = (-4..=4).flat_map(|x| (-4..=4).map(move |z| ChunkPos::new(x, z))).collect();
        for &c in &area {
            g.levels[0].request(c);
        }
        let end = Instant::now() + Duration::from_secs(60);
        while area.iter().any(|c| !g.levels[0].chunks.get(c).is_some_and(|l| l.entities_loaded)) {
            assert!(Instant::now() < end, "chunks did not load");
            let t = g.tick;
            for (pos, ents) in g.levels[0].collect_results(t) {
                g.on_chunk_loaded(0, pos, ents);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        g.levels[0].update_ticking(&[ChunkPos::new(0, 0)], 4);
        let stone = mc_data::registries::ITEM.id_of("minecraft:stone").unwrap() as i32;
        {
            let mut ctx = g.ctx(0);
            for i in 0..2000 {
                let (x, z) = ((i % 45) as f64 * 3.1 - 68.0, (i / 45) as f64 * 3.1 - 68.0);
                let e = crate::entity::types::item::new_item_entity(&mut ctx, Vec3::new(x, -59.0, z), ItemStack::new(stone, 64));
                ctx.add_fresh_entity(e).expect("spawned");
            }
        }
        assert_eq!(g.levels[0].entities.len(), 2000);
        let mut times = Vec::new();
        for _ in 0..400 {
            g.world.game_time += 1;
            let t0 = Instant::now();
            {
                let mut ctx = g.ctx(0);
                super::tick_level(&mut ctx);
            }
            times.push(t0.elapsed());
        }
        assert_eq!(g.levels[0].entities.len(), 2000, "full stacks never merge or despawn this fast");
        let ms = |d: &Duration| d.as_secs_f64() * 1000.0;
        let settled: Vec<f64> = times[100..].iter().map(ms).collect();
        let mut sorted = settled.clone();
        sorted.sort_by(f64::total_cmp);
        let mean = settled.iter().sum::<f64>() / settled.len() as f64;
        let p50 = sorted[sorted.len() / 2];
        let p99 = sorted[sorted.len() * 99 / 100];
        let first: f64 = times[..20].iter().map(ms).sum::<f64>() / 20.0;
        println!("MSPT (2000 item entities, 81 entity-ticking chunks, level tick only): first 20 ticks mean {first:.3} ms; settled mean {mean:.3} ms, p50 {p50:.3} ms, p99 {p99:.3} ms");
        assert!(p50 < 50.0, "a level tick with 2000 items should fit in a 50 ms tick");
    }
}
