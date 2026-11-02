//! In-process test world for block / redstone / fluid tests and the vanilla differential tests:
//! the real `Game` with the vanilla data of the repository's `server.jar`, a flat world, a
//! forced area around the origin, console commands (`/setblock`, `/fill`, `/gamerule`) and
//! single level ticks.
//!
//! OWNERSHIP: agent B (test-only).

use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_data::BlockState;
use mc_protocol::types::BlockPos;
use mc_world::ChunkPos;

use crate::game::Game;

pub struct TestWorld {
    pub g: Game,
    _dir: tempfile::TempDir,
    radius: i32,
    /// Outbound queues of the fake players (kept open; tests may inspect them).
    pub outboxes: Vec<tokio::sync::mpsc::UnboundedReceiver<crate::net::conn::OutMsg>>,
}

/// The official server jar at the repository root (tests skip without it).
pub fn jar() -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    if !p.is_file() {
        eprintln!("skipping: put the official server.jar at the repository root");
        return None;
    }
    Some(p)
}

impl TestWorld {
    /// A flat world (vanilla `minecraft:flat` default preset: bedrock, 2 dirt, grass at y = -61)
    /// with chunks `-radius..=radius` loaded and ticking, `random_tick_speed` 0 and mob
    /// spawning off. `None` without `server.jar`.
    pub fn flat(radius: i32) -> Option<TestWorld> {
        let jar = jar()?;
        // one test world loads at a time: with the whole suite running in parallel, a dozen
        // worlds generating and lighting at once starve each other past the timeout
        static LOADING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _loading = LOADING.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("server.properties"),
            "level-type=minecraft\\:flat\nlevel-seed=1\nview-distance=4\nsimulation-distance=4\ngenerate-structures=false\nspawn-protection=0\n",
        )
        .unwrap();
        let props = crate::config::properties::ServerProperties::load(&dir.path().join("server.properties")).unwrap();
        let lists = crate::config::lists::UserLists::load(dir.path()).unwrap();
        let engine = crate::config::engine::EngineConfig::load(dir.path()).unwrap();
        let (data, source) = crate::data::GameData::load(&jar).unwrap();
        let keypair = mc_protocol::crypto::ServerKeyPair::generate().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let metrics = Arc::new(crate::metrics::Metrics::new());
        let shared =
            Arc::new(crate::shared::Shared::new(dir.path().to_path_buf(), props, lists, data, keypair, None, None, tx, metrics, engine));
        let mut g = Game::new(shared, rx, 2, Arc::from(source)).unwrap();
        let r = radius.max(1);
        g.levels[0].force_area(1, -r, -r, r, r);
        // like vanilla `/forceload` (ChunkMap.FORCED_TICKET_LEVEL = 31): ticking, not only full
        for t in g.levels[0].forced.iter_mut() {
            t.level = crate::chunk::level::PLAYER;
        }
        let area: Vec<ChunkPos> = (-r..=r).flat_map(|x| (-r..=r).map(move |z| ChunkPos::new(x, z))).collect();
        let end = Instant::now() + Duration::from_secs(300);
        while area.iter().any(|c| !g.levels[0].chunks.get(c).is_some_and(|l| l.entities_loaded && l.ready)) {
            assert!(Instant::now() < end, "test chunks did not load");
            g.tick += 1;
            g.chunk_tick();
            g.light_tick();
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut w = TestWorld { g, _dir: dir, radius: r, outboxes: Vec::new() };
        w.run("gamerule random_tick_speed 0");
        w.run("gamerule spawn_mobs false");
        w.run("gamerule advance_weather false");
        w.run("gamerule advance_time false");
        w.update_ticking();
        Some(w)
    }

    fn update_ticking(&mut self) {
        // no players: tick the loaded area as if a player stood at the origin
        let sim = self.radius;
        self.g.levels[0].update_ticking(&[ChunkPos::new(0, 0)], sim);
    }

    /// A console command (vanilla `Commands.performPrefixedCommand` from the server source).
    pub fn run(&mut self, line: &str) {
        crate::game::commands::execute_console(&mut self.g, line);
    }

    /// One server tick of level 0: `TickRateManager.tick`, game time, `ServerLevel.tick`, then
    /// the light engine (like `Game::tick_server`).
    pub fn tick(&mut self) {
        self.g.world.tick_rate.tick();
        if self.g.world.tick_rate.runs_normally() {
            self.g.world.game_time += 1;
        }
        self.update_ticking();
        {
            let mut ctx = self.g.ctx(0);
            crate::game::tick::tick_level(&mut ctx);
        }
        self.g.light_tick();
    }

