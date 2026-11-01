//! Per-player state: connection bookkeeping, position, chunk tracking/sending, inventory.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Instant;

use mc_protocol::packets::config::ClientInformation;
use mc_protocol::packets::play::{self, PlayerAbilities, PosMoveRot};
use mc_protocol::types::{ItemStack, Vec3};
use mc_protocol::{Component, GameProfile, Packet};
use mc_world::ChunkPos;

use crate::config::properties::GameMode;
use crate::net::conn::Outbound;
use crate::shared::ConnId;

/// Inventory menu size (vanilla `InventoryMenu`: result, 2x2 grid, 4 armor, 27 main, 9 hotbar,
/// offhand).
pub const INVENTORY_SLOTS: usize = 46;
pub const HOTBAR_START: usize = 36;
pub const OFFHAND_SLOT: usize = 45;

/// vanilla: PlayerChunkSender
pub struct ChunkSender {
    pub pending: HashSet<ChunkPos>,
    batch_quota: f32,
    unacknowledged_batches: i32,
    desired_chunks_per_tick: f32,
    max_unacknowledged_batches: i32,
}

impl Default for ChunkSender {
    fn default() -> Self {
        ChunkSender {
            pending: HashSet::new(),
            batch_quota: 0.0,
            unacknowledged_batches: 0,
            desired_chunks_per_tick: 9.0, // START_CHUNKS_PER_TICK
            max_unacknowledged_batches: 1,
        }
    }
}

impl ChunkSender {
    /// vanilla: sendNextChunks — returns how many chunks may be sent now (0 = none).
    pub fn begin_batch(&mut self) -> usize {
        if self.unacknowledged_batches >= self.max_unacknowledged_batches {
            return 0;
        }
        let max_batch = self.desired_chunks_per_tick.max(1.0);
        self.batch_quota = (self.batch_quota + self.desired_chunks_per_tick).min(max_batch);
        if self.batch_quota < 1.0 || self.pending.is_empty() {
            return 0;
        }
        self.batch_quota.floor() as usize
    }
    pub fn sent_batch(&mut self, n: usize) {
        self.unacknowledged_batches += 1;
        self.batch_quota -= n as f32;
    }
    /// vanilla: onChunkBatchReceivedByClient
    pub fn on_batch_received(&mut self, desired: f32) {
        self.unacknowledged_batches = (self.unacknowledged_batches - 1).max(0);
        self.desired_chunks_per_tick = if desired.is_nan() { 0.01 } else { desired.clamp(0.01, 64.0) };
        if self.unacknowledged_batches == 0 {
            self.batch_quota = 1.0;
        }
        self.max_unacknowledged_batches = 10;
    }
}

/// vanilla: ChunkTrackingView.isWithinDistance
pub fn is_within_distance(cx: i32, cz: i32, view: i32, x: i32, z: i32, include_neighbors: bool) -> bool {
    let buffer = if include_neighbors { 2 } else { 1 };
    let dx = ((x as i64 - cx as i64).abs() - buffer).max(0);
    let dz = ((z as i64 - cz as i64).abs() - buffer).max(0);
    dx * dx + dz * dz < (view as i64) * (view as i64)
}

/// Chunk positions of a tracking view (vanilla `ChunkTrackingView.Positioned.forEach`).
pub fn view_positions(center: ChunkPos, view: i32) -> impl Iterator<Item = ChunkPos> {
    let r = view + 1;
    (center.x - r..=center.x + r).flat_map(move |x| {
        (center.z - r..=center.z + r)
            .filter(move |&z| is_within_distance(center.x, center.z, view, x, z, true))
            .map(move |z| ChunkPos::new(x, z))
    })
}

