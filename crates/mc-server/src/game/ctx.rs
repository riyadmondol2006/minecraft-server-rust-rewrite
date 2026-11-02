//! `Ctx`: the mutable view of one dimension that gameplay code runs against (vanilla's
//! `ServerLevel` + its `MinecraftServer`, as seen from block/entity/menu code).
//!
//! OWNERSHIP: architect (core). Agents add *methods* in their own modules through
//! `impl Ctx<'_> { ... }` blocks (e.g. `block/update.rs`, `entity/spawn.rs`); adding *fields*
//! goes through a STATUS.md request.
//!
//! Threading: only the tick thread creates a `Ctx` (from `Game::ctx`). Nothing in it is `Send`
//! across threads; worker pools receive owned snapshots instead.

use std::sync::Arc;

use mc_data::BlockState;
use mc_protocol::Packet;
use mc_protocol::types::{BlockPos, Vec3};
use mc_world::ChunkPos;

use super::level::Level;
use super::player::Player;
use super::world::WorldState;
use crate::shared::Shared;

/// vanilla `Entity.ENTITY_COUNTER`: network entity ids shared by players and entities.
#[derive(Debug)]
pub struct EntityIds {
    next: i32,
}

impl Default for EntityIds {
    fn default() -> Self {
        EntityIds { next: 1 }
    }
}

impl EntityIds {
    /// vanilla: ENTITY_COUNTER.incrementAndGet() (wraps like a Java int)
    pub fn allocate(&mut self) -> i32 {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        if self.next == 0 {
            self.next = 1;
        }
        id
    }
}

/// Work that needs the whole `Game` (other dimensions, the player list); queued by gameplay code
/// and applied by `Game` right after the code that queued it returns.
// A short-lived queue of a few entries per tick; boxing the large variant buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Deferred {
    /// vanilla `ServerPlayer.teleport(TeleportTransition)` to another dimension.
    ChangeDimension { player: uuid::Uuid, to_level: usize, pos: Vec3, y_rot: f32, x_rot: f32 },
    /// Disconnect a player (vanilla `connection.disconnect`).
    Kick { player: uuid::Uuid, reason: mc_protocol::Component },
    /// vanilla `Entity.handlePortal` → `teleportToPortalDestination` (`entity::portal`): a player
    /// or an entity (by UUID) of level `level` went through a portal entered at `entry`.
    Portal {
        player: Option<uuid::Uuid>,
        entity: Option<uuid::Uuid>,
        level: usize,
        kind: crate::entity::portal::PortalKind,
        entry: mc_protocol::types::BlockPos,
    },
}

/// vanilla `SoundSource` ordinals (network enum).
pub mod sound_source {
    pub const MASTER: i32 = 0;
    pub const WEATHER: i32 = 3;
    pub const BLOCKS: i32 = 4;
    pub const HOSTILE: i32 = 5;
    pub const NEUTRAL: i32 = 6;
    pub const PLAYERS: i32 = 7;
    pub const AMBIENT: i32 = 8;
}

/// Mutable access to one dimension and the server state gameplay code may touch.
pub struct Ctx<'a> {
    /// Index of `level` in `Game::levels`.
    pub li: usize,
    pub level: &'a mut Level,
    /// All online players (any dimension; check `p.level == li`). Never add or remove players
    /// through this; queue a [`Deferred`] instead.
    pub players: &'a mut Vec<Player>,
    /// Game rules, time, weather, spawn, difficulty (vanilla `ServerLevelData` + rules).
    pub world: &'a mut WorldState,
    pub shared: &'a Arc<Shared>,
    pub ids: &'a mut EntityIds,
    /// Server tick counter (vanilla `MinecraftServer.tickCount`).
    pub tick: u64,
    pub deferred: &'a mut Vec<Deferred>,
}

