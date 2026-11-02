//! The authoritative tick thread (vanilla `MinecraftServer.runServer` / `tickServer`).

pub mod admin;
pub mod commands;
pub mod ctx;
pub mod dimension;
pub mod gamemode;
pub mod handlers;
pub mod inventory;
pub mod level;
pub mod movement;
pub mod perf_report; // feature D: mcrs:perf/report
pub mod player;
pub mod pregen;
pub mod rpc;
pub mod skins;
pub mod spawn_finder;
pub mod tick;
pub mod tracking;
pub mod world;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use mc_data::BlockState;
use mc_protocol::Component;
use mc_protocol::packets::play::{self, SpawnInfo, info_action};
use mc_protocol::types::Vec3;
use mc_world::ChunkPos;
use mc_worldgen::flat::FlatGenerator;

use crate::chunk::WorldGen;
use sha2::{Digest, Sha256};
use tracing::{error, info, warn};

use crate::item::ItemStack;
use crate::shared::{ConnId, GameMsg, JoinRequest, OnlinePlayer, Shared};
use ctx::{Deferred, EntityIds};
use level::Level;
use player::{Abilities, ChunkSender, INVENTORY_SLOTS, Player, view_positions};
use world::{GeneratorSettings, WorldState};

/// Maximum accepted view-distance (vanilla: 32).
pub const MAX_VIEW_DISTANCE: i32 = 64;
/// vanilla: 20 ticks per second
pub const TICK: Duration = Duration::from_millis(50);
/// vanilla: MinecraftServer autosave period (6000 ticks = 5 minutes)
const AUTOSAVE_TICKS: u64 = 6000;
/// Minimum ticks a chunk stays loaded after no ticket reaches it (then `chunk-cache-size` applies).
const UNLOAD_GRACE_TICKS: u64 = 100;
/// Encoded chunk packets kept for re-sending (shared by all players), per level. ≈ 700 chunks
/// (≈ 33 KB each uncompressed): enough for players near each other; re-encoding is cheap and
/// parallel. 128 MiB held ≈ 160 MiB at view distance 32 (13 % of the server's memory).
const PACKET_CACHE_BYTES: usize = 24 << 20;
/// Full chunks unloaded (saved and dropped) per level and tick at most.
const UNLOAD_PER_TICK: usize = 24;
/// How often finished chunk jobs are collected between ticks.
const CHUNK_PUMP_INTERVAL: Duration = Duration::from_millis(4);

pub struct Game {
    pub shared: Arc<Shared>,
    rx: Receiver<GameMsg>,
    pub tick: u64,
    pub levels: Vec<Level>,
    pub players: Vec<Player>,
    pub world: WorldState,
    pub world_dir: PathBuf,
    /// vanilla Entity.ENTITY_COUNTER (players and entities)
    pub ids: EntityIds,
    /// work queued by gameplay code for the whole game (see `ctx::Deferred`)
    pub deferred: Vec<Deferred>,
    autosave_countdown: u64,
    pub autosave_enabled: bool,
    pub stopping: bool,
    empty_since: Option<Instant>,
    pub pregen: pregen::PregenManager,
    pub view_distance: i32,
    pub simulation_distance: i32,
    pub hashed_seed: i64,
    /// Player loading tickets: entity id → (level, chunk, decoration-key sequence).
    pub player_tickets: std::collections::HashMap<i32, (usize, ChunkPos, u64)>,
    /// Player data written in the background (see `world::PlayerSaves`).
    pub player_saves: world::PlayerSaves,
    /// vanilla `LevelStorageAccess` lock (held while the server runs; checked before saves).
    pub session: Option<mc_anvil::SessionLock>,
    /// New world with `bonus_chest`: placed once the spawn chunk is ready.
    pub bonus_chest_pending: bool,
}

/// vanilla: BiomeManager.obfuscateSeed — first 8 bytes (LE) of SHA-256 of the seed (LE).
pub fn obfuscate_seed(seed: i64) -> i64 {
    let d = Sha256::digest(seed.to_le_bytes());
    i64::from_le_bytes(d[..8].try_into().unwrap())
}