    pub fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    pub fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.g.levels[0].get_block(x, y, z).unwrap_or(BlockState::AIR)
    }

    /// The block state at a position as vanilla prints it (`minecraft:x[a=b,...]`).
    pub fn state_string(&self, x: i32, y: i32, z: i32) -> String {
        self.block(x, y, z).to_string()
    }

    /// `/setblock x y z state`
    pub fn set(&mut self, x: i32, y: i32, z: i32, state: &str) {
        self.run(&format!("setblock {x} {y} {z} {state}"));
    }

    /// Join a fake player (vanilla join flow; packets go to [`TestWorld::outboxes`]) and put it
    /// at `pos` in `mode` (`"survival"`, `"creative"`, ...). Returns its index in `g.players`.
    pub fn add_player(&mut self, name: &str, pos: (f64, f64, f64), mode: &str) -> usize {
        let (out, rx) = crate::net::conn::Outbound::new();
        self.outboxes.push(rx);
        let conn = 1_000_000 + self.outboxes.len() as u64;
        let profile = mc_protocol::profile::GameProfile { id: uuid::Uuid::new_v4(), name: name.to_owned(), properties: Vec::new() };
        let req = crate::shared::JoinRequest {
            conn,
            profile,
            info: Default::default(),
            out,
            addr: "127.0.0.1:1".parse().unwrap(),
            transferred: false,
        };
        self.g.handle_msg(crate::shared::GameMsg::Join(Box::new(req)));
        let i = self.g.players.iter().position(|p| p.conn == conn).expect("fake player joined");
        self.run(&format!("gamemode {mode} {name}"));
        let p = &mut self.g.players[i];
        p.pos = mc_protocol::types::Vec3::new(pos.0, pos.1, pos.2);
        p.awaiting_teleport = None;
        i
    }

    /// Give player `i` a stack in its main hand (hotbar slot 0).
    pub fn give_main_hand(&mut self, i: usize, stack: crate::item::ItemStack) {
        let p = &mut self.g.players[i];
        p.selected = 0;
        let slot = p.selected_storage_slot();
        p.inventory[slot] = stack;
    }

    /// vanilla `ServerPlayerGameMode.useItemOn` for player `i` clicking `face` of `pos` with
    /// the main hand (hit at the face centre).
    pub fn use_item_on(&mut self, i: usize, pos: BlockPos, face: mc_protocol::types::Direction) -> crate::block::InteractionResult {
        let (dx, dy, dz) = face.offset();
        let location = mc_protocol::types::Vec3::new(
            pos.x as f64 + 0.5 + dx as f64 * 0.5,
            pos.y as f64 + 0.5 + dy as f64 * 0.5,
            pos.z as f64 + 0.5 + dz as f64 * 0.5,
        );
        let hit = crate::block::BlockHit { pos, face, location, inside: false };
        let li = self.g.players[i].level;
        let mut ctx = self.g.ctx(li);
        crate::game::gamemode::use_item_on(&mut ctx, i, true, hit)
    }

    /// vanilla `ServerPlayerGameMode.useItem` (right click in the air) for player `i`'s main
    /// hand, looking with `x_rot` / `y_rot`.
    pub fn use_item(&mut self, i: usize, x_rot: f32, y_rot: f32) -> crate::block::InteractionResult {
        self.g.players[i].x_rot = x_rot;
        self.g.players[i].y_rot = y_rot;
        let li = self.g.players[i].level;
        let mut ctx = self.g.ctx(li);
        crate::item::use_item::use_item(&mut ctx, i, true)
    }

    /// The stack in player `i`'s main hand.
    pub fn main_hand(&self, i: usize) -> crate::item::ItemStack {
        self.g.players[i].held_item().clone()
    }

    pub fn pos(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }
}

/// Assert a block's state string (`minecraft:` prefix optional in `want`).
#[track_caller]
pub fn assert_state(w: &TestWorld, x: i32, y: i32, z: i32, want: &str) {
    let got = w.state_string(x, y, z);
    let want = if want.starts_with("minecraft:") { want.to_owned() } else { format!("minecraft:{want}") };
    assert_eq!(got, want, "block at ({x}, {y}, {z})");
}
