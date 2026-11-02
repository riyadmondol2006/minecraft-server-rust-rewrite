//! Per-player state: connection bookkeeping, position, chunk tracking/sending, inventory.
//!
//! OWNERSHIP: architect (core player state); new fields via a docs/STATUS.md request, logic in the owning agent's module.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Instant;

use mc_protocol::packets::config::ClientInformation;
use mc_protocol::packets::play::{self, PlayerAbilities, PosMoveRot};
use mc_protocol::types::Vec3;
use mc_protocol::{Component, GameProfile, Packet};
use mc_world::ChunkPos;

use crate::config::properties::GameMode;
use crate::game::tracking::TrackedState;
use crate::item::ItemStack;
use crate::menu::Menu;
use crate::net::conn::Outbound;
use crate::physics::Aabb;
use crate::shared::ConnId;

/// Inventory menu size (vanilla `InventoryMenu`: result, 2x2 grid, 4 armor, 27 main, 9 hotbar,
/// offhand).
pub const INVENTORY_SLOTS: usize = 46;
pub const HOTBAR_START: usize = 36;
pub const OFFHAND_SLOT: usize = 45;

/// vanilla: PlayerChunkSender
pub struct ChunkSender {
    pub pending: crate::chunk::PosSet,
    batch_quota: f32,
    unacknowledged_batches: i32,
    desired_chunks_per_tick: f32,
    max_unacknowledged_batches: i32,
}