impl Game {
    pub fn new(
        shared: Arc<Shared>,
        rx: Receiver<GameMsg>,
        threads: usize,
        source: Arc<dyn mc_registry::ResourceSource>,
    ) -> anyhow::Result<Game> {
        let props = shared.props.read().clone();
        let world_dir = world::world_dir(&shared.dir, &props.level_name);
        std::fs::create_dir_all(&world_dir)?;
        // pre-26.1 folder layouts need vanilla's FileFixerUpper first (never create a fresh
        // world over them)
        world::check_layout(&world_dir)?;
        let session = mc_anvil::SessionLock::acquire(&world_dir)
            .map_err(|e| anyhow::anyhow!("cannot lock world {}: {e} (is another server running on it?)", world_dir.display()))?;
        let mut world = WorldState::load_or_new(&world_dir, &props, &shared.engine)?;
        let data = shared.data.clone();
        let biomes = Arc::new(data.biome_names.clone());
        let pool = Arc::new(
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads.max(1))
                .thread_name(|i| format!("mcrs-worker-{i}"))
                .start_handler(|_| lower_thread_priority(WORKER_NICE))
                .build()?,
        );
        // parallel work the tick thread waits for (chunk packets): its own small pool at normal
        // priority, so it is never queued behind (niced) generation jobs
        let tick_threads = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 2).clamp(1, 4);
        let tick_pool =
            Arc::new(rayon::ThreadPoolBuilder::new().num_threads(tick_threads).thread_name(|i| format!("mcrs-tickpool-{i}")).build()?);
        let io_threads = shared.engine.threads.io_threads.clamp(1, 64);
        let io_pool = Arc::new(rayon::ThreadPoolBuilder::new().num_threads(io_threads).thread_name(|i| format!("mcrs-io-{i}")).build()?);
        let dim = data
            .dimension_types
            .get("minecraft:overworld")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("overworld dimension type missing from data pack"))?;
        crate::data::install(data.clone());
        crate::block::tags::install(&data.block_tags);
        crate::item::resources::startup(source.clone(), &data.registries, &world_dir, world.seed); // agent C hook
        // vanilla ChunkMap clamps to 2..=32; mcrs allows up to 64 (vanilla clients still request
        // at most 32, and the effective radius is clamp(requested, 2, server)).
        let cap = shared.engine.limits.view_distance_cap.clamp(2, MAX_VIEW_DISTANCE);
        let view = props.view_distance.clamp(2, cap);
        if props.view_distance != view {
            warn!("view-distance {} out of range 2..={cap} (mcrs.toml limits.view-distance-cap); using {view}", props.view_distance);
        }
        // vanilla RegionFileVersion.configure: unknown names fall back to deflate
        let compression = mc_anvil::Compression::from_property(&props.region_file_compression).unwrap_or_else(|| {
            error!(
                "Invalid `region-file-compression` value `{}` in server.properties. Please use one of: deflate, lz4, none",
                props.region_file_compression
            );
            mc_anvil::Compression::Zlib
        });
        let storage_options = mc_anvil::RegionStorageOptions {
            sync: props.sync_chunk_writes,
            compression,
            compression_level: Some(shared.engine.storage.compression_level.min(9)),
            cache_size: shared.engine.cache.region_cache_size.max(1),
            limits: Default::default(),
        };

        // Generators: the complete vanilla pipeline for noise dimensions (structures when
        // generate-structures is on), whole chunks for superflat.
        let registry = if world.generate_structures {
            match mc_worldgen::structure::StructureRegistry::load(source.clone()) {
                Ok(r) => Some(r),
                Err(e) => {
                    error!("structure data could not be loaded ({e:?}); structures will not be generated");
                    None
                }
            }
        } else {
            None
        };
        let noise_gen = |name: &str| -> anyhow::Result<WorldGen> {
            let ids = |b: &str| data.registries.biome_id(b);
            let g = mc_worldgen::NoiseChunkGenerator::new(source.as_ref(), name, world.seed, ids).map_err(|e| anyhow::anyhow!("{e}"))?;
            let Some(reg) = &registry else { return Ok(WorldGen::noise(name, g, None)) };
            // the structure generator owns a separate noise generator (an Arc cycle otherwise)
            let sg_noise =
                mc_worldgen::NoiseChunkGenerator::new(source.as_ref(), name, world.seed, ids).map_err(|e| anyhow::anyhow!("{e}"))?;
            let sg = mc_worldgen::structure::StructureGenerator::new(reg.clone(), sg_noise).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let manager = Arc::new(mc_worldgen::structure::integration::StructureManager::new(sg));
            let hooks = Arc::new(crate::chunk::LockedHooks { inner: manager.clone(), lock: Arc::new(parking_lot::Mutex::new(())) });
            let lock = hooks.lock.clone();
            let g = g.with_structure_hooks(hooks).map_err(|_| anyhow::anyhow!("generator unexpectedly shared"))?;
            Ok(WorldGen::noise(name, g, Some((manager, lock))))
        };
        let pipeline_desc = |structures: bool| {
            format!(
                "vanilla pipeline: {}terrain (noise, aquifers, surface, carvers{}), features, mc-light lighting",
                if structures { "structure starts/references, " } else { "" },
                if structures { ", Beardifier" } else { "" }
            )
        };
        let (overworld_gen, gen_name): (WorldGen, String) = match &world.generator {
            GeneratorSettings::Flat { layers, biome } => {
                let g = flat_generator(layers, biome, &data, dim.min_y, dim.height)?;
                if world.generate_structures {
                    warn!("unimplemented: structures in superflat worlds (villages of the flat preset) are not generated");
                }
                (WorldGen::direct("minecraft:overworld", "minecraft:flat", Arc::new(g)), "minecraft:flat (superflat)".into())
            }
            GeneratorSettings::Noise => match noise_gen("minecraft:overworld") {
                Ok(g) => {
                    let d = pipeline_desc(g.structures.is_some());
                    (g, d)
                }
                Err(e) if world.initialized => {
                    anyhow::bail!("cannot build the noise generator for this existing world: {e:?}");
                }
                Err(e) => {
                    warn!("noise generator unavailable ({e:?}); this NEW world will be SUPERFLAT");
                    let layers = vec![
                        ("minecraft:bedrock".to_string(), 1),
                        ("minecraft:dirt".to_string(), 2),
                        ("minecraft:grass_block".to_string(), 1),
                    ];
                    world.generator = GeneratorSettings::Flat { layers: layers.clone(), biome: "minecraft:plains".into() };
                    let g = flat_generator(&layers, "minecraft:plains", &data, dim.min_y, dim.height)?;
                    (WorldGen::direct("minecraft:overworld", "minecraft:flat", Arc::new(g)), "minecraft:flat (fallback)".into())
                }
            },
        };
        info!("Overworld generator: {gen_name}; seed {}", world.seed);
        let make_level = |name: &str, dim: crate::data::DimensionType, wg: WorldGen, gen_name: String| {
            let mut opts = storage_options.clone();
            let storage = Some(Arc::new(mc_anvil::RegionStorage::with_options(world::region_dir(&world_dir, name), opts.clone())));
            opts.sync = props.sync_chunk_writes;
            let entity_storage = Some(Arc::new(mc_anvil::RegionStorage::with_options(world::entities_dir(&world_dir, name), opts)));
            Level::new(
                name.into(),
                dim,
                Arc::new(wg),
                gen_name,
                storage,
                entity_storage,
                biomes.clone(),
                pool.clone(),
                tick_pool.clone(),
                io_pool.clone(),
                shared.metrics.clone(),
                props.max_chained_neighbor_updates,
                view,
            )
        };
        let overworld = make_level("minecraft:overworld", dim, overworld_gen, gen_name);
        let mut bonus_chest_pending = false;
        let new_world = !world.initialized;
        if new_world {
            // noise worlds: vanilla setInitialSpawn on the pipeline below, once the game exists
            world.spawn = initial_spawn(&overworld.wg);
            world.initialized = true;
            bonus_chest_pending = world.bonus_chest;
        }
        let mut levels = vec![overworld];
        // vanilla WorldPresets: the nether and the end always use their noise settings (also
        // for flat overworlds)
        for name in ["minecraft:the_nether", "minecraft:the_end"] {
            let Some(d) = data.dimension_types.get(name).cloned() else {
                warn!("dimension type {name} missing from the data pack; {name} is not loaded");
                continue;
            };
            match noise_gen(name) {
                Ok(g) => {
                    let desc = pipeline_desc(g.structures.is_some());
                    info!("{name} generator: {desc}");
                    if name == "minecraft:the_end" {
                        info!("unimplemented: the End dragon fight (EndDragonFight) is not simulated; its saved data is kept unchanged");
                    }
                    levels.push(make_level(name, d, g, desc));
                }
                Err(e) => warn!("{name} not loaded: its generator cannot be built ({e:?})"),
            }
        }
        // vanilla ServerLevel.prepareWeather
        for l in levels.iter_mut() {
            if l.can_have_weather() && world.weather.raining {
                l.rain_level = 1.0;
                if world.weather.thundering {
                    l.thunder_level = 1.0;
                }
            }
        }
        session.check().map_err(|e| anyhow::anyhow!("world session lock lost: {e}"))?;
        world.save(&world_dir, props.sync_chunk_writes)?;
        let hashed_seed = obfuscate_seed(world.seed);
        let mut g = Game {
            shared,
            rx,
            tick: 0,
            levels,
            players: Vec::new(),
            world,
            world_dir,
            ids: EntityIds::default(),
            deferred: Vec::new(),
            autosave_countdown: AUTOSAVE_TICKS,
            autosave_enabled: true,
            stopping: false,
            empty_since: Some(Instant::now()),
            pregen: pregen::PregenManager::default(),
            view_distance: view,
            simulation_distance: props.simulation_distance.clamp(2, cap),
            hashed_seed,
            player_tickets: std::collections::HashMap::new(),
            player_saves: world::PlayerSaves::new(io_pool.clone()),
            session: Some(session),
            bonus_chest_pending,
        };
        if new_world {
            if let Some(spawn) = crate::chunk::bonus::initial_spawn(&mut g) {
                g.world.spawn = spawn;
                g.world.save(&g.world_dir, props.sync_chunk_writes)?;
            }
            info!("New world: spawn at {:?}", g.world.spawn);
        }
        Ok(g)
    }

    // ---- main loop -----------------------------------------------------------------------

    /// vanilla: MinecraftServer.runServer — fixed 50 ms ticks, catch up when behind, skip ahead
    /// with a warning when more than 2 s behind.
    pub fn run(mut self) {
        let mut next_tick = Instant::now();
        let mut last_overload_warning = Instant::now();
        self.shared.started.store(true, Ordering::Relaxed);
        self.shared.notify("minecraft:notification/server/started", serde_json::json!({}));
        while !self.stopping {
            // vanilla MinecraftServer.runServer: /tick sprint runs ticks back to back, /tick rate
            // sets the tick length (agent B: ticks::TickRateManager)
            let sprinting = !self.is_paused() && self.world.tick_rate.is_sprinting() && self.check_sprint_this_tick();
            let tick_len = Duration::from_nanos(self.world.tick_rate.nanoseconds_per_tick.max(1) as u64);
            let now = Instant::now();
            if sprinting {
                next_tick = now;
                last_overload_warning = now;
            } else if now > next_tick {
                let behind = now - next_tick;
                // vanilla: OVERLOADED_THRESHOLD (1 s) + 20 ticks, warning interval 10 s + 100 ticks
                if behind > Duration::from_secs(1) + tick_len * 20
                    && next_tick.saturating_duration_since(last_overload_warning) >= Duration::from_secs(10) + tick_len * 100
                {
                    let ticks = (behind.as_nanos() / tick_len.as_nanos()) as u32;
                    warn!("Can't keep up! Is the server overloaded? Running {}ms or {} ticks behind", behind.as_millis(), ticks);
                    // mcrs: which phase was slow (logging & diagnostics)
                    if let Some(b) = crate::logging::take_slowest_tick() {
                        warn!("Slowest tick since the last warning: {b}");
                    }
                    next_tick += tick_len * ticks;
                    last_overload_warning = next_tick;
                }
            }
            if !sprinting {
                next_tick += tick_len;
            }
            let start = Instant::now();
            self.tick_server();
            if sprinting {
                self.world.tick_rate.end_tick_work();
            }
            let work = start.elapsed();
            self.shared.metrics.record_tick(start, work);
            let ents = self.players.len() + self.levels.iter().map(|l| l.entities.len()).sum::<usize>();
            self.shared.perf.end_tick(self.tick, work, ents as u64); // feature D: perf report
            // Wait for the next tick while still processing incoming messages and, like
            // vanilla's waitUntilNextTick (main-thread executor), finished chunk work.
            loop {
                let now = Instant::now();
                if now >= next_tick || self.stopping {
                    break;
                }
                match self.rx.recv_timeout((next_tick - now).min(CHUNK_PUMP_INTERVAL)) {
                    Ok(msg) => self.handle_msg(msg),
                    Err(RecvTimeoutError::Timeout) => {
                        if Instant::now() + Duration::from_millis(1) < next_tick {
                            self.pump_chunks();
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        self.stopping = true;
                        break;
                    }
                }
            }
        }
        self.shutdown();
    }

    fn tick_server(&mut self) {
        self.tick += 1;
        // feature D (perf report): phase timing; `lap.mark` books the time since the last mark
        self.shared.perf.begin_tick(self.tick);
        let mut lap = crate::perf_monitor::Lap::start();
        use crate::perf_monitor::Phase as P;
        let shared = self.shared.clone();
        let pm = &shared.perf;
        while let Ok(msg) = self.rx.try_recv() {
            self.handle_msg(msg);
            if self.stopping {
                return;
            }
        }
        lap.mark(pm, P::Messages);
        let paused = self.is_paused();
        if !paused {
            // vanilla tickServer: tickRateManager.tick(), then clocks / game time only while the
            // game runs normally (/tick freeze) — agent B hook
            self.world.tick_rate.tick();
        }
        if !paused {
            if self.world.tick_rate.runs_normally() {
                self.world.game_time += 1;
                if self.world.rules.bool("minecraft:advance_time") {
                    for c in self.world.clocks.iter_mut() {
                        c.1 += 1;
                    }
                }
            }
            if self.tick.is_multiple_of(20) {
                let p = self.time_packet();
                self.broadcast(&p);
            }
        }
        // chunk pipeline (mcrs generates/loads asynchronously; vanilla's chunk futures complete
        // inside chunkSource.tick): results, promotion to full, ticking-ready chunks
        lap.mark(pm, P::TimeWeather);
        let t_start = Instant::now();
        self.chunk_tick();
        if self.bonus_chest_pending {
            crate::chunk::bonus::try_place(self);
        }
        lap.mark(pm, P::ChunkPipeline);
        let t_chunks = t_start.elapsed();
        // vanilla tickChildren: ServerFunctionManager.tick (#minecraft:load / #minecraft:tick),
        // then levels, connections, the player list (agent C hook: functions)
        if !paused {
            crate::command::functions::tick(self);
            lap.mark(pm, P::Functions);
            self.tick_levels(); // books its own phases (tick.rs)
        }
        lap.skip();
        let t_levels = t_start.elapsed();
        // vanilla light engine runs after the level tick; changed sections go to clients
        self.light_tick();
        lap.mark(pm, P::Light);
        let t_light = t_start.elapsed();
        self.tick_players();
        self.apply_deferred();
        lap.mark(pm, P::Players);
        self.pregen_tick();
        lap.mark(pm, P::Pregen);
        let t_players = t_start.elapsed();
        self.unload_chunks();
        lap.mark(pm, P::Unload);
        let t_unload = t_start.elapsed();
        self.send_chunks();
        lap.mark(pm, P::SendChunks);
        let t_send = t_start.elapsed();
        if t_send > Duration::from_millis(50) {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            let breakdown = format!(
                "tick {}: {:.1} ms (chunk pipeline {:.1}, levels {:.1}, light {:.1}, players+pregen {:.1}, unload {:.1}, send {:.1})",
                self.tick,
                ms(t_send),
                ms(t_chunks),
                ms(t_levels - t_chunks),
                ms(t_light - t_levels),
                ms(t_players - t_light),
                ms(t_unload - t_players),
                ms(t_send - t_unload)
            );
            tracing::debug!("slow {breakdown}");
            crate::logging::note_slow_tick(ms(t_send), breakdown);
        }
        admin::tick(self); // skins/admin integration hook
        if self.tick.is_multiple_of(600) {
            // vanilla: PlayerList.tick — refresh latency every 600 ticks
            let entries: Vec<_> = self.players.iter().map(|p| p.info_entry(true)).collect();
            let pkt = play::PlayerInfoUpdate { actions: info_action::UPDATE_LATENCY, entries };
            self.broadcast(&pkt);
        }
        lap.skip();
        if self.autosave_enabled {
            self.autosave_countdown = self.autosave_countdown.saturating_sub(1);
            if self.autosave_countdown == 0 {
                self.autosave_countdown = AUTOSAVE_TICKS;
                self.save_all(false, false);
            }
            // vanilla ChunkMap.processUnloads → saveChunksEagerly (skipped while save-off, like
            // vanilla's `noSave`); haveTime = the tick has not used its 50 ms budget
            static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
            let now_ms = T0.get_or_init(Instant::now).elapsed().as_millis() as u64;
            let have_time = || t_start.elapsed() < std::time::Duration::from_millis(50);
            let gt = self.world.game_time;
            for l in &mut self.levels {
                l.save_chunks_eagerly(gt, now_ms, &have_time);
            }
        }
        lap.mark(pm, P::Autosave);
        if self.tick.is_multiple_of(20) {
            let mut queued = 0;
            for l in &self.levels {
                self.shared.metrics.set_loaded_chunks(&l.name, l.chunks.len() as u64);
                queued += l.in_flight() as u64;
            }
            // chunks some ticket waits for that are not full yet (pipeline entries)
            self.shared.metrics.chunk_gen_queued.store(queued, Ordering::Relaxed);
            self.shared.metrics.players.store(self.players.len() as u64, Ordering::Relaxed);
            let stored: usize = self.levels.iter().map(|l| l.entities.len()).sum();
            self.shared.metrics.entities.store((self.players.len() + stored) as u64, Ordering::Relaxed);
        }
    }

    /// vanilla `ServerTickRateManager.checkShouldSprintThisTick` incl. the finish report
    /// (`commands.tick.sprint.report` to the console + ops, frozen state restored).
    fn check_sprint_this_tick(&mut self) -> bool {
        match self.world.tick_rate.check_should_sprint_this_tick() {
            Ok(b) => b,
            Err((tps, mspt)) => crate::block::commands::sprint_finished(self, tps, mspt),
        }
    }

    /// vanilla: pause-when-empty-seconds
    fn is_paused(&self) -> bool {
        let secs = self.shared.props.read().pause_when_empty_seconds;
        secs > 0 && self.players.is_empty() && self.empty_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(secs as u64))
    }

    pub fn handle_msg(&mut self, msg: GameMsg) {
        match msg {
            GameMsg::Join(req) => self.join(*req),
            GameMsg::Packet { conn, packet } => {
                if let Some(i) = self.player_index(conn) {
                    handlers::handle_packet(self, i, *packet);
                }
            }
            GameMsg::Disconnected { conn, reason } => {
                if let Some(i) = self.player_index(conn) {
                    self.remove_player(i, &reason);
                }
            }
            GameMsg::KickDuplicate { id, done } => {
                while let Some(i) = self.players.iter().position(|p| p.profile.id == id) {
                    self.players[i].out.disconnect(Component::translatable("multiplayer.disconnect.duplicate_login", vec![]));
                    self.remove_player(i, "duplicate login");
                }
                let _ = done.send(());
            }
            GameMsg::Console(line) => commands::execute_console(self, &line),
            GameMsg::Rpc { method, params, reply } => {
                let r = rpc::handle(self, &method, params);
                let _ = reply.send(r);
            }
            GameMsg::Shutdown => self.stopping = true,
            GameMsg::Task(f) => f(self), // skins/admin integration hook
        }
    }

    pub fn player_index(&self, conn: ConnId) -> Option<usize> {
        self.players.iter().position(|p| p.conn == conn)
    }

    pub fn find_player(&self, name: &str) -> Option<usize> {
        self.players.iter().position(|p| p.profile.name.eq_ignore_ascii_case(name))
    }

    // ---- broadcast helpers ---------------------------------------------------------------

    pub fn broadcast<P: mc_protocol::Packet>(&self, p: &P) {
        let payload = mc_protocol::encode_packet(p);
        for pl in &self.players {
            pl.out.send_payload(payload.clone());
        }
    }

    /// vanilla: PlayerList.broadcastSystemMessage (also logged to the console)
    pub fn broadcast_system(&self, c: Component) {
        info!("[System] {}", c.to_plain());
        self.broadcast(&play::SystemChat { content: c, overlay: false });
    }

    /// Players (indices) that track chunk `pos` in level `li`.
    pub fn chunk_viewers(&self, li: usize, pos: ChunkPos) -> Vec<usize> {
        self.players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.level == li
                    && p.view.is_some_and(|(c, v)| player::is_within_distance(c.x, c.z, v, pos.x, pos.z, true))
                    && !p.sender.pending.contains(&pos)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn time_packet(&self) -> play::SetTime {
        let advancing = self.world.rules.bool("minecraft:advance_time") && !self.is_paused();
        let clocks = self
            .shared
            .data
            .world_clocks()
            .into_iter()
            .map(|(name, id)| play::ClockUpdate {
                clock: id,
                state: play::ClockState {
                    total_ticks: self.world.clock_ticks(&name),
                    partial_tick: 0.0,
                    rate: if advancing { 1.0 } else { 0.0 },
                },
            })
            .collect();
        play::SetTime { game_time: self.world.game_time, clocks }
    }

    pub fn spawn_info(&self, p: &Player) -> SpawnInfo {
        let l = &self.levels[p.level];
        SpawnInfo {
            dimension_type: l.dim.id,
            dimension: l.name.clone(),
            hashed_seed: self.hashed_seed,
            game_mode: p.game_mode.id(),
            previous_game_mode: p.previous_game_mode.map(|g| g as i32),
            is_debug: false,
            is_flat: matches!(self.world.generator, GeneratorSettings::Flat { .. }),
            last_death: None,
            portal_cooldown: 0,
            sea_level: l.sea_level,
        }
    }

    // ---- join / leave ----------------------------------------------------------------------

    fn join(&mut self, req: JoinRequest) {
        let props = self.shared.props.read().clone();
        let id = req.profile.id;
        if self.players.iter().any(|p| p.profile.id == id) {
            req.out.disconnect(Component::translatable("multiplayer.disconnect.duplicate_login", vec![]));
            return;
        }
        let op_level = self.shared.lists.lock().ops.level(&id);
        let entity_id = self.ids.allocate();
        let spawn = self.world.spawn;
        let mut p = Player {
            conn: req.conn,
            entity_id,
            profile: req.profile,
            out: req.out,
            addr: req.addr,
            info: req.info,
            level: 0,
            pos: Vec3::new(spawn.0 as f64 + 0.5, spawn.1 as f64, spawn.2 as f64 + 0.5),
            y_rot: self.world.spawn_yaw,
            x_rot: self.world.spawn_pitch,
            on_ground: true,
            game_mode: self.world.default_game_mode,
            previous_game_mode: None,
            abilities: Abilities::for_mode(self.world.default_game_mode, false),
            op_level,
            joined_at: Instant::now(),
            joined_tick: self.tick,
            keepalive_time: Instant::now(),
            keepalive_pending: false,
            keepalive_challenge: 0,
            latency: 0,
            teleport_id: 0,
            awaiting_teleport: None,
            awaiting_teleport_tick: 0,
            client_loaded: false,
            client_load_ticks: 0,
            received_position_this_tick: false,
            move_packets: 0,
            known_move_packets: 0,
            first_good: Vec3::ZERO,
            last_good: Vec3::ZERO,
            connection_ticks: 0,
            client_is_floating: false,
            above_ground_ticks: 0,
            horizontal_collision: false,
            vertical_collision_below: false,
            view: None,
            sender: ChunkSender::default(),
            inventory: vec![ItemStack::EMPTY; INVENTORY_SLOTS],
            selected: 0,
            inventory_menu: crate::menu::Menu::inventory(),
            container_menu: None,
            container_counter: 0,
            experience_level: 0,
            experience_progress: 0.0,
            total_experience: 0,
            take_xp_delay: 0,
            last_sent_exp: -1,
            swing: player::SwingState::default(),
            random: mc_worldgen::random::LegacyRandom::new(rand::random()),
            game_mode_state: gamemode::GameModeState::default(),
            ack_sequence: -1,
            sneaking: false,
            sprinting: false,
            last_action: Instant::now(),
            chat_spam: 0,
            drop_spam: 0,
            last_equipment: Vec::new(),
            tracking: HashSet::new(),
            tracked: tracking::TrackedState::for_kind(crate::entity::types::kind("minecraft:player")),
            entity_data_dirty: false,
            tracking_dirty: true,
            last_sent_data: Vec::new(),
            health: 20.0,
            food: 20,
            saturation: 5.0,
            saved_raw: mc_nbt::Compound::new(),
            removed: false,
            combat: crate::combat::PlayerCombat::new(),
        };
        let saved = match self.player_saves.pending(&id) {
            // written by this server moments ago and not on disk yet (quick rejoin)
            Some(snap) => Ok(Some((*snap).clone())),
            None => world::load_player(&self.world_dir, &id),
        };
        match saved {
            Ok(Some(saved)) => {
                inventory::apply_saved(&mut p, &saved);
                // vanilla: the saved Dimension (unknown/unloaded dimensions fall back to the
                // overworld spawn)
                if let Some(d) = saved.get("Dimension").and_then(|v| v.as_str()) {
                    match self.level_index(d) {
                        Some(li) => p.level = li,
                        None => {
                            warn!("{} was in unknown dimension {d}; moving to the overworld spawn", p.profile.name);
                            p.pos = Vec3::new(spawn.0 as f64 + 0.5, spawn.1 as f64, spawn.2 as f64 + 0.5);
                        }
                    }
                }
                p.saved_raw = saved;
            }
            Ok(None) => {
                // vanilla PrepareSpawnTask: a new player appears at PlayerSpawnFinder.findSpawn
                p.pos = self.find_world_spawn(entity_id as u64);
            }
            Err(e) => {
                error!("Refusing login of {}: player data is unreadable and will not be overwritten: {e}", p.profile.name);
                p.out.disconnect(Component::translatable("multiplayer.disconnect.invalid_player_data", vec![]));
                return;
            }
        }
        if props.force_gamemode {
            p.game_mode = self.world.default_game_mode;
            p.abilities = Abilities::for_mode(p.game_mode, false);
        }
        p.first_good = p.pos;
        p.last_good = p.pos;
        skins::on_join(self, &mut p); // skins hook: saved skin into the profile before it is broadcast
        let addr = if props.log_ips { p.addr.to_string() } else { "<ip address withheld>".into() };
        info!("{}[/{}] logged in with entity id {} at ({}, {}, {})", p.profile.name, addr, p.entity_id, p.pos.x, p.pos.y, p.pos.z);
        {
            let mut lists = self.shared.lists.lock();
            lists.usercache.touch(&id, &p.profile.name);
            let _ = lists.usercache.save_compact();
        }

        // vanilla: PlayerList.placeNewPlayer packet order
        p.send(&play::Login {
            player_id: p.entity_id,
            hardcore: self.world.hardcore,
            levels: self.levels.iter().map(|l| l.name.clone()).collect(),
            max_players: props.max_players,
            chunk_radius: self.view_distance,
            simulation_distance: self.simulation_distance,
            reduced_debug_info: self.world.rules.bool("minecraft:reduced_debug_info"),
            show_death_screen: !self.world.rules.bool("minecraft:immediate_respawn"),
            do_limited_crafting: self.world.rules.bool("minecraft:limited_crafting"),
            spawn: self.spawn_info(&p),
            online_mode: props.online_mode,
            enforces_secure_chat: false,
        });
        p.send(&play::ChangeDifficulty { difficulty: self.world.difficulty as i32, locked: self.world.difficulty_locked });
        p.send(&p.abilities.packet());
        p.send(&play::SetHeldSlot { slot: p.selected as i32 });
        p.send(&play::UpdateRecipes { raw: vec![0, 0] });
        // vanilla: sendPlayerPermissionLevel → entity event 24..=28
        p.send(&play::EntityEvent { entity_id: p.entity_id, event: (24 + p.op_level.clamp(0, 4)) as i8 });
        p.send(&commands::commands_packet_for(&self.shared, p.op_level));
        let joined = Component::translatable("multiplayer.player.joined", vec![Component::text(p.profile.name.clone())]).color("yellow");
        self.broadcast_system(joined);
        let (pos, yr, xr) = (p.pos, p.y_rot, p.x_rot);
        p.teleport(self.tick, pos, yr, xr);
        p.send(&play::ServerData { motd: Component::text(props.motd.clone()), icon: self.icon_bytes() });
        let mut entries: Vec<_> = self.players.iter().map(|o| o.info_entry(true)).collect();
        entries.push(p.info_entry(true));
        let all = info_action::ADD_PLAYER
            | info_action::INITIALIZE_CHAT
            | info_action::UPDATE_GAME_MODE
            | info_action::UPDATE_LISTED
            | info_action::UPDATE_LATENCY
            | info_action::UPDATE_DISPLAY_NAME
            | info_action::UPDATE_LIST_ORDER
            | info_action::UPDATE_HAT;
        p.send(&play::PlayerInfoUpdate { actions: all, entries: entries[..entries.len() - 1].to_vec() });
        let me = play::PlayerInfoUpdate { actions: all, entries: vec![p.info_entry(true)] };
        self.broadcast(&me);
        p.send(&me);
        // vanilla: sendLevelInfo
        p.send(&play::InitializeBorder {
            center_x: 0.0,
            center_z: 0.0,
            old_size: 59_999_968.0,
            new_size: 59_999_968.0,
            lerp_time: 0,
            absolute_max_size: props.max_world_size,
            warning_blocks: 5,
            warning_time: 300, // vanilla 26.3 WorldBorder default
        });
        p.send(&self.time_packet());
        // vanilla ServerTickRateManager.updateJoiningPlayer (agent B hook)
        p.send(&self.world.tick_rate.state_packet());
        p.send(&self.world.tick_rate.step_packet());
        p.send(&play::SetDefaultSpawnPosition {
            pos: play::GlobalPos {
                dimension: "minecraft:overworld".into(),
                pos: mc_protocol::types::BlockPos::new(spawn.0, spawn.1, spawn.2),
            },
            yaw: self.world.spawn_yaw,
            pitch: self.world.spawn_pitch,
        });
        p.send(&play::GameEvent { event: play::game_event::LEVEL_CHUNKS_LOAD_START, param: 0.0 });
        p.send(&play::TickingState { tick_rate: 20.0, frozen: false });
        p.send(&play::TickingStep { steps: 0 });
        {
            // vanilla initMenu(inventoryMenu) → sendAllDataToRemote
            let mut m = std::mem::replace(&mut p.inventory_menu, crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()));
            m.send_all_for_player(&p, &self.shared.data);
            p.inventory_menu = m;
        }
        // vanilla UpdateRecipes + sendInitialRecipeBook (agent C hook)
        crate::advancement::recipe_book::send_on_join(&p);
        p.send(&play::SetEntityData { id: p.entity_id, values: vec![(16, play::EntityDataValue::Byte(p.info.model_customisation as i8))] });
        p.last_sent_data = entity_data(&p);
        p.last_equipment = Vec::new();
        p.send(&play::SetHealth { health: p.health, food: p.food, saturation: p.saturation });
        p.last_sent_exp = p.total_experience;
        p.send(&play::SetExperience { progress: p.experience_progress, level: p.experience_level, total: p.total_experience });

        self.shared.notify(
            "minecraft:notification/players/joined",
            serde_json::json!({ "player": { "id": id.to_string(), "name": p.profile.name } }),
        );
        self.players.push(p);
        self.empty_since = None;
        self.refresh_online();
        let i = self.players.len() - 1;
        self.update_view(i);
    }

    fn icon_bytes(&self) -> Option<Vec<u8>> {
        use base64::Engine;
        let f = self.shared.favicon.as_ref()?;
        base64::engine::general_purpose::STANDARD.decode(f.strip_prefix("data:image/png;base64,")?).ok()
    }

    pub fn refresh_online(&self) {
        *self.shared.online.write() = self
            .players
            .iter()
            .map(|p| OnlinePlayer { id: p.profile.id, name: p.profile.name.clone(), allows_listing: p.info.allows_listing })
            .collect();
    }

    /// vanilla: PlayerList.remove + ServerGamePacketListenerImpl.onDisconnect
    pub fn remove_player(&mut self, i: usize, reason: &str) {
        // vanilla PlayerList.remove: save first, then Player.remove (inventoryMenu.removed +
        // doCloseContainer: carried/crafting-grid items of a removed player are dropped)
        let sync = self.shared.props.read().sync_chunk_writes;
        let t0 = Instant::now();
        {
            let p = &self.players[i];
            let nbt = inventory::player_nbt(p, &self.levels[p.level].name);
            self.player_saves.save(&self.world_dir, p.profile.id, nbt, sync);
        }
        let t_save = t0.elapsed();
        self.players[i].removed = true;
        {
            let li = self.players[i].level;
            let mut ctx = self.ctx(li);
            let mut inv = std::mem::replace(
                &mut ctx.players[i].inventory_menu,
                crate::menu::Menu::new(0, crate::menu::MenuKind::Inventory, Vec::new()),
            );
            inv.removed(&mut ctx, i);
            ctx.players[i].inventory_menu = inv;
            if let Some(mut m) = ctx.players[i].container_menu.take() {
                m.removed(&mut ctx, i);
            }
        }
        let eid = self.players[i].entity_id;
        let li = self.players[i].level;
        for h in self.levels[li].entities.handles() {
            if let Some(e) = self.levels[li].entities.get_mut(h) {
                e.base.tracked.seen_by.retain(|(id, _)| *id != eid);
            }
        }
        let p = self.players.remove(i);
        skins::on_disconnect(self, p.profile.id); // skins hook
        crate::item::resources::player_left(&p.profile.id); // agent C hook
        info!("{} lost connection: {reason}", p.profile.name);
        let left = Component::translatable("multiplayer.player.left", vec![Component::text(p.profile.name.clone())]).color("yellow");
        self.broadcast_system(left);
        self.broadcast(&play::PlayerInfoRemove { ids: vec![p.profile.id] });
        for o in &mut self.players {
            if o.tracking.remove(&p.entity_id) {
                o.send(&play::RemoveEntities { ids: vec![p.entity_id] });
            }
        }
        // release chunk views
        if let Some((c, v)) = p.view {
            let tick = self.tick;
            let level = &mut self.levels[p.level];
            for pos in view_positions(c, v) {
                if let Some(ch) = level.chunks.get_mut(&pos) {
                    ch.viewers = ch.viewers.saturating_sub(1);
                    if ch.viewers == 0 {
                        ch.unviewed_since = Some(tick);
                    }
                }
            }
        }
        self.shared.notify(
            "minecraft:notification/players/left",
            serde_json::json!({ "player": { "id": p.profile.id.to_string(), "name": p.profile.name } }),
        );
        if self.players.is_empty() {
            self.empty_since = Some(Instant::now());
        }
        self.refresh_online();
        if t0.elapsed() > Duration::from_millis(20) {
            tracing::debug!("remove_player {}: {:?} (player data save {t_save:?})", p.profile.name, t0.elapsed());
        }
    }

    /// Forget everything the client of player `i` was shown (call after sending it a Respawn
    /// packet outside `change_dimension`, e.g. a skin refresh): entities are paired again by the
    /// next tracking pass.
    pub fn reset_client_entities(&mut self, i: usize) {
        let eid = self.players[i].entity_id;
        let li = self.players[i].level;
        for h in self.levels[li].entities.handles() {
            if let Some(e) = self.levels[li].entities.get_mut(h) {
                e.base.tracked.seen_by.retain(|(id, _)| *id != eid);
            }
        }
        let others: Vec<i32> = self.players.iter().map(|p| p.entity_id).collect();
        self.players[i].tracking.retain(|id| others.contains(id));
        self.players[i].tracking_dirty = true;
    }

    // ---- chunks --------------------------------------------------------------------------

    /// vanilla: ChunkMap.updateChunkTracking / applyChunkTrackingView
    pub fn update_view(&mut self, i: usize) {
        let center = self.players[i].chunk_pos();
        let vd = self.players[i].view_distance(self.view_distance);
        let prev = self.players[i].view;
        if prev == Some((center, vd)) {
            return;
        }
        let li = self.players[i].level;
        if prev.map(|(c, _)| c) != Some(center) {
            self.players[i].send(&play::SetChunkCacheCenter { x: center.x, z: center.z });
        }
        let tick = self.tick;
        let new: crate::chunk::PosSet = view_positions(center, vd).collect();
        let old: crate::chunk::PosSet = prev.map(|(c, v)| view_positions(c, v).collect()).unwrap_or_default();
        let level = &mut self.levels[li];
        let p = &mut self.players[i];
        for pos in old.difference(&new) {
            // vanilla: PlayerChunkSender.dropChunk
            if !p.sender.pending.remove(pos) {
                p.send(&play::ForgetLevelChunk { pos: pos.as_long() });
            }
            if let Some(ch) = level.chunks.get_mut(pos) {
                ch.viewers = ch.viewers.saturating_sub(1);
                if ch.viewers == 0 {
                    ch.unviewed_since = Some(tick);
                }
            }
        }
        for pos in new.difference(&old) {
            // vanilla markChunkPendingToSend: sent once the chunk is ticking-ready
            p.sender.pending.insert(*pos);
            if let Some(ch) = level.chunks.get_mut(pos) {
                ch.viewers += 1;
                ch.unviewed_since = None;
            }
        }
        p.view = Some((center, vd));
    }

    pub(crate) fn on_chunk_loaded(&mut self, li: usize, pos: ChunkPos, entities: Vec<mc_nbt::Compound>) {
        // live block entities + scheduled ticks (vanilla LevelChunk post-load), then the
        // chunk's entities (vanilla PersistentEntitySectionManager loading)
        let game_time = self.world.game_time;
        self.levels[li].activate_chunk(pos, game_time);
        crate::entity::poi::on_chunk_loaded(&mut self.levels[li], pos); // agent A2 hook
        let already = self.levels[li].chunks.get(&pos).is_some_and(|c| c.entities_loaded);
        if !already {
            let seed = self.world.seed;
            for rec in entities {
                let id = self.ids.allocate();
                let Some(mut e) = crate::entity::persist::load(&rec, id, seed) else { continue };
                if (crate::physics::floor(e.base.pos.x) >> 4, crate::physics::floor(e.base.pos.z) >> 4) != (pos.x, pos.z) {
                    // vanilla keeps entities saved in the wrong chunk where they are
                    tracing::debug!("entity {:?} saved in chunk {pos} lies outside it", e.base.kind);
                }
                let b = &e.base;
                let (p, d, yr, xr, hr, og) = (b.pos, b.delta, b.y_rot, b.x_rot, b.y_head_rot, b.on_ground);
                e.base.tracked.init_sync(p, d, yr, xr, hr, og);
                if self.levels[li].entities.add(e).is_none() {
                    // vanilla: "UUID of added entity already exists" → the duplicate is skipped
                    tracing::warn!("skipping entity with duplicate UUID in chunk {pos}");
                }
            }
            if let Some(c) = self.levels[li].chunks.get_mut(&pos) {
                c.entities_loaded = true;
            }
        }
        let mut viewers = 0;
        for p in self.players.iter_mut() {
            if p.level == li && p.view.is_some_and(|(c, v)| player::is_within_distance(c.x, c.z, v, pos.x, pos.z, true)) {
                p.sender.pending.insert(pos);
                viewers += 1;
            }
        }
        let tick = self.tick;
        if let Some(ch) = self.levels[li].chunks.get_mut(&pos) {
            ch.viewers = viewers;
            ch.unviewed_since = if viewers > 0 { None } else { Some(tick) };
        }
    }

    /// Unload full chunks no ticket reaches (vanilla: holders above `MAX_LEVEL` are dropped),
    /// keeping up to `chunk-cache-size` of the ones players used; bound the packet cache.
    pub(crate) fn unload_chunks(&mut self) {
        let cache = self.shared.engine.cache.chunk_cache_size;
        let game_time = self.world.game_time;
        let trim = self.tick.is_multiple_of(20);
        for level in &mut self.levels {
            // a bounded number per tick (saving snapshots costs tick time)
            // it scans and sorts all loaded chunks: every tick while a backlog is being unloaded,
            // otherwise every 10 ticks (unloads shift by < 0.5 s against the 100-tick grace)
            if level.unload_backlog || self.tick.is_multiple_of(10) {
                let n = level.unload_unneeded(self.tick, UNLOAD_GRACE_TICKS, cache, game_time, UNLOAD_PER_TICK).len();
                level.unload_backlog = n == UNLOAD_PER_TICK;
            }
            if trim {
                level.trim_packet_cache(PACKET_CACHE_BYTES);
            }
        }
    }

    /// vanilla: PlayerChunkSender.sendNextChunks for every player (encoding in parallel).
    fn send_chunks(&mut self) {
        // vanilla ChunkMap.move (from handleMovePlayer): the tracking view follows the player's
        // chunk. The move handler's own check compares positions taken after the server-side
        // `Entity.move`, so it never saw a chunk change; this keeps every view current (no-op
        // when the chunk and view distance are unchanged).
        for i in 0..self.players.len() {
            if !self.players[i].removed {
                self.update_view(i);
            }
        }
        let mut plans: Vec<(usize, Vec<ChunkPos>)> = Vec::new();
        for (i, p) in self.players.iter_mut().enumerate() {
            let quota = p.sender.begin_batch();
            if quota == 0 {
                continue;
            }
            let center = p.chunk_pos();
            let level = &self.levels[p.level];
            let mut avail: Vec<ChunkPos> = p.sender.pending.iter().copied().filter(|c| level.is_sendable(*c)).collect();
            avail.sort_by_key(|c| {
                let dx = (c.x - center.x) as i64;
                let dz = (c.z - center.z) as i64;
                dx * dx + dz * dz
            });
            avail.truncate(quota);
            if avail.is_empty() {
                continue;
            }
            for c in &avail {
                p.sender.pending.remove(c);
            }
            plans.push((i, avail));
        }
        if plans.is_empty() {
            return;
        }
        for li in 0..self.levels.len() {
            let all: Vec<ChunkPos> =
                plans.iter().filter(|(i, _)| self.players[*i].level == li).flat_map(|(_, v)| v.iter().copied()).collect();
            self.levels[li].encode_missing(&all);
        }
        for (i, chunks) in plans {
            let li = self.players[i].level;
            let p = &self.players[i];
            p.send(&play::ChunkBatchStart {});
            let mut n = 0;
            let tick = self.tick;
            for c in &chunks {
                if let Some(bytes) = self.levels[li].chunk_packet(*c, tick) {
                    p.out.send_shared(bytes);
                    n += 1;
                }
            }
            p.send(&play::ChunkBatchFinished { batch_size: n });
            self.shared.metrics.chunks_sent.fetch_add(n as u64, Ordering::Relaxed);
            self.players[i].sender.sent_batch(chunks.len());
        }
    }

    // ---- per-player tick -------------------------------------------------------------------

    /// vanilla tickConnection: `ServerGamePacketListenerImpl.tick` for every player (block
    /// change acks, `tickPlayer` → `ServerPlayer.doTick`, floating check, keep-alive, spam
    /// throttles, idle kick).
    fn tick_players(&mut self) {
        let idle_minutes = self.shared.props.read().player_idle_timeout;
        let paused = self.is_paused();
        let mut i = 0;
        while i < self.players.len() {
            // vanilla: send the pending BlockChangedAck first
            {
                let p = &mut self.players[i];
                if p.ack_sequence >= 0 {
                    p.send(&play::BlockChangedAck { sequence: p.ack_sequence });
                    p.ack_sequence = -1;
                }
            }
            if !paused {
                // vanilla tickPlayer: resetPosition, doTick, counters, floating kick
                {
                    let p = &mut self.players[i];
                    p.first_good = p.pos;
                    p.last_good = p.pos;
                }
                let li = self.players[i].level;
                {
                    let mut ctx = self.ctx(li);
                    tick::player_do_tick(&mut ctx, i);
                }
                self.apply_deferred();
                if i >= self.players.len() {
                    break;
                }
                let p = &mut self.players[i];
                p.connection_ticks += 1;
                p.known_move_packets = p.move_packets;
                if movement::tick_floating(self, i) {
                    continue; // kicked
                }
            }
            let p = &mut self.players[i];
            // vanilla: keepConnectionAlive (15 s interval; pending at next interval = timeout)
            let mut kick: Option<Component> = None;
            if p.keepalive_time.elapsed() >= Duration::from_secs(15) {
                if p.keepalive_pending {
                    kick = Some(Component::translatable("disconnect.timeout", vec![]));
                } else {
                    p.keepalive_pending = true;
                    p.keepalive_time = Instant::now();
                    p.keepalive_challenge = chrono::Utc::now().timestamp_millis();
                    p.send(&play::KeepAlive { id: p.keepalive_challenge });
                }
            }
            // vanilla chatSpamThrottler / commandSpamThrottler / dropSpamThrottler.tick()
            if p.chat_spam > 0 {
                p.chat_spam -= 1;
            }
            if p.drop_spam > 0 {
                p.drop_spam -= 1;
            }
            if kick.is_none() && idle_minutes > 0 && p.last_action.elapsed() > Duration::from_secs(idle_minutes as u64 * 60) {
                kick = Some(Component::translatable("multiplayer.disconnect.idling", vec![]));
            }
            if kick.is_none() && p.out.is_closed() {
                kick = Some(Component::text("Disconnected"));
            }
            if let Some(reason) = kick {
                self.players[i].out.disconnect(reason.clone());
                self.remove_player(i, &reason.to_plain());
                continue;
            }
            i += 1;
        }
    }

    /// Send a packet to everyone tracking player `t` (not to `t` itself).
    pub fn send_to_trackers<P: mc_protocol::Packet>(&self, t: usize, p: &P) {
        let eid = self.players[t].entity_id;
        let payload = mc_protocol::encode_packet(p);
        for (i, o) in self.players.iter().enumerate() {
            if i != t && o.tracking.contains(&eid) {
                o.out.send_payload(payload.clone());
            }
        }
    }

    // ---- saving / shutdown -------------------------------------------------------------------

    /// vanilla: MinecraftServer.saveEverything / autoSave
    pub fn save_all(&mut self, flush: bool, log: bool) {
        self.shared.notify("minecraft:notification/server/saving", serde_json::json!({}));
        if log {
            info!("Saving the game (this may take a moment!)");
        }
        let sync = self.shared.props.read().sync_chunk_writes || flush;
        // vanilla LevelStorageAccess.checkLock before saving: never write a world another
        // process may own now
        let lock_ok = match self.session.as_ref().map(|s| s.check()) {
            Some(Err(e)) => {
                error!("Not saving: {e}");
                false
            }
            _ => true,
        };
        for l in &self.levels {
            l.save_allowed.store(lock_ok, Ordering::Relaxed);
        }
        if !lock_ok {
            self.shared.notify("minecraft:notification/server/saved", serde_json::json!({}));
            return;
        }
        for i in 0..self.players.len() {
            let p = &self.players[i];
            let nbt = inventory::player_nbt(p, &self.levels[p.level].name);
            self.player_saves.save(&self.world_dir, p.profile.id, nbt, sync);
        }
        if flush {
            self.player_saves.wait();
        }
        let online: Vec<uuid::Uuid> = self.players.iter().map(|p| p.profile.id).collect();
        crate::item::resources::save_all(sync, &online); // agent C hook
        let mut n = 0;
        for l in &mut self.levels {
            n += l.save_chunks(false, flush, self.world.game_time);
            crate::entity::poi::save_all(l, flush); // agent A2 hook
        }
        if let Err(e) = self.world.save(&self.world_dir, sync) {
            error!("Failed to save level data: {e}");
        }
        if let Err(e) = self.shared.lists.lock().save_all() {
            error!("Failed to save user lists: {e}");
        }
        if log {
            info!("Saved the game ({n} chunks)");
        }
        self.shared.notify("minecraft:notification/server/saved", serde_json::json!({}));
    }

    fn shutdown(&mut self) {
        info!("Stopping server");
        self.shared.notify("minecraft:notification/server/stopping", serde_json::json!({}));
        self.shared.running.store(false, Ordering::Relaxed);
        for p in &self.players {
            p.out.disconnect(Component::translatable("multiplayer.disconnect.server_shutdown", vec![]));
        }
        self.save_all(true, true);
        for l in &self.levels {
            // vanilla RegionFileStorage.close: pad, fsync, close
            l.close_storage();
        }
        self.players.clear();
        self.refresh_online();
        // Let writer tasks flush the disconnect packets.
        std::thread::sleep(Duration::from_millis(200));
    }

    fn pregen_tick(&mut self) {
        pregen::tick(self);
    }
}