#[derive(Clone, Debug)]
pub struct Abilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl Abilities {
    /// vanilla: GameType.updatePlayerAbilities
    pub fn for_mode(mode: GameMode, flying: bool) -> Self {
        let mut a = Abilities {
            invulnerable: false,
            flying: false,
            may_fly: false,
            instabuild: false,
            may_build: true,
            fly_speed: 0.05,
            walk_speed: 0.1,
        };
        match mode {
            GameMode::Creative => {
                a.may_fly = true;
                a.instabuild = true;
                a.invulnerable = true;
                a.flying = flying;
            }
            GameMode::Spectator => {
                a.may_fly = true;
                a.invulnerable = true;
                a.flying = true;
                a.may_build = false;
            }
            GameMode::Adventure => a.may_build = false,
            GameMode::Survival => {}
        }
        a
    }
    pub fn packet(&self) -> PlayerAbilities {
        PlayerAbilities {
            invulnerable: self.invulnerable,
            flying: self.flying,
            may_fly: self.may_fly,
            instabuild: self.instabuild,
            flying_speed: self.fly_speed,
            walking_speed: self.walk_speed,
        }
    }
}

/// Survival digging in progress (vanilla `ServerPlayerGameMode` destroy state).
#[derive(Clone, Debug)]
pub struct Digging {
    pub pos: mc_protocol::types::BlockPos,
    pub start_tick: u64,
}

/// What other players last received about this player (vanilla `ServerEntity`).
#[derive(Clone, Debug, Default)]
pub struct SyncState {
    /// Base position in 1/4096 blocks (vanilla `VecDeltaCodec`).
    pub base: (i64, i64, i64),
    pub y_rot: i8,
    pub x_rot: i8,
    pub head: i8,
    pub on_ground: bool,
    pub tick_count: u64,
    pub teleport_delay: u32,
    pub dirty_data: bool,
}

pub struct Player {
    pub conn: ConnId,
    pub entity_id: i32,
    pub profile: GameProfile,
    pub out: Outbound,
    pub addr: SocketAddr,
    pub info: ClientInformation,
    pub level: usize,
    pub pos: Vec3,
    pub y_rot: f32,
    pub x_rot: f32,
    pub on_ground: bool,
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub abilities: Abilities,
    pub op_level: i32,
    pub joined_at: Instant,
    pub joined_tick: u64,
    // keep-alive (vanilla ServerCommonPacketListenerImpl)
    pub keepalive_time: Instant,
    pub keepalive_pending: bool,
    pub keepalive_challenge: i64,
    pub latency: i32,
    // teleports
    pub teleport_id: i32,
    pub awaiting_teleport: Option<Vec3>,
    pub awaiting_teleport_tick: u64,
    pub client_loaded: bool,
    pub received_position_this_tick: bool,
    pub move_packets: u32,
    pub known_move_packets: u32,
    pub first_good: Vec3,
    pub last_good: Vec3,
    // chunks
    pub view: Option<(ChunkPos, i32)>,
    pub sender: ChunkSender,
    // inventory
    pub inventory: Vec<ItemStack>,
    pub selected: usize,
    pub state_id: i32,
    // actions
    pub digging: Option<Digging>,
    pub ack_sequence: i32,
    pub sneaking: bool,
    pub sprinting: bool,
    pub last_action: Instant,
    pub chat_spam: i32,
    // entity tracking
    pub tracking: HashSet<i32>,
    pub sync: SyncState,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    /// Raw saved player NBT (unmodelled keys are preserved on save).
    pub saved_raw: mc_nbt::Compound,
    pub removed: bool,
}