impl Default for ChunkSender {
    fn default() -> Self {
        ChunkSender {
            pending: crate::chunk::PosSet::default(),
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


/// vanilla `LivingEntity.SwingState` (server side: only the gate that limits swing packets).
#[derive(Clone, Copy, Debug, Default)]
pub struct SwingState {
    /// (hand, animation type, duration) of the current swing
    pub current: Option<(mc_protocol::types::Hand, i32, i32)>,
    pub ticks: i32,
}

impl SwingState {
    /// vanilla startIfAble
    pub fn start_if_able(&mut self, hand: mc_protocol::types::Hand, kind: i32, duration: i32) -> bool {
        let able = match self.current {
            None => true,
            Some((_, _, d)) => self.ticks > d / 2 || self.ticks <= 0,
        };
        if able {
            self.current = Some((hand, kind, duration));
            self.ticks = 0;
        }
        able
    }
    /// vanilla tick
    pub fn tick(&mut self) {
        if let Some((_, _, d)) = self.current {
            let i = self.ticks;
            self.ticks += 1;
            if i > d {
                self.current = None;
            }
        }
    }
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
    /// Ticks spent not loaded (vanilla clientLoadedTimeoutTimer counts 60 down; QA-2).
    pub client_load_ticks: u32,
    pub received_position_this_tick: bool,
    pub move_packets: u32,
    pub known_move_packets: u32,
    pub first_good: Vec3,
    pub last_good: Vec3,
    /// vanilla ServerGamePacketListenerImpl.tickCount
    pub connection_ticks: u64,
    /// vanilla clientIsFloating / aboveGroundTickCount
    pub client_is_floating: bool,
    pub above_ground_ticks: i32,
    /// vanilla Entity.horizontalCollision / verticalCollisionBelow from the last server move
    pub horizontal_collision: bool,
    pub vertical_collision_below: bool,
    // chunks
    pub view: Option<(ChunkPos, i32)>,
    pub sender: ChunkSender,
    // inventory (InventoryMenu-indexed storage, see menu::inventory)
    pub inventory: Vec<ItemStack>,
    pub selected: usize,
    /// vanilla `inventoryMenu` (container id 0); taken out while a click runs on it
    pub inventory_menu: Menu,
    /// vanilla `containerMenu` when it is not the inventory menu
    pub container_menu: Option<Menu>,
    /// vanilla `containerCounter` (1..=100)
    pub container_counter: i32,
    // experience (vanilla Player)
    pub experience_level: i32,
    pub experience_progress: f32,
    pub total_experience: i32,
    /// vanilla takeXpDelay (orb pickup cooldown)
    pub take_xp_delay: i32,
    /// vanilla ServerPlayer.lastSentExp (-1 forces a resend)
    pub last_sent_exp: i32,
    pub swing: SwingState,
    /// vanilla Entity.random of the player (pickup choice, drop spread)
    pub random: mc_worldgen::random::LegacyRandom,
    // actions
    /// vanilla ServerPlayerGameMode digging state
    pub game_mode_state: crate::game::gamemode::GameModeState,
    pub ack_sequence: i32,
    pub sneaking: bool,
    pub sprinting: bool,
    pub last_action: Instant,
    pub chat_spam: i32,
    /// vanilla dropSpamThrottler (creative drops)
    pub drop_spam: i32,
    /// vanilla LivingEntity last hand/armor stacks (equipment change detection)
    pub last_equipment: Vec<ItemStack>,
    // entity tracking
    /// Entity ids this player's client has spawned (players and entities).
    pub tracking: HashSet<i32>,
    /// What trackers last received about this player (vanilla `ServerEntity`); `seen_by` is
    /// unused for players (their viewers are the players whose `tracking` contains our id).
    pub tracked: TrackedState,
    /// Shared flags / pose / skin layers changed (vanilla dirty SynchedEntityData).
    pub entity_data_dirty: bool,
    /// Moved since the last tracking pass (vanilla `ChunkMap.move` re-check).
    pub tracking_dirty: bool,
    /// Entity data values last sent (dirty detection for `SetEntityData`).
    pub last_sent_data: Vec<(u8, play::EntityDataValue)>,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    /// Raw saved player NBT (unmodelled keys are preserved on save).
    pub saved_raw: mc_nbt::Compound,
    pub removed: bool,
    /// Living/combat state (agent A: `crate::combat::PlayerCombat`).
    pub combat: crate::combat::PlayerCombat,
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
    /// Storage index of the selected hotbar slot.
    pub fn selected_storage_slot(&self) -> usize {
        HOTBAR_START + self.selected
    }
    /// vanilla getItemInHand(hand)
    pub fn item_in_hand(&self, main: bool) -> &ItemStack {
        if main { self.held_item() } else { &self.inventory[OFFHAND_SLOT] }
    }
    pub fn is_spectator(&self) -> bool {
        self.game_mode == GameMode::Spectator
    }
    pub fn is_creative(&self) -> bool {
        self.game_mode == GameMode::Creative
    }
    /// vanilla Player.hasInfiniteMaterials (abilities.instabuild)
    pub fn has_infinite_materials(&self) -> bool {
        self.abilities.instabuild
    }
    /// vanilla Player.preventsBlockDrops (abilities.instabuild)
    pub fn prevents_block_drops(&self) -> bool {
        self.abilities.instabuild
    }
    /// vanilla Player.isSecondaryUseActive (= isShiftKeyDown)
    pub fn is_secondary_use_active(&self) -> bool {
        self.sneaking
    }
    /// vanilla Player.hasCorrectToolForDrops
    pub fn has_correct_tool_for_drops(&self, state: mc_data::BlockState) -> bool {
        !state.physical().correct_tool || crate::item::tool::is_correct_tool_for_drops(self.held_item(), state)
    }
    /// Current pose height (vanilla EntityDimensions: standing 1.8f, crouching 1.5f).
    pub fn height(&self) -> f32 {
        if self.sneaking { 1.5 } else { 1.8 }
    }
    /// vanilla eye height (standing 1.62, crouching 1.27)
    pub fn eye_height(&self) -> f32 {
        if self.sneaking { 1.27 } else { 1.62 }
    }
    /// vanilla getBoundingBox (0.6 wide)
    pub fn bounding_box(&self) -> Aabb {
        Aabb::for_entity(self.pos, 0.6, self.height())
    }
    /// The client has the chunk (in view and already sent).
    pub fn sees_chunk(&self, pos: ChunkPos) -> bool {
        self.view.is_some_and(|(c, v)| is_within_distance(c.x, c.z, v, pos.x, pos.z, true)) && !self.sender.pending.contains(&pos)
    }
    /// vanilla Player.getXpNeededForNextLevel
    pub fn xp_needed_for_next_level(&self) -> i32 {
        if self.experience_level >= 30 {
            112 + (self.experience_level - 30) * 9
        } else if self.experience_level >= 15 {
            37 + (self.experience_level - 15) * 5
        } else {
            7 + self.experience_level * 2
        }
    }
    /// vanilla Player.giveExperienceLevels (level-up sound is sent by the caller's tick)
    pub fn give_experience_levels(&mut self, levels: i32) {
        self.experience_level = self.experience_level.saturating_add(levels);
        if self.experience_level < 0 {
            self.experience_level = 0;
            self.experience_progress = 0.0;
            self.total_experience = 0;
        }
        self.last_sent_exp = -1;
    }
    /// vanilla Player.giveExperiencePoints (+ ServerPlayer: lastSentExp = -1). Scoreboard
    /// criteria are not updated (no scoreboard yet).
    pub fn give_experience_points(&mut self, i: i32) {
        self.experience_progress += i as f32 / self.xp_needed_for_next_level() as f32;
        self.total_experience = (self.total_experience as i64 + i as i64).clamp(0, i32::MAX as i64) as i32;
        while self.experience_progress < 0.0 {
            let f = self.experience_progress * self.xp_needed_for_next_level() as f32;
            if self.experience_level > 0 {
                self.give_experience_levels(-1);
                self.experience_progress = 1.0 + f / self.xp_needed_for_next_level() as f32;
            } else {
                self.give_experience_levels(-1);
                self.experience_progress = 0.0;
            }
        }
        while self.experience_progress >= 1.0 {
            self.experience_progress = (self.experience_progress - 1.0) * self.xp_needed_for_next_level() as f32;
            self.give_experience_levels(1);
            self.experience_progress /= self.xp_needed_for_next_level() as f32;
        }
        self.last_sent_exp = -1;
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
        Vec3::new(self.pos.x, self.pos.y + self.eye_height() as f64, self.pos.z)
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