/// Provisional spawn of a new world: superflat = the top of column (0, 0); noise worlds get the
/// vanilla search (`chunk::bonus::initial_spawn`) right after; this spiral of dry-land columns on
/// the noise surface is only the fallback if that search cannot run.
fn initial_spawn(wg: &WorldGen) -> (i32, i32, i32) {
    use mc_worldgen::proto::Hm;
    if let Some(n) = &wg.noise {
        let sea = wg.sea_level;
        for i in 0..(129u64 * 129) {
            let p = pregen::spiral(ChunkPos::new(0, 0), i);
            let (x, z) = (p.x * 16 + 8, p.z * 16 + 8);
            let surface = n.base_height(x, z, Hm::WorldSurfaceWg);
            let floor = n.base_height(x, z, Hm::OceanFloorWg);
            if surface == floor && surface > sea {
                return (x, surface, z);
            }
        }
        return (8, n.base_height(8, 8, Hm::WorldSurfaceWg), 8);
    }
    let Some(g) = &wg.direct else { return (0, wg.sea_level, 0) };
    let c = g.generate(ChunkPos::new(0, 0));
    for y in (c.min_y..=c.max_y()).rev() {
        if !c.get_block(0, y, 0).is_air() {
            return (0, y + 1, 0);
        }
    }
    (0, c.min_y, 0)
}