impl Player {
    pub fn send<P: Packet>(&self, p: &P) {
        self.out.send(p);
    }
    pub fn system_message(&self, c: Component) {
        self.send(&play::SystemChat { content: c, overlay: false });
    }
    pub fn chunk_pos(&self) -> ChunkPos {
        ChunkPos::new(floor(self.pos.x) >> 4, floor(self.pos.z) >> 4)
    }
    /// vanilla: ChunkMap.getPlayerViewDistance — clamp(requested, 2, server)
    pub fn view_distance(&self, server_view: i32) -> i32 {
        (self.info.view_distance as i32).clamp(2, server_view)
    }
    pub fn held_item(&self) -> &ItemStack {
        &self.inventory[HOTBAR_START + self.selected]
    }
    /// vanilla: ServerGamePacketListenerImpl.teleport
    pub fn teleport(&mut self, tick: u64, pos: Vec3, y_rot: f32, x_rot: f32) {
        self.awaiting_teleport_tick = tick;
        self.teleport_id = if self.teleport_id + 1 == i32::MAX { 0 } else { self.teleport_id + 1 };
        self.pos = pos;
        self.y_rot = y_rot;
        self.x_rot = x_rot;
        self.awaiting_teleport = Some(pos);
        self.send(&play::PlayerPosition {
            teleport_id: self.teleport_id,
            change: PosMoveRot { pos, delta: Vec3::ZERO, y_rot, x_rot },
            relatives: 0,
        });
    }
    pub fn eye_pos(&self) -> Vec3 {
        // vanilla: Player standing eye height 1.62 (crouching 1.27)
        let h = if self.sneaking { 1.27 } else { 1.62 };
        Vec3::new(self.pos.x, self.pos.y + h, self.pos.z)
    }
    /// vanilla: Player.blockInteractionRange (attribute base 4.5, creative 5.0)
    pub fn block_interaction_range(&self) -> f64 {
        if self.game_mode == GameMode::Creative { 5.0 } else { 4.5 }
    }
    /// vanilla: Player.isWithinBlockInteractionRange(pos, buffer)
    pub fn within_block_range(&self, x: i32, y: i32, z: i32, buffer: f64) -> bool {
        let e = self.eye_pos();
        let r = self.block_interaction_range() + buffer;
        // distance from eye to the block's AABB
        let dx = (x as f64 - e.x).max(e.x - (x as f64 + 1.0)).max(0.0);
        let dy = (y as f64 - e.y).max(e.y - (y as f64 + 1.0)).max(0.0);
        let dz = (z as f64 - e.z).max(e.z - (z as f64 + 1.0)).max(0.0);
        dx * dx + dy * dy + dz * dz < r * r
    }
    pub fn info_entry(&self, listed: bool) -> play::PlayerInfoEntry {
        play::PlayerInfoEntry {
            id: self.profile.id,
            name: self.profile.name.clone(),
            properties: self.profile.properties.clone(),
            chat_session: None,
            game_mode: self.game_mode.id(),
            listed,
            latency: self.latency,
            display_name: None,
            list_order: 0,
            show_hat: self.info.model_customisation & 0x40 != 0,
        }
    }
}

/// vanilla: Mth.floor(double)
pub fn floor(v: f64) -> i32 {
    let i = mc_protocol::codec::java_f64_to_int(v);
    if v < i as f64 { i - 1 } else { i }
}

/// vanilla: Mth.wrapDegrees(float)
pub fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_counts_match_vanilla() {
        // Official server with view-distance=4 sent 117 chunks in the initial batches.
        assert_eq!(view_positions(ChunkPos::new(0, 0), 4).count(), 117);
        assert!(is_within_distance(0, 0, 2, 3, 0, true));
        assert!(!is_within_distance(0, 0, 2, 5, 0, true));
    }

    #[test]
    fn sender_rate_control() {
        let mut s = ChunkSender::default();
        s.pending.insert(ChunkPos::new(0, 0));
        assert_eq!(s.begin_batch(), 9);
        s.sent_batch(1);
        // only one batch in flight before the first ack
        assert_eq!(s.begin_batch(), 0);
        s.on_batch_received(25.0);
        assert!(s.begin_batch() >= 1);
    }

    #[test]
    fn mth() {
        assert_eq!(floor(-0.5), -1);
        assert_eq!(floor(3.9), 3);
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
    }
}