impl Ctx<'_> {
    /// vanilla `Level.getBlockState`: air outside the height range. Unloaded chunks read as air
    /// (vanilla would load them synchronously; mcrs never blocks the tick on chunk I/O).
    #[inline]
    pub fn block_state(&self, pos: BlockPos) -> BlockState {
        self.level.get_block(pos.x, pos.y, pos.z).unwrap_or(BlockState::AIR)
    }
    pub fn is_loaded(&self, pos: BlockPos) -> bool {
        self.level.is_loaded(ChunkPos::new(pos.x >> 4, pos.z >> 4))
    }
    /// vanilla `Level.getGameTime` (shared by all dimensions).
    pub fn game_time(&self) -> i64 {
        self.world.game_time
    }
    pub fn rule_bool(&self, key: &str) -> bool {
        self.world.rules.bool(key)
    }
    pub fn rule_int(&self, key: &str) -> i32 {
        match self.world.rules.get(key) {
            Some(super::world::RuleValue::Int(i)) => *i,
            _ => 0,
        }
    }
    /// vanilla `FeatureFlags.REDSTONE_EXPERIMENTS` enabled for this world.
    pub fn redstone_experiments(&self) -> bool {
        self.world.redstone_experiments
    }
    /// Indices of players in this dimension.
    pub fn level_players(&self) -> impl Iterator<Item = usize> + '_ {
        let li = self.li;
        self.players.iter().enumerate().filter(move |(_, p)| p.level == li && !p.removed).map(|(i, _)| i)
    }
    /// Players (indices) whose client has the chunk (vanilla `ChunkMap.getPlayers(pos, false)`).
    pub fn chunk_viewers(&self, pos: ChunkPos) -> Vec<usize> {
        let li = self.li;
        self.players.iter().enumerate().filter(|(_, p)| p.level == li && p.sees_chunk(pos)).map(|(i, _)| i).collect()
    }
    /// vanilla `PlayerList.broadcast(except, x, y, z, radius, dimension, packet)`.
    pub fn broadcast_near<P: Packet>(&self, except: Option<usize>, pos: Vec3, radius: f64, p: &P) {
        let payload = mc_protocol::encode_packet(p);
        for (i, pl) in self.players.iter().enumerate() {
            if Some(i) == except || pl.level != self.li {
                continue;
            }
            let (dx, dy, dz) = (pos.x - pl.pos.x, pos.y - pl.pos.y, pos.z - pl.pos.z);
            if dx * dx + dy * dy + dz * dz < radius * radius {
                pl.out.send_payload(payload.clone());
            }
        }
    }
    /// vanilla `ServerLevel.levelEvent(except, type, pos, data)` (within 64 blocks).
    pub fn level_event(&self, except: Option<usize>, kind: i32, pos: BlockPos, data: i32) {
        let center = Vec3::new(pos.x as f64, pos.y as f64, pos.z as f64);
        self.broadcast_near(except, center, 64.0, &mc_protocol::packets::play::LevelEvent { kind, pos, data, global: false });
    }
    /// vanilla `ServerLevel.playSeededSound(except, x, y, z, sound, source, volume, pitch, seed)`
    /// with `seed = threadSafeRandom.nextLong()` (vanilla `Level.playSound`). Range: vanilla
    /// `SoundEvent.getRange` for variable-range events (fixed-range events are not modelled).
    #[allow(clippy::too_many_arguments)]
    pub fn play_sound(&mut self, except: Option<usize>, pos: Vec3, sound: &str, source: i32, volume: f32, pitch: f32) {
        let Some(id) = mc_data::registries::SOUND_EVENT.id_of(sound) else {
            tracing::warn!("unknown sound event {sound}");
            return;
        };
        let seed = self.level.thread_safe_random.next_long();
        let range = if volume > 1.0 { 16.0 * volume } else { 16.0 } as f64;
        let pkt = mc_protocol::packets::play::Sound {
            sound: id as i32 + 1,
            source,
            x: (pos.x * 8.0) as i32,
            y: (pos.y * 8.0) as i32,
            z: (pos.z * 8.0) as i32,
            volume,
            pitch,
            seed,
        };
        self.broadcast_near(except, pos, range, &pkt);
    }
    /// vanilla `Level.playSound(except, BlockPos, ...)` (at the block centre).
    pub fn play_block_sound(&mut self, except: Option<usize>, pos: BlockPos, sound: &str, source: i32, volume: f32, pitch: f32) {
        let c = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
        self.play_sound(except, c, sound, source, volume, pitch);
    }
    /// Shared vanilla data (registries, tags).
    pub fn data(&self) -> &crate::data::GameData {
        &self.shared.data
    }
    pub fn block_in_tag(&self, tag: &str, block: mc_data::Block) -> bool {
        self.shared.data.block_in_tag(tag, block.0)
    }
}