fn flat_generator(
    layers: &[(String, i32)],
    biome: &str,
    data: &crate::data::GameData,
    min_y: i32,
    height: u32,
) -> anyhow::Result<FlatGenerator> {
    let biome_id = data.registries.biome_id(biome).ok_or_else(|| anyhow::anyhow!("unknown biome {biome} in flat settings"))?;
    let mut l = Vec::new();
    for (b, h) in layers {
        let s = BlockState::parse(b).ok_or_else(|| anyhow::anyhow!("unknown block {b} in flat settings"))?;
        l.push((s, (*h).max(0) as u32));
    }
    Ok(FlatGenerator { min_y, height, layers: l, biome: biome_id })
}

/// Entity data of a player as seen by others: shared flags, pose, skin layers, main hand.
pub fn entity_data(t: &Player) -> Vec<(u8, play::EntityDataValue)> {
    let mut flags = 0i8;
    if t.sneaking {
        flags |= 0x02;
    }
    if t.sprinting {
        flags |= 0x08;
    }
    if t.combat.fall_flying {
        flags |= 0x80u8 as i8;
    }
    // vanilla Pose ordinals: STANDING 0, FALL_FLYING 1, CROUCHING 5 (updatePlayerPose)
    let pose = if t.combat.fall_flying {
        1
    } else if t.sneaking {
        5
    } else {
        0
    };
    vec![
        (0, play::EntityDataValue::Byte(flags)),
        (6, play::EntityDataValue::Pose(pose)),
        (15, play::EntityDataValue::Arm(t.info.main_hand)),
        (16, play::EntityDataValue::Byte(t.info.model_customisation as i8)),
    ]
}

/// Niceness of the generation/serialization workers: the tick thread (nice 0) wins a CPU it shares
/// with them, so a busy pool does not stretch ticks (the work itself is unchanged).
const WORKER_NICE: i32 = 10;

/// Raise the calling thread's nice value (Linux: per thread). Best effort.
fn lower_thread_priority(nice: i32) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain syscall on the calling thread (`who = 0`), no memory is passed.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, nice);
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = nice;
}

impl Game {
    /// vanilla `PlayerSpawnFinder.findSpawn(overworld, respawnData.pos())` (QA-3): a safe
    /// column within the `respawn_radius` game rule of the world spawn.
    pub fn find_world_spawn(&self, seed: u64) -> Vec3 {
        let s = self.world.spawn;
        let radius = match self.world.rules.get("minecraft:respawn_radius") {
            Some(world::RuleValue::Int(i)) => *i,
            _ => 10,
        };
        let adventure = self.world.default_game_mode == crate::config::properties::GameMode::Adventure;
        // vanilla uses a thread-local random offset; mix the caller's seed with the clock
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64).unwrap_or(0);
        let seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ nanos;
        spawn_finder::find_spawn(&self.levels[0], mc_protocol::types::BlockPos::new(s.0, s.1, s.2), radius, adventure, seed)
    }
}
