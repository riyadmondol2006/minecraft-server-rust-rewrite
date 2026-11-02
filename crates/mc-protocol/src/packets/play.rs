//! Play phase. vanilla: network/protocol/game (+ common). Only packets mcrs uses are typed; the
//! rest decode to `Unhandled(id)` and can be added mechanically with [`crate::packet!`].

use uuid::Uuid;

use crate::codec::{
    ByteArray, Decode, Encode, FieldCodec, ListOf, LongArray, OptVarInt, OptionOf, ProtoError, Reader, RestBytes, Result, Str, VarInt,
    VarLong, WriteExt,
};
use crate::packets::config::ClientInformation;
use crate::profile::{GameProfile, Property, read_properties, write_properties};
use crate::text::Component;
use crate::types::{
    BitSet, BlockPos, Direction, Hand, ItemStack, LpVec3, OptionalItem, UntrustedItem, Vec3, read_fixed_bitset, write_fixed_bitset,
};
use crate::{impl_packet, packet, wire_struct};
use mc_data::packets::play::{clientbound as cb, serverbound as sb};

// ---- shared records -----------------------------------------------------------------------

wire_struct! {
    /// vanilla: GlobalPos
    pub struct GlobalPos { dimension: String, pos: BlockPos }
}

wire_struct! {
    /// vanilla: CommonPlayerSpawnInfo
    pub struct SpawnInfo {
        /// `minecraft:dimension_type` registry id (holderRegistry → plain varint).
        dimension_type: i32 as VarInt,
        dimension: String,
        /// vanilla: BiomeManager.obfuscateSeed(seed)
        hashed_seed: i64,
        game_mode: u8 as GameModeId,
        previous_game_mode: Option<i32> as OptVarInt,
        is_debug: bool,
        is_flat: bool,
        last_death: Option<GlobalPos>,
        portal_cooldown: i32 as VarInt,
        sea_level: i32 as VarInt,
    }
}

/// `GameType.STREAM_CODEC` (varint id).
pub struct GameModeId;
impl FieldCodec<u8> for GameModeId {
    fn enc(v: &u8, w: &mut Vec<u8>) {
        w.put_varint(*v as i32);
    }
    fn dec(r: &mut Reader<'_>) -> Result<u8> {
        let v = r.varint()?;
        // ByIdMap ZERO strategy
        Ok(if (0..4).contains(&v) { v as u8 } else { 0 })
    }
}

/// vanilla: PositionMoveRotation
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PosMoveRot {
    pub pos: Vec3,
    pub delta: Vec3,
    pub y_rot: f32,
    pub x_rot: f32,
}
impl Encode for PosMoveRot {
    fn encode(&self, w: &mut Vec<u8>) {
        self.pos.encode(w);
        self.delta.encode(w);
        w.put_f32(self.y_rot);
        w.put_f32(self.x_rot);
    }
}
impl Decode for PosMoveRot {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(PosMoveRot { pos: Vec3::decode(r)?, delta: Vec3::decode(r)?, y_rot: r.f32()?, x_rot: r.f32()? })
    }
}

/// vanilla: Relative bits
pub mod relative {
    pub const X: i32 = 1 << 0;
    pub const Y: i32 = 1 << 1;
    pub const Z: i32 = 1 << 2;
    pub const Y_ROT: i32 = 1 << 3;
    pub const X_ROT: i32 = 1 << 4;
    pub const DELTA_X: i32 = 1 << 5;
    pub const DELTA_Y: i32 = 1 << 6;
    pub const DELTA_Z: i32 = 1 << 7;
    pub const ROTATE_DELTA: i32 = 1 << 8;
}

/// vanilla: ChatType.Bound (`chat_type` is `holder`: id+1, 0 would be an inline definition).
#[derive(Clone, Debug, PartialEq)]
pub struct ChatTypeBound {
    /// `minecraft:chat_type` registry id.
    pub chat_type: i32,
    pub name: Component,
    pub target: Option<Component>,
}
impl Encode for ChatTypeBound {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.chat_type + 1);
        self.name.encode(w);
        self.target.encode(w);
    }
}
impl Decode for ChatTypeBound {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let h = r.varint()?;
        if h == 0 {
            return Err(ProtoError::Other("unimplemented: inline chat type definition".into()));
        }
        Ok(ChatTypeBound { chat_type: h - 1, name: Component::decode(r)?, target: Option::<Component>::decode(r)? })
    }
}

/// 256-byte message signature (vanilla `MessageSignature`).
pub struct Signature;
impl FieldCodec<Vec<u8>> for Signature {
    fn enc(v: &Vec<u8>, w: &mut Vec<u8>) {
        let mut b = v.clone();
        b.resize(256, 0);
        w.extend_from_slice(&b);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<u8>> {
        Ok(r.bytes(256)?.to_vec())
    }
}

wire_struct! {
    /// vanilla: LastSeenMessages.Update
    pub struct LastSeenUpdate {
        offset: i32 as VarInt,
        acknowledged: u32 as Fixed20,
        checksum: i8,
    }
}

/// `ByteBufCodecs.fixedBitSet(20)` → 3 bytes.
pub struct Fixed20;
impl FieldCodec<u32> for Fixed20 {
    fn enc(v: &u32, w: &mut Vec<u8>) {
        write_fixed_bitset(w, *v as u64, 20);
    }
    fn dec(r: &mut Reader<'_>) -> Result<u32> {
        Ok(read_fixed_bitset(r, 20)? as u32)
    }
}

wire_struct! {
    /// vanilla: ArgumentSignatures.Entry
    pub struct ArgumentSignature { name: String as Str<16>, signature: Vec<u8> as Signature }
}

wire_struct! {
    /// vanilla: RemoteChatSession.Data (ProfilePublicKey.Data inline)
    pub struct ChatSessionData {
        session_id: Uuid,
        expires_at: i64,
        public_key: Vec<u8> as ByteArray<512>,
        key_signature: Vec<u8> as ByteArray<4096>,
    }
}

// ---- clientbound --------------------------------------------------------------------------

packet! { BundleDelimiter = cb::BUNDLE_DELIMITER, "bundle_delimiter" {} }

packet! {
    /// vanilla: ClientboundAddEntityPacket
    AddEntity = cb::ADD_ENTITY, "add_entity" {
        id: i32 as VarInt,
        uuid: Uuid,
        /// `minecraft:entity_type` registry id
        entity_type: i32 as VarInt,
        x: f64,
        y: f64,
        z: f64,
        movement: Vec3 as LpVec3,
        x_rot: i8,
        y_rot: i8,
        y_head_rot: i8,
        data: i32 as VarInt,
    }
}

packet! {
    /// vanilla: ClientboundAnimatePacket
    Animate = cb::ANIMATE, "animate" { id: i32 as VarInt, action: u8 }
}

packet! { BlockChangedAck = cb::BLOCK_CHANGED_ACK, "block_changed_ack" { sequence: i32 as VarInt } }

packet! {
    BlockDestruction = cb::BLOCK_DESTRUCTION, "block_destruction" { id: i32 as VarInt, pos: BlockPos, progress: u8 }
}

packet! {
    /// vanilla: ClientboundBlockUpdatePacket (state = global palette id)
    BlockUpdate = cb::BLOCK_UPDATE, "block_update" { pos: BlockPos, state: i32 as VarInt }
}

packet! {
    /// vanilla: ClientboundChangeDifficultyPacket (Difficulty id mapper = varint)
    ChangeDifficulty = cb::CHANGE_DIFFICULTY, "change_difficulty" { difficulty: i32 as VarInt, locked: bool }
}

packet! { ChunkBatchFinished = cb::CHUNK_BATCH_FINISHED, "chunk_batch_finished" { batch_size: i32 as VarInt } }
packet! { ChunkBatchStart = cb::CHUNK_BATCH_START, "chunk_batch_start" {} }

packet! {
    /// vanilla: ClientboundContainerSetContentPacket
    ContainerSetContent = cb::CONTAINER_SET_CONTENT, "container_set_content" {
        container_id: i32 as VarInt,
        state_id: i32 as VarInt,
        items: Vec<ItemStack> as ListOf<OptionalItem>,
        carried: ItemStack as OptionalItem,
    }
}

packet! {
    /// vanilla: ClientboundContainerSetSlotPacket
    ContainerSetSlot = cb::CONTAINER_SET_SLOT, "container_set_slot" {
        container_id: i32 as VarInt,
        state_id: i32 as VarInt,
        slot: i16,
        item: ItemStack as OptionalItem,
    }
}

packet! {
    /// vanilla: ClientboundCustomPayloadPacket (GAMEPLAY_STREAM_CODEC)
    CustomPayload = cb::CUSTOM_PAYLOAD, "custom_payload" { channel: String, data: Vec<u8> as RestBytes<1048576> }
}

packet! {
    /// vanilla: ClientboundDisconnectPacket
    Disconnect = cb::DISCONNECT, "disconnect" { reason: Component }
}

packet! {
    /// vanilla: ClientboundDisguisedChatPacket
    DisguisedChat = cb::DISGUISED_CHAT, "disguised_chat" { message: Component, chat_type: ChatTypeBound }
}

packet! {
    /// vanilla: ClientboundEntityEventPacket
    EntityEvent = cb::ENTITY_EVENT, "entity_event" { entity_id: i32, event: i8 }
}

/// vanilla: PositionStep
#[derive(Clone, Debug, PartialEq)]
pub struct PositionStep {
    pub pos: Vec3,
    pub tick_offset: i32,
}

/// vanilla: PositionPath (Linear end position, or Stepped list)
#[derive(Clone, Debug, PartialEq)]
pub enum PositionPath {
    Linear(Vec3),
    Stepped(Vec<PositionStep>),
}

impl PositionPath {
    pub fn end(&self) -> Vec3 {
        match self {
            PositionPath::Linear(v) => *v,
            PositionPath::Stepped(s) => s.last().map(|s| s.pos).unwrap_or_default(),
        }
    }
}

impl Encode for PositionPath {
    fn encode(&self, w: &mut Vec<u8>) {
        match self {
            PositionPath::Linear(v) => {
                w.put_varint(0);
                v.encode(w);
            }
            PositionPath::Stepped(steps) => {
                w.put_varint(1);
                w.put_varint(steps.len() as i32);
                for s in steps {
                    s.pos.encode(w);
                    w.put_varint(s.tick_offset);
                }
            }
        }
    }
}
impl Decode for PositionPath {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(match r.varint()? {
            1 => {
                let n = r.count("position steps", i32::MAX as usize, 25)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(PositionStep { pos: Vec3::decode(r)?, tick_offset: r.varint()? });
                }
                if v.is_empty() {
                    return Err(ProtoError::Other("empty stepped position path".into()));
                }
                PositionPath::Stepped(v)
            }
            // ByIdMap ZERO strategy: unknown ids decode as LINEAR
            _ => PositionPath::Linear(Vec3::decode(r)?),
        })
    }
}

wire_struct! {
    /// vanilla: ClientboundEntityPositionSyncPacket
    pub struct EntityPositionSync {
        id: i32 as VarInt,
        path: PositionPath,
        y_rot: f32,
        x_rot: f32,
        on_ground: bool,
    }
}
impl_packet!(EntityPositionSync = cb::ENTITY_POSITION_SYNC, "entity_position_sync");

packet! { ForgetLevelChunk = cb::FORGET_LEVEL_CHUNK, "forget_level_chunk" { pos: i64 } }

packet! {
    /// vanilla: ClientboundGameEventPacket
    GameEvent = cb::GAME_EVENT, "game_event" { event: u8, param: f32 }
}

/// Game event ids (vanilla `ClientboundGameEventPacket` types).
pub mod game_event {
    pub const NO_RESPAWN_BLOCK_AVAILABLE: u8 = 0;
    pub const START_RAINING: u8 = 1;
    pub const STOP_RAINING: u8 = 2;
    pub const CHANGE_GAME_MODE: u8 = 3;
    pub const WIN_GAME: u8 = 4;
    pub const RAIN_LEVEL_CHANGE: u8 = 7;
    pub const THUNDER_LEVEL_CHANGE: u8 = 8;
    pub const IMMEDIATE_RESPAWN: u8 = 11;
    pub const LIMITED_CRAFTING: u8 = 12;
    pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;
}

packet! {
    /// vanilla: ClientboundInitializeBorderPacket
    InitializeBorder = cb::INITIALIZE_BORDER, "initialize_border" {
        center_x: f64,
        center_z: f64,
        old_size: f64,
        new_size: f64,
        lerp_time: i64 as VarLong,
        absolute_max_size: i32 as VarInt,
        warning_blocks: i32 as VarInt,
        warning_time: i32 as VarInt,
    }
}

packet! { KeepAlive = cb::KEEP_ALIVE, "keep_alive" { id: i64 } }

/// vanilla: ClientboundLevelChunkPacketData.BlockEntityInfo
#[derive(Clone, Debug, PartialEq)]
pub struct BlockEntityInfo {
    pub packed_xz: u8,
    pub y: i16,
    pub kind: i32,
    pub tag: Option<mc_nbt::Tag>,
}
impl Encode for BlockEntityInfo {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_u8(self.packed_xz);
        w.put_i16(self.y);
        w.put_varint(self.kind);
        match &self.tag {
            Some(t) => w.put_nbt(t),
            None => w.put_u8(0), // TAG_End = empty optional compound
        }
    }
}
impl Decode for BlockEntityInfo {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(BlockEntityInfo { packed_xz: r.u8()?, y: r.i16()?, kind: r.varint()?, tag: r.nbt()? })
    }
}

wire_struct! {
    /// Heightmap entry: `Heightmap.Types` network id → packed longs.
    pub struct HeightmapData { kind: i32 as VarInt, data: Vec<i64> as LongArray }
}

wire_struct! {
    /// vanilla: ClientboundLightUpdatePacketData (BitSets as byte arrays; layers 2048 bytes)
    pub struct LightData {
        sky_y_mask: BitSet,
        block_y_mask: BitSet,
        empty_sky_y_mask: BitSet,
        empty_block_y_mask: BitSet,
        sky_updates: Vec<Vec<u8>> as ListOf<ByteArray<2048>>,
        block_updates: Vec<Vec<u8>> as ListOf<ByteArray<2048>>,
    }
}

packet! {
    /// vanilla: ClientboundLevelChunkWithLightPacket
    LevelChunkWithLight = cb::LEVEL_CHUNK_WITH_LIGHT, "level_chunk_with_light" {
        x: i32,
        z: i32,
        heightmaps: Vec<HeightmapData>,
        /// Concatenated `LevelChunkSection.write` output for every section.
        data: Vec<u8> as ByteArray<2097152>,
        block_entities: Vec<BlockEntityInfo>,
        light: LightData,
    }
}

packet! {
    /// vanilla: ClientboundLevelEventPacket
    LevelEvent = cb::LEVEL_EVENT, "level_event" { kind: i32, pos: BlockPos, data: i32, global: bool }
}

packet! {
    /// vanilla: ClientboundLightUpdatePacket
    LightUpdate = cb::LIGHT_UPDATE, "light_update" { x: i32 as VarInt, z: i32 as VarInt, light: LightData }
}

packet! {
    /// vanilla: ClientboundLoginPacket
    Login = cb::LOGIN, "login" {
        player_id: i32,
        hardcore: bool,
        levels: Vec<String>,
        max_players: i32 as VarInt,
        chunk_radius: i32 as VarInt,
        simulation_distance: i32 as VarInt,
        reduced_debug_info: bool,
        show_death_screen: bool,
        do_limited_crafting: bool,
        spawn: SpawnInfo,
        online_mode: bool,
        enforces_secure_chat: bool,
    }
}

/// vanilla: VecDelta — position delta in 1/4096 blocks, either one linear step or a list of
/// per-tick steps.
#[derive(Clone, Debug, PartialEq)]
pub enum VecDelta {
    Linear { xa: i16, ya: i16, za: i16 },
    Stepped(Vec<DeltaStep>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeltaStep {
    pub ticks: i32,
    pub xa: i16,
    pub ya: i16,
    pub za: i16,
}

impl VecDelta {
    pub fn step_count(&self) -> i32 {
        match self {
            VecDelta::Linear { .. } => 0,
            VecDelta::Stepped(s) => s.len() as i32,
        }
    }
    /// Total delta in 1/4096 blocks.
    pub fn total(&self) -> (i64, i64, i64) {
        match self {
            VecDelta::Linear { xa, ya, za } => (*xa as i64, *ya as i64, *za as i64),
            VecDelta::Stepped(s) => s.iter().fold((0, 0, 0), |a, d| (a.0 + d.xa as i64, a.1 + d.ya as i64, a.2 + d.za as i64)),
        }
    }
    fn write(&self, w: &mut Vec<u8>) {
        match self {
            VecDelta::Linear { xa, ya, za } => {
                w.put_i16(*xa);
                w.put_i16(*ya);
                w.put_i16(*za);
            }
            VecDelta::Stepped(steps) => {
                for s in steps {
                    w.put_varint(s.ticks);
                    w.put_i16(s.xa);
                    w.put_i16(s.ya);
                    w.put_i16(s.za);
                }
            }
        }
    }
    /// vanilla: VecDelta.read (step count bounded by readable/7)
    fn read(r: &mut Reader<'_>, steps: usize) -> Result<Self> {
        if steps > 0 {
            if steps > r.remaining() / 7 {
                return Err(ProtoError::TooLong { what: "VecDelta", len: steps, max: r.remaining() / 7 });
            }
            let mut v = Vec::with_capacity(steps);
            for _ in 0..steps {
                v.push(DeltaStep { ticks: r.varint()?, xa: r.i16()?, ya: r.i16()?, za: r.i16()? });
            }
            return Ok(VecDelta::Stepped(v));
        }
        Ok(VecDelta::Linear { xa: r.i16()?, ya: r.i16()?, za: r.i16()? })
    }
}

/// vanilla: ClientboundMoveEntityPacket.Pos
#[derive(Clone, Debug, PartialEq)]
pub struct MoveEntityPos {
    pub id: i32,
    pub delta: VecDelta,
    pub on_ground: bool,
}
impl Encode for MoveEntityPos {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.id);
        w.put_varint(self.on_ground as i32 | (self.delta.step_count() << 1)); // packProperties
        self.delta.write(w);
    }
}
impl Decode for MoveEntityPos {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.varint()?;
        let props = r.varint()?;
        let delta = VecDelta::read(r, ((props as u32) >> 1) as usize)?;
        Ok(MoveEntityPos { id, delta, on_ground: props & 1 != 0 })
    }
}
impl_packet!(MoveEntityPos = cb::MOVE_ENTITY_POS, "move_entity_pos");

/// vanilla: ClientboundMoveEntityPacket.PosRot
#[derive(Clone, Debug, PartialEq)]
pub struct MoveEntityPosRot {
    pub id: i32,
    pub delta: VecDelta,
    pub y_rot: i8,
    pub x_rot: i8,
    pub on_ground: bool,
}
impl Encode for MoveEntityPosRot {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.id);
        w.put_varint(self.on_ground as i32 | (self.delta.step_count() << 1));
        self.delta.write(w);
        w.put_u8(self.y_rot as u8);
        w.put_u8(self.x_rot as u8);
    }
}
impl Decode for MoveEntityPosRot {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.varint()?;
        let props = r.varint()?;
        let delta = VecDelta::read(r, ((props as u32) >> 1) as usize)?;
        Ok(MoveEntityPosRot { id, delta, y_rot: r.i8()?, x_rot: r.i8()?, on_ground: props & 1 != 0 })
    }
}
impl_packet!(MoveEntityPosRot = cb::MOVE_ENTITY_POS_ROT, "move_entity_pos_rot");

packet! {
    /// vanilla: ClientboundMoveEntityPacket.Rot
    MoveEntityRot = cb::MOVE_ENTITY_ROT, "move_entity_rot" { id: i32 as VarInt, on_ground: bool, y_rot: i8, x_rot: i8 }
}

packet! { PingPlay = cb::PING, "ping" { id: i32 } }
packet! { PongResponsePlay = cb::PONG_RESPONSE, "pong_response" { time: i64 } }

/// vanilla: ClientboundPlayerAbilitiesPacket
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerAbilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub flying_speed: f32,
    pub walking_speed: f32,
}
impl Encode for PlayerAbilities {
    fn encode(&self, w: &mut Vec<u8>) {
        let mut b = 0u8;
        if self.invulnerable {
            b |= 1;
        }
        if self.flying {
            b |= 2;
        }
        if self.may_fly {
            b |= 4;
        }
        if self.instabuild {
            b |= 8;
        }
        w.put_u8(b);
        w.put_f32(self.flying_speed);
        w.put_f32(self.walking_speed);
    }
}
impl Decode for PlayerAbilities {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let b = r.u8()?;
        Ok(PlayerAbilities {
            invulnerable: b & 1 != 0,
            flying: b & 2 != 0,
            may_fly: b & 4 != 0,
            instabuild: b & 8 != 0,
            flying_speed: r.f32()?,
            walking_speed: r.f32()?,
        })
    }
}
impl_packet!(PlayerAbilities = cb::PLAYER_ABILITIES, "player_abilities");

packet! {
    /// vanilla: ClientboundPlayerChatPacket
    PlayerChat = cb::PLAYER_CHAT, "player_chat" {
        global_index: i32 as VarInt,
        sender: Uuid,
        index: i32 as VarInt,
        signature: Option<Vec<u8>> as OptionOf<Signature>,
        content: String as Str<256>,
        timestamp: i64,
        salt: i64,
        last_seen: Vec<PackedSignature>,
        unsigned_content: Option<Component>,
        /// FilterMask type id (0 = pass through; other types are not produced by mcrs)
        filter_type: i32 as FilterPassThrough,
        chat_type: ChatTypeBound,
    }
}

/// vanilla: MessageSignature.Packed (varint id+1, or 0 followed by a full signature)
#[derive(Clone, Debug, PartialEq)]
pub enum PackedSignature {
    Id(i32),
    Full(Vec<u8>),
}
impl Encode for PackedSignature {
    fn encode(&self, w: &mut Vec<u8>) {
        match self {
            PackedSignature::Id(i) => w.put_varint(i + 1),
            PackedSignature::Full(s) => {
                w.put_varint(0);
                Signature::enc(s, w);
            }
        }
    }
}
impl Decode for PackedSignature {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let v = r.varint()?;
        Ok(if v == 0 { PackedSignature::Full(Signature::dec(r)?) } else { PackedSignature::Id(v - 1) })
    }
}

/// FilterMask restricted to PASS_THROUGH (id 0) / FULLY_FILTERED (id 1).
pub struct FilterPassThrough;
impl FieldCodec<i32> for FilterPassThrough {
    fn enc(v: &i32, w: &mut Vec<u8>) {
        w.put_varint(*v);
    }
    fn dec(r: &mut Reader<'_>) -> Result<i32> {
        match r.varint()? {
            v @ (0 | 1) => Ok(v),
            _ => Err(ProtoError::Other("unimplemented: partially filtered chat mask".into())),
        }
    }
}

packet! {
    /// vanilla: ClientboundPlayerInfoRemovePacket
    PlayerInfoRemove = cb::PLAYER_INFO_REMOVE, "player_info_remove" { ids: Vec<Uuid> }
}

/// vanilla: ClientboundPlayerInfoUpdatePacket.Action bits
pub mod info_action {
    pub const ADD_PLAYER: u8 = 1 << 0;
    pub const INITIALIZE_CHAT: u8 = 1 << 1;
    pub const UPDATE_GAME_MODE: u8 = 1 << 2;
    pub const UPDATE_LISTED: u8 = 1 << 3;
    pub const UPDATE_LATENCY: u8 = 1 << 4;
    pub const UPDATE_DISPLAY_NAME: u8 = 1 << 5;
    pub const UPDATE_LIST_ORDER: u8 = 1 << 6;
    pub const UPDATE_HAT: u8 = 1 << 7;
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PlayerInfoEntry {
    pub id: Uuid,
    pub name: String,
    pub properties: Vec<Property>,
    pub chat_session: Option<ChatSessionData>,
    pub game_mode: u8,
    pub listed: bool,
    pub latency: i32,
    pub display_name: Option<Component>,
    pub list_order: i32,
    pub show_hat: bool,
}

impl PlayerInfoEntry {
    pub fn from_profile(p: &GameProfile) -> Self {
        PlayerInfoEntry { id: p.id, name: p.name.clone(), properties: p.properties.clone(), ..Default::default() }
    }
}

/// vanilla: ClientboundPlayerInfoUpdatePacket (EnumSet of 8 actions = 1 byte)
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerInfoUpdate {
    pub actions: u8,
    pub entries: Vec<PlayerInfoEntry>,
}
impl Encode for PlayerInfoUpdate {
    fn encode(&self, w: &mut Vec<u8>) {
        use info_action::*;
        write_fixed_bitset(w, self.actions as u64, 8);
        w.put_varint(self.entries.len() as i32);
        for e in &self.entries {
            w.put_uuid(&e.id);
            if self.actions & ADD_PLAYER != 0 {
                w.put_str(&e.name);
                write_properties(w, &e.properties);
            }
            if self.actions & INITIALIZE_CHAT != 0 {
                e.chat_session.encode(w);
            }
            if self.actions & UPDATE_GAME_MODE != 0 {
                w.put_varint(e.game_mode as i32);
            }
            if self.actions & UPDATE_LISTED != 0 {
                w.put_bool(e.listed);
            }
            if self.actions & UPDATE_LATENCY != 0 {
                w.put_varint(e.latency);
            }
            if self.actions & UPDATE_DISPLAY_NAME != 0 {
                e.display_name.encode(w);
            }
            if self.actions & UPDATE_LIST_ORDER != 0 {
                w.put_varint(e.list_order);
            }
            if self.actions & UPDATE_HAT != 0 {
                w.put_bool(e.show_hat);
            }
        }
    }
}
impl Decode for PlayerInfoUpdate {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        use info_action::*;
        let actions = read_fixed_bitset(r, 8)? as u8;
        let n = r.count("player info entries", i32::MAX as usize, 16)?;
        let mut entries = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let mut e = PlayerInfoEntry { id: r.uuid()?, ..Default::default() };
            if actions & ADD_PLAYER != 0 {
                e.name = r.string(16)?;
                e.properties = read_properties(r)?;
            }
            if actions & INITIALIZE_CHAT != 0 {
                e.chat_session = Option::<ChatSessionData>::decode(r)?;
            }
            if actions & UPDATE_GAME_MODE != 0 {
                e.game_mode = GameModeId::dec(r)?;
            }
            if actions & UPDATE_LISTED != 0 {
                e.listed = r.bool()?;
            }
            if actions & UPDATE_LATENCY != 0 {
                e.latency = r.varint()?;
            }
            if actions & UPDATE_DISPLAY_NAME != 0 {
                e.display_name = Option::<Component>::decode(r)?;
            }
            if actions & UPDATE_LIST_ORDER != 0 {
                e.list_order = r.varint()?;
            }
            if actions & UPDATE_HAT != 0 {
                e.show_hat = r.bool()?;
            }
            entries.push(e);
        }
        Ok(PlayerInfoUpdate { actions, entries })
    }
}
impl_packet!(PlayerInfoUpdate = cb::PLAYER_INFO_UPDATE, "player_info_update");

packet! {
    /// vanilla: ClientboundPlayerPositionPacket
    PlayerPosition = cb::PLAYER_POSITION, "player_position" {
        teleport_id: i32 as VarInt,
        change: PosMoveRot,
        relatives: i32,
    }
}

packet! {
    /// vanilla: ClientboundRemoveEntitiesPacket
    RemoveEntities = cb::REMOVE_ENTITIES, "remove_entities" { ids: Vec<i32> as ListOf<VarInt> }
}

packet! {
    /// vanilla: ClientboundRespawnPacket
    Respawn = cb::RESPAWN, "respawn" { spawn: SpawnInfo, data_to_keep: u8 }
}

packet! { RotateHead = cb::ROTATE_HEAD, "rotate_head" { id: i32 as VarInt, head_y_rot: i8 } }

/// vanilla: ClientboundSectionBlocksUpdatePacket
#[derive(Clone, Debug, PartialEq)]
pub struct SectionBlocksUpdate {
    pub section_pos: i64,
    /// (packed local pos `x<<8|z<<4|y`, state id)
    pub changes: Vec<(u16, i32)>,
}
impl Encode for SectionBlocksUpdate {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_i64(self.section_pos);
        w.put_varint(self.changes.len() as i32);
        for (p, s) in &self.changes {
            w.put_varlong(((*s as i64) << 12) | (*p as i64 & 4095));
        }
    }
}
impl Decode for SectionBlocksUpdate {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let section_pos = r.i64()?;
        let n = r.count("section changes", 4096, 1)?;
        let mut changes = Vec::with_capacity(n);
        for _ in 0..n {
            let v = r.varlong()?;
            changes.push(((v & 4095) as u16, ((v as u64) >> 12) as i32));
        }
        Ok(SectionBlocksUpdate { section_pos, changes })
    }
}
impl_packet!(SectionBlocksUpdate = cb::SECTION_BLOCKS_UPDATE, "section_blocks_update");

packet! {
    /// vanilla: ClientboundServerDataPacket
    ServerData = cb::SERVER_DATA, "server_data" { motd: Component, icon: Option<Vec<u8>> as OptionOf<ByteArray<2097152>> }
}

packet! { SetActionBarText = cb::SET_ACTION_BAR_TEXT, "set_action_bar_text" { text: Component } }
packet! { SetChunkCacheCenter = cb::SET_CHUNK_CACHE_CENTER, "set_chunk_cache_center" { x: i32 as VarInt, z: i32 as VarInt } }
packet! { SetChunkCacheRadius = cb::SET_CHUNK_CACHE_RADIUS, "set_chunk_cache_radius" { radius: i32 as VarInt } }

packet! {
    /// vanilla: ClientboundSetDefaultSpawnPositionPacket (LevelData.RespawnData)
    SetDefaultSpawnPosition = cb::SET_DEFAULT_SPAWN_POSITION, "set_default_spawn_position" {
        pos: GlobalPos,
        yaw: f32,
        pitch: f32,
    }
}

/// Entity data values (vanilla `SynchedEntityData.DataValue`). Serializers without a typed
/// variant are carried as [`EntityDataValue::Raw`] (serializer id + exact value bytes).
#[derive(Clone, Debug, PartialEq)]
pub enum EntityDataValue {
    Byte(i8),
    VarInt(i32),
    VarLong(i64),
    Float(f32),
    String(String),
    Component(Component),
    OptComponent(Option<Component>),
    /// `ItemStack.OPTIONAL_STREAM_CODEC` (non-delimited component values)
    Item(ItemStack),
    Bool(bool),
    /// `Rotations` (x, y, z degrees)
    Rotations([f32; 3]),
    BlockPos(BlockPos),
    OptBlockPos(Option<BlockPos>),
    Direction(Direction),
    /// global block state id
    BlockState(i32),
    /// global block state id; 0 (air) = empty
    OptBlockState(i32),
    /// `OptionalInt` of a non-negative value
    OptUnsignedInt(Option<u32>),
    /// `Pose` ordinal
    Pose(i32),
    /// `HumanoidArm` id
    Arm(i32),
    /// Any other serializer: (serializer id, encoded value bytes).
    Raw(i32, Vec<u8>),
}

impl EntityDataValue {
    /// vanilla: EntityDataSerializers registration order
    pub fn serializer_id(&self) -> i32 {
        match self {
            EntityDataValue::Byte(_) => 0,
            EntityDataValue::VarInt(_) => 1,
            EntityDataValue::VarLong(_) => 2,
            EntityDataValue::Float(_) => 3,
            EntityDataValue::String(_) => 4,
            EntityDataValue::Component(_) => 5,
            EntityDataValue::OptComponent(_) => 6,
            EntityDataValue::Item(_) => 7,
            EntityDataValue::Bool(_) => 8,
            EntityDataValue::Rotations(_) => 9,
            EntityDataValue::BlockPos(_) => 10,
            EntityDataValue::OptBlockPos(_) => 11,
            EntityDataValue::Direction(_) => 12,
            EntityDataValue::BlockState(_) => 14,
            EntityDataValue::OptBlockState(_) => 15,
            EntityDataValue::OptUnsignedInt(_) => 19,
            EntityDataValue::Pose(_) => 20,
            EntityDataValue::Arm(_) => 42,
            EntityDataValue::Raw(id, _) => *id,
        }
    }
}

/// vanilla: ClientboundSetEntityDataPacket
#[derive(Clone, Debug, PartialEq)]
pub struct SetEntityData {
    pub id: i32,
    pub values: Vec<(u8, EntityDataValue)>,
}
impl Encode for SetEntityData {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.id);
        for (idx, v) in &self.values {
            w.put_u8(*idx);
            w.put_varint(v.serializer_id());
            match v {
                EntityDataValue::Byte(b) => w.put_u8(*b as u8),
                EntityDataValue::VarInt(i) | EntityDataValue::Pose(i) | EntityDataValue::Arm(i) => w.put_varint(*i),
                EntityDataValue::VarLong(l) => w.put_varlong(*l),
                EntityDataValue::Float(f) => w.put_f32(*f),
                EntityDataValue::String(s) => w.put_str(s),
                EntityDataValue::Component(c) => c.encode(w),
                EntityDataValue::OptComponent(c) => c.encode(w),
                EntityDataValue::Item(it) => OptionalItem::enc(it, w),
                EntityDataValue::Bool(b) => w.put_bool(*b),
                EntityDataValue::Rotations(r) => {
                    for f in r {
                        w.put_f32(*f);
                    }
                }
                EntityDataValue::BlockPos(p) => p.encode(w),
                EntityDataValue::OptBlockPos(p) => p.encode(w),
                EntityDataValue::Direction(d) => d.encode(w),
                EntityDataValue::BlockState(s) | EntityDataValue::OptBlockState(s) => w.put_varint(*s),
                EntityDataValue::OptUnsignedInt(v) => w.put_varint(v.map(|v| v as i32).unwrap_or(-1).wrapping_add(1)),
                EntityDataValue::Raw(_, bytes) => w.extend_from_slice(bytes),
            }
        }
        w.put_u8(0xFF);
    }
}
impl Decode for SetEntityData {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.varint()?;
        let mut values = Vec::new();
        loop {
            let idx = r.u8()?;
            if idx == 0xFF {
                break;
            }
            let v = match r.varint()? {
                0 => EntityDataValue::Byte(r.i8()?),
                1 => EntityDataValue::VarInt(r.varint()?),
                2 => EntityDataValue::VarLong(r.varlong()?),
                3 => EntityDataValue::Float(r.f32()?),
                4 => EntityDataValue::String(r.string(32767)?),
                5 => EntityDataValue::Component(Component::decode(r)?),
                6 => EntityDataValue::OptComponent(Option::<Component>::decode(r)?),
                7 => EntityDataValue::Item(OptionalItem::dec(r)?),
                8 => EntityDataValue::Bool(r.bool()?),
                9 => EntityDataValue::Rotations([r.f32()?, r.f32()?, r.f32()?]),
                10 => EntityDataValue::BlockPos(BlockPos::decode(r)?),
                11 => EntityDataValue::OptBlockPos(Option::<BlockPos>::decode(r)?),
                12 => EntityDataValue::Direction(Direction::decode(r)?),
                14 => EntityDataValue::BlockState(r.varint()?),
                15 => EntityDataValue::OptBlockState(r.varint()?),
                19 => EntityDataValue::OptUnsignedInt(match r.varint()? {
                    0 => None,
                    v => Some(v.wrapping_sub(1) as u32),
                }),
                20 => EntityDataValue::Pose(r.varint()?),
                42 => EntityDataValue::Arm(r.varint()?),
                s => return Err(ProtoError::Other(format!("unimplemented: entity data serializer {s}"))),
            };
            values.push((idx, v));
        }
        Ok(SetEntityData { id, values })
    }
}
impl_packet!(SetEntityData = cb::SET_ENTITY_DATA, "set_entity_data");

packet! {
    SetEntityMotion = cb::SET_ENTITY_MOTION, "set_entity_motion" { id: i32 as VarInt, movement: Vec3 as LpVec3 }
}

/// vanilla: ClientboundSetEquipmentPacket
#[derive(Clone, Debug, PartialEq)]
pub struct SetEquipment {
    pub id: i32,
    /// (EquipmentSlot ordinal, item)
    pub slots: Vec<(u8, ItemStack)>,
}
impl Encode for SetEquipment {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.id);
        let n = self.slots.len();
        for (i, (slot, item)) in self.slots.iter().enumerate() {
            w.put_u8(if i + 1 != n { slot | 0x80 } else { *slot });
            OptionalItem::enc(item, w);
        }
    }
}
impl Decode for SetEquipment {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.varint()?;
        let mut slots = Vec::new();
        loop {
            let b = r.u8()?;
            slots.push((b & 0x7F, OptionalItem::dec(r)?));
            if b & 0x80 == 0 || slots.len() > 32 {
                break;
            }
        }
        Ok(SetEquipment { id, slots })
    }
}
impl_packet!(SetEquipment = cb::SET_EQUIPMENT, "set_equipment");

packet! {
    SetExperience = cb::SET_EXPERIENCE, "set_experience" {
        progress: f32,
        level: i32 as VarInt,
        total: i32 as VarInt,
    }
}
packet! { SetHealth = cb::SET_HEALTH, "set_health" { health: f32, food: i32 as VarInt, saturation: f32 } }
packet! { SetHeldSlot = cb::SET_HELD_SLOT, "set_held_slot" { slot: i32 as VarInt } }
packet! {
    SetSimulationDistance = cb::SET_SIMULATION_DISTANCE, "set_simulation_distance" { distance: i32 as VarInt }
}

wire_struct! {
    /// vanilla: ClockNetworkState
    pub struct ClockState { total_ticks: i64 as VarLong, partial_tick: f32, rate: f32 }
}
wire_struct! {
    /// One clock update: `minecraft:world_clock` registry id (holderRegistry) → state.
    pub struct ClockUpdate { clock: i32 as VarInt, state: ClockState }
}

packet! {
    /// vanilla: ClientboundSetTimePacket (26.3: game time + per-clock states)
    SetTime = cb::SET_TIME, "set_time" { game_time: i64, clocks: Vec<ClockUpdate> }
}

packet! {
    /// vanilla: ClientboundSwingAnimationPacket (SwingAnimation: type id 0 none/1 whack/2 stab,
    /// duration ticks; vanilla default whack/6)
    SwingAnimation = cb::SWING_ANIMATION, "swing_animation" {
        id: i32 as VarInt,
        hand: Hand,
        kind: i32 as VarInt,
        duration: i32 as VarInt,
    }
}
packet! { SetTitleText = cb::SET_TITLE_TEXT, "set_title_text" { text: Component } }

packet! {
    /// vanilla: ClientboundSystemChatPacket
    SystemChat = cb::SYSTEM_CHAT, "system_chat" { content: Component, overlay: bool }
}

packet! { TabList = cb::TAB_LIST, "tab_list" { header: Component, footer: Component } }

packet! {
    /// vanilla: ClientboundTeleportEntityPacket
    TeleportEntity = cb::TELEPORT_ENTITY, "teleport_entity" {
        id: i32 as VarInt,
        change: PosMoveRot,
        relatives: i32,
        on_ground: bool,
    }
}

packet! { TickingState = cb::TICKING_STATE, "ticking_state" { tick_rate: f32, frozen: bool } }
packet! { TickingStep = cb::TICKING_STEP, "ticking_step" { steps: i32 as VarInt } }
packet! { StartConfiguration = cb::START_CONFIGURATION, "start_configuration" {} }

packet! {
    /// vanilla: ClientboundUpdateRecipesPacket (raw body; `[0, 0]` = no property sets, no
    /// stonecutter recipes)
    UpdateRecipes = cb::UPDATE_RECIPES, "update_recipes" { raw: Vec<u8> as RestBytes<2097152> }
}

// ---- gameplay: block entities, block events, containers, entities ----------------------------

/// `ByteBufCodecs.TRUSTED_COMPOUND_TAG`: a network-NBT compound (never absent).
pub struct TrustedCompound;
impl FieldCodec<mc_nbt::Compound> for TrustedCompound {
    fn enc(v: &mc_nbt::Compound, w: &mut Vec<u8>) {
        w.put_nbt(&mc_nbt::Tag::Compound(v.clone()));
    }
    fn dec(r: &mut Reader<'_>) -> Result<mc_nbt::Compound> {
        match r.nbt()? {
            Some(mc_nbt::Tag::Compound(c)) => Ok(c),
            None => Ok(mc_nbt::Compound::new()),
            Some(_) => Err(ProtoError::Other("expected a compound tag".into())),
        }
    }
}

packet! {
    /// vanilla: ClientboundBlockEntityDataPacket (`kind` = block_entity_type registry id)
    BlockEntityData = cb::BLOCK_ENTITY_DATA, "block_entity_data" {
        pos: BlockPos,
        kind: i32 as VarInt,
        tag: mc_nbt::Compound as TrustedCompound,
    }
}

packet! {
    /// vanilla: ClientboundBlockEventPacket (`block` = block registry id)
    BlockEvent = cb::BLOCK_EVENT, "block_event" { pos: BlockPos, b0: u8, b1: u8, block: i32 as VarInt }
}

packet! {
    /// vanilla: ClientboundSoundPacket — `sound` is the `minecraft:sound_event` registry id + 1
    /// (inline sound events, holder id 0, are not supported); positions are `(int)(v * 8.0)`.
    Sound = cb::SOUND, "sound" {
        sound: i32 as VarInt,
        source: i32 as VarInt,
        x: i32,
        y: i32,
        z: i32,
        volume: f32,
        pitch: f32,
        seed: i64,
    }
}

packet! {
    /// vanilla: ClientboundTakeItemEntityPacket
    TakeItemEntity = cb::TAKE_ITEM_ENTITY, "take_item_entity" {
        item_id: i32 as VarInt,
        player_id: i32 as VarInt,
        amount: i32 as VarInt,
    }
}

packet! {
    /// vanilla: ClientboundOpenScreenPacket (`menu` = menu registry id)
    OpenScreen = cb::OPEN_SCREEN, "open_screen" { container_id: i32 as VarInt, menu: i32 as VarInt, title: Component }
}

packet! {
    /// vanilla: ClientboundContainerClosePacket
    ContainerCloseC = cb::CONTAINER_CLOSE, "container_close" { container_id: i32 as VarInt }
}

packet! {
    /// vanilla: ClientboundContainerSetDataPacket
    ContainerSetData = cb::CONTAINER_SET_DATA, "container_set_data" { container_id: i32 as VarInt, id: i16, value: i16 }
}

packet! {
    /// vanilla: ClientboundSetCursorItemPacket
    SetCursorItem = cb::SET_CURSOR_ITEM, "set_cursor_item" { item: ItemStack as OptionalItem }
}

packet! {
    /// vanilla: ClientboundSetPlayerInventoryPacket (slot in `Inventory` numbering)
    SetPlayerInventory = cb::SET_PLAYER_INVENTORY, "set_player_inventory" { slot: i32 as VarInt, item: ItemStack as OptionalItem }
}

packet! {
    /// vanilla: ClientboundAddTransientBlockPacket
    AddTransientBlock = cb::ADD_TRANSIENT_BLOCK, "add_transient_block" { pos: BlockPos, state: i32 as VarInt }
}

packet! {
    /// vanilla: ClientboundOpenSignEditorPacket (`slot`: SignTextSlot id, 0 back / 1 front)
    OpenSignEditor = cb::OPEN_SIGN_EDITOR, "open_sign_editor" { pos: BlockPos, slot: i32 as VarInt }
}

packet! {
    /// vanilla: ClientboundSetPassengersPacket
    SetPassengers = cb::SET_PASSENGERS, "set_passengers" { vehicle: i32 as VarInt, passengers: Vec<i32> as ListOf<VarInt> }
}

/// vanilla: HashedStack.ActualItem — the client's prediction of a slot (component values are
/// CRC32C hashes of their persistent encoding, see `HashedPatchMap`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashedStack {
    /// `minecraft:item` registry id
    pub item: i32,
    pub count: i32,
    /// (data component type id, hash)
    pub added: Vec<(i32, i32)>,
    pub removed: Vec<i32>,
}
impl Encode for HashedStack {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.item);
        w.put_varint(self.count);
        w.put_varint(self.added.len() as i32);
        for (t, h) in &self.added {
            w.put_varint(*t);
            w.put_i32(*h);
        }
        w.put_varint(self.removed.len() as i32);
        for t in &self.removed {
            w.put_varint(*t);
        }
    }
}
impl Decode for HashedStack {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let item = r.varint()?;
        let count = r.varint()?;
        // vanilla: ByteBufCodecs.map(..., 256) / collection(..., 256)
        let n = r.count("hashed components", 256, 5)?;
        let mut added = Vec::with_capacity(n);
        for _ in 0..n {
            added.push((r.varint()?, r.i32()?));
        }
        let n = r.count("removed components", 256, 1)?;
        let mut removed = Vec::with_capacity(n);
        for _ in 0..n {
            removed.push(r.varint()?);
        }
        Ok(HashedStack { item, count, added, removed })
    }
}

/// vanilla: ServerboundContainerClickPacket (`input` = ContainerInput id; `changed` ≤ 128 slots;
/// `None` = HashedStack.EMPTY)
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerClick {
    pub container_id: i32,
    pub state_id: i32,
    pub slot: i16,
    pub button: i8,
    pub input: i32,
    pub changed: Vec<(i16, Option<HashedStack>)>,
    pub carried: Option<HashedStack>,
}
impl Encode for ContainerClick {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.container_id);
        w.put_varint(self.state_id);
        w.put_i16(self.slot);
        w.put_u8(self.button as u8);
        w.put_varint(self.input);
        w.put_varint(self.changed.len() as i32);
        for (s, h) in &self.changed {
            w.put_i16(*s);
            h.encode(w);
        }
        self.carried.encode(w);
    }
}
impl Decode for ContainerClick {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let container_id = r.varint()?;
        let state_id = r.varint()?;
        let slot = r.i16()?;
        let button = r.i8()?;
        // vanilla ContainerInput: ByIdMap ZERO strategy (unknown ids are PICKUP)
        let input = match r.varint()? {
            v @ 0..=6 => v,
            _ => 0,
        };
        let n = r.count("changed slots", 128, 3)?;
        let mut changed = Vec::with_capacity(n);
        for _ in 0..n {
            changed.push((r.i16()?, Option::<HashedStack>::decode(r)?));
        }
        let carried = Option::<HashedStack>::decode(r)?;
        Ok(ContainerClick { container_id, state_id, slot, button, input, changed, carried })
    }
}
impl_packet!(ContainerClick = sb::CONTAINER_CLICK, "container_click");

packet! {
    /// vanilla: ServerboundContainerButtonClickPacket
    ContainerButtonClick = sb::CONTAINER_BUTTON_CLICK, "container_button_click" { container_id: i32 as VarInt, button_id: i32 as VarInt }
}

// ---- menus, recipe book, advancements (gameplay C; wire formats from the 26.3 STREAM_CODECs) ----
packet! {
    /// vanilla: ServerboundRenameItemPacket (`readUtf()`, 32767)
    RenameItem = sb::RENAME_ITEM, "rename_item" { name: String }
}
packet! {
    /// vanilla: ServerboundSelectTradePacket
    SelectTrade = sb::SELECT_TRADE, "select_trade" { item: i32 as VarInt }
}
packet! {
    /// vanilla: ServerboundSetBeaconPacket (`minecraft:mob_effect` registry ids)
    SetBeacon = sb::SET_BEACON, "set_beacon" { primary: Option<i32> as OptionOf<VarInt>, secondary: Option<i32> as OptionOf<VarInt> }
}
packet! {
    /// vanilla: ServerboundPlaceRecipePacket (`recipe` = RecipeDisplayId)
    PlaceRecipe = sb::PLACE_RECIPE, "place_recipe" { container_id: i32 as VarInt, recipe: i32 as VarInt, use_max_items: bool }
}
packet! {
    /// vanilla: ServerboundRecipeBookChangeSettingsPacket (`book_type` = RecipeBookType ordinal)
    RecipeBookChangeSettings = sb::RECIPE_BOOK_CHANGE_SETTINGS, "recipe_book_change_settings" { book_type: i32 as VarInt, is_open: bool, is_filtering: bool }
}
packet! {
    /// vanilla: ServerboundRecipeBookSeenRecipePacket (RecipeDisplayId)
    RecipeBookSeenRecipe = sb::RECIPE_BOOK_SEEN_RECIPE, "recipe_book_seen_recipe" { recipe: i32 as VarInt }
}
packet! {
    /// vanilla: ServerboundContainerSlotStateChangedPacket (crafter slots)
    ContainerSlotStateChanged = sb::CONTAINER_SLOT_STATE_CHANGED, "container_slot_state_changed" { slot_id: i32 as VarInt, container_id: i32 as VarInt, new_state: bool }
}
packet! {
    /// vanilla: ServerboundSelectBundleItemPacket
    SelectBundleItem = sb::BUNDLE_ITEM_SELECTED, "bundle_item_selected" { slot_id: i32 as VarInt, selected_item_index: i32 as VarInt }
}

/// vanilla: ServerboundSeenAdvancementsPacket (action 0 = OPENED_TAB with a tab id, 1 = CLOSED_SCREEN)
#[derive(Clone, Debug, PartialEq)]
pub struct SeenAdvancements {
    pub action: i32,
    pub tab: Option<String>,
}
impl Encode for SeenAdvancements {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.action);
        if self.action == 0 {
            w.put_str(self.tab.as_deref().unwrap_or("minecraft:"));
        }
    }
}
impl Decode for SeenAdvancements {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let action = r.varint()?;
        if !(0..=1).contains(&action) {
            return Err(ProtoError::Other(format!("invalid seen-advancements action {action}")));
        }
        let tab = if action == 0 { Some(r.string(32767)?) } else { None };
        Ok(SeenAdvancements { action, tab })
    }
}
impl_packet!(SeenAdvancements = sb::SEEN_ADVANCEMENTS, "seen_advancements");

/// vanilla: ServerboundEditBookPacket (pages: ≤ 100 × utf(1024), title: optional utf(32))
#[derive(Clone, Debug, PartialEq)]
pub struct EditBook {
    pub slot: i32,
    pub pages: Vec<String>,
    pub title: Option<String>,
}
impl Encode for EditBook {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_varint(self.slot);
        w.put_varint(self.pages.len() as i32);
        for p in &self.pages {
            w.put_str(p);
        }
        match &self.title {
            Some(t) => {
                w.put_bool(true);
                w.put_str(t);
            }
            None => w.put_bool(false),
        }
    }
}
impl Decode for EditBook {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let slot = r.varint()?;
        let n = r.count("book pages", 100, 1)?;
        let mut pages = Vec::with_capacity(n);
        for _ in 0..n {
            pages.push(r.string(1024)?);
        }
        let title = if r.bool()? { Some(r.string(32)?) } else { None };
        Ok(EditBook { slot, pages, title })
    }
}
impl_packet!(EditBook = sb::EDIT_BOOK, "edit_book");

/// `ByteBufCodecs.stringUtf8(384).apply(fixedSizeList(4))`
pub struct SignLines;
impl FieldCodec<Vec<String>> for SignLines {
    fn enc(v: &Vec<String>, w: &mut Vec<u8>) {
        w.put_varint(v.len() as i32);
        for s in v {
            w.put_str(s);
        }
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<String>> {
        let n = r.varint()?;
        if n != 4 {
            return Err(ProtoError::InvalidValue { what: "sign line count", value: n as i64 });
        }
        (0..4).map(|_| r.string(384)).collect()
    }
}

packet! {
    /// vanilla: ServerboundSignUpdatePacket (`slot`: SignTextSlot id, 0 back / 1 front)
    SignUpdate = sb::SIGN_UPDATE, "sign_update" { pos: BlockPos, lines: Vec<String> as SignLines, slot: i32 as VarInt }
}

packet! {
    /// vanilla: ServerboundPickItemFromEntityPacket
    PickItemFromEntity = sb::PICK_ITEM_FROM_ENTITY, "pick_item_from_entity" { id: i32 as VarInt, include_data: bool }
}

// ---- commands tree --------------------------------------------------------------------------

/// One node of `ClientboundCommandsPacket`.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandNode {
    /// type (0 root, 1 literal, 2 argument) | 4 executable | 8 redirect | 16 suggestions |
    /// 32 restricted
    pub flags: u8,
    pub children: Vec<i32>,
    pub redirect: i32,
    pub name: String,
    /// `minecraft:command_argument_type` id followed by the serializer's properties.
    pub parser: Option<(i32, Vec<u8>)>,
    pub suggestions: Option<String>,
}

pub mod node_flags {
    pub const ROOT: u8 = 0;
    pub const LITERAL: u8 = 1;
    pub const ARGUMENT: u8 = 2;
    pub const EXECUTABLE: u8 = 4;
    pub const REDIRECT: u8 = 8;
    pub const CUSTOM_SUGGESTIONS: u8 = 16;
    pub const RESTRICTED: u8 = 32;
}

impl Encode for CommandNode {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_u8(self.flags);
        w.put_varint(self.children.len() as i32);
        for c in &self.children {
            w.put_varint(*c);
        }
        if self.flags & node_flags::REDIRECT != 0 {
            w.put_varint(self.redirect);
        }
        match self.flags & 3 {
            1 => w.put_str(&self.name),
            2 => {
                w.put_str(&self.name);
                if let Some((id, props)) = &self.parser {
                    w.put_varint(*id);
                    w.extend_from_slice(props);
                }
                if self.flags & node_flags::CUSTOM_SUGGESTIONS != 0 {
                    w.put_str(self.suggestions.as_deref().unwrap_or("minecraft:ask_server"));
                }
            }
            _ => {}
        }
    }
}

/// vanilla: ClientboundCommandsPacket (encode-only; argument properties are opaque)
#[derive(Clone, Debug, PartialEq)]
pub struct Commands {
    pub nodes: Vec<CommandNode>,
    pub root: i32,
}
impl Encode for Commands {
    fn encode(&self, w: &mut Vec<u8>) {
        self.nodes.encode(w);
        w.put_varint(self.root);
    }
}
impl Decode for Commands {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        // Argument property layouts depend on the parser; skip node parsing and keep raw.
        let _ = r.rest();
        Ok(Commands { nodes: Vec::new(), root: 0 })
    }
}
impl_packet!(Commands = cb::COMMANDS, "commands");

wire_struct! {
    /// vanilla: ClientboundCommandSuggestionsPacket.Entry
    pub struct Suggestion { text: String, tooltip: Option<Component> }
}
packet! {
    /// vanilla: ClientboundCommandSuggestionsPacket
    CommandSuggestions = cb::COMMAND_SUGGESTIONS, "command_suggestions" {
        id: i32 as VarInt,
        start: i32 as VarInt,
        length: i32 as VarInt,
        suggestions: Vec<Suggestion>,
    }
}

// ---- serverbound --------------------------------------------------------------------------

packet! {
    /// vanilla: ServerboundAcceptTeleportationPacket (26.3 echoes the accepted position)
    AcceptTeleportation = sb::ACCEPT_TELEPORTATION, "accept_teleportation" {
        id: i32 as VarInt,
        x: f64,
        y: f64,
        z: f64,
        y_rot: f32,
        x_rot: f32,
    }
}
packet! { Attack = sb::ATTACK, "attack" { entity_id: i32 as VarInt } }
packet! { ChangeGameModeS = sb::CHANGE_GAME_MODE, "change_game_mode" { game_mode: u8 as GameModeId } }
packet! { ChatAck = sb::CHAT_ACK, "chat_ack" { offset: i32 as VarInt } }
packet! {
    /// vanilla: ServerboundChatCommandPacket
    ChatCommand = sb::CHAT_COMMAND, "chat_command" { command: String }
}
packet! {
    /// vanilla: ServerboundChatCommandSignedPacket
    ChatCommandSigned = sb::CHAT_COMMAND_SIGNED, "chat_command_signed" {
        command: String,
        timestamp: i64,
        salt: i64,
        argument_signatures: Vec<ArgumentSignature> as ArgSigList,
        last_seen: LastSeenUpdate,
    }
}
packet! {
    /// vanilla: ServerboundChatPacket
    Chat = sb::CHAT, "chat" {
        message: String as Str<256>,
        timestamp: i64,
        salt: i64,
        signature: Option<Vec<u8>> as OptionOf<Signature>,
        last_seen: LastSeenUpdate,
    }
}
packet! { ChatSessionUpdate = sb::CHAT_SESSION_UPDATE, "chat_session_update" { session: ChatSessionData } }
packet! {
    ChunkBatchReceived = sb::CHUNK_BATCH_RECEIVED, "chunk_batch_received" { desired_chunks_per_tick: f32 }
}
packet! { ClientCommand = sb::CLIENT_COMMAND, "client_command" { action: i32 as VarInt } }
packet! { ClientTickEnd = sb::CLIENT_TICK_END, "client_tick_end" {} }
packet! { ClientInformationPlay = sb::CLIENT_INFORMATION, "client_information" { info: ClientInformation } }
packet! {
    /// vanilla: ServerboundCommandSuggestionPacket (max 32500 chars)
    CommandSuggestion = sb::COMMAND_SUGGESTION, "command_suggestion" { id: i32 as VarInt, command: String as Str<32500> }
}
packet! { ConfigurationAcknowledged = sb::CONFIGURATION_ACKNOWLEDGED, "configuration_acknowledged" {} }
packet! { ContainerClose = sb::CONTAINER_CLOSE, "container_close" { container_id: i32 as VarInt } }
packet! {
    CustomPayloadPlay = sb::CUSTOM_PAYLOAD, "custom_payload" { channel: String, data: Vec<u8> as RestBytes<32767> }
}
packet! {
    /// vanilla: ServerboundInteractPacket (26.3)
    Interact = sb::INTERACT, "interact" { entity_id: i32 as VarInt, hand: Hand, location: Vec3 as LpVec3, sneaking: bool }
}
packet! { KeepAlivePlay = sb::KEEP_ALIVE, "keep_alive" { id: i64 } }

packet! {
    /// vanilla: ServerboundMovePlayerPacket.Pos (flags: 1 = on ground, 2 = horizontal collision)
    MovePlayerPos = sb::MOVE_PLAYER_POS, "move_player_pos" { x: f64, y: f64, z: f64, flags: u8 }
}
packet! {
    MovePlayerPosRot = sb::MOVE_PLAYER_POS_ROT, "move_player_pos_rot" {
        x: f64,
        y: f64,
        z: f64,
        y_rot: f32,
        x_rot: f32,
        flags: u8,
    }
}
packet! { MovePlayerRot = sb::MOVE_PLAYER_ROT, "move_player_rot" { y_rot: f32, x_rot: f32, flags: u8 } }
packet! { MovePlayerStatusOnly = sb::MOVE_PLAYER_STATUS_ONLY, "move_player_status_only" { flags: u8 } }

packet! {
    PickItemFromBlock = sb::PICK_ITEM_FROM_BLOCK, "pick_item_from_block" { pos: BlockPos, include_data: bool }
}
packet! { PingRequestPlay = sb::PING_REQUEST, "ping_request" { time: i64 } }
packet! {
    /// vanilla: ServerboundPlayerAbilitiesPacket (only the flying bit)
    PlayerAbilitiesS = sb::PLAYER_ABILITIES, "player_abilities" { flags: u8 }
}
packet! {
    /// vanilla: ServerboundPlayerActionPacket (direction is an unsigned byte 3D value)
    PlayerAction = sb::PLAYER_ACTION, "player_action" {
        action: i32 as VarInt,
        pos: BlockPos,
        direction: u8,
        sequence: i32 as VarInt,
    }
}

/// vanilla: ServerboundPlayerActionPacket.Action ordinals
pub mod player_action {
    pub const START_DESTROY_BLOCK: i32 = 0;
    pub const CHANGE_DESTROY_DIRECTION: i32 = 1;
    pub const ABORT_DESTROY_BLOCK: i32 = 2;
    pub const STOP_DESTROY_BLOCK: i32 = 3;
    pub const DROP_ALL_ITEMS: i32 = 4;
    pub const DROP_ITEM: i32 = 5;
    pub const RELEASE_USE_ITEM: i32 = 6;
    pub const SWAP_ITEM_WITH_OFFHAND: i32 = 7;
    pub const STAB: i32 = 8;
}

packet! {
    PlayerCommand = sb::PLAYER_COMMAND, "player_command" { id: i32 as VarInt, action: i32 as VarInt, data: i32 as VarInt }
}
packet! { PlayerInput = sb::PLAYER_INPUT, "player_input" { flags: u8 } }
packet! { PlayerLoaded = sb::PLAYER_LOADED, "player_loaded" {} }
packet! { PongPlay = sb::PONG, "pong" { id: i32 } }
packet! { Punch = sb::PUNCH, "punch" {} }
packet! { SetCarriedItem = sb::SET_CARRIED_ITEM, "set_carried_item" { slot: i16 } }
packet! {
    /// vanilla: ServerboundSetCreativeModeSlotPacket (OPTIONAL_UNTRUSTED_STREAM_CODEC)
    SetCreativeModeSlot = sb::SET_CREATIVE_MODE_SLOT, "set_creative_mode_slot" { slot: i16, item: ItemStack as UntrustedItem }
}

/// vanilla: BlockHitResult.STREAM_CODEC
#[derive(Clone, Debug, PartialEq)]
pub struct BlockHit {
    pub pos: BlockPos,
    pub face: Direction,
    pub cursor: (f32, f32, f32),
    pub inside: bool,
    pub world_border: bool,
}
impl Encode for BlockHit {
    fn encode(&self, w: &mut Vec<u8>) {
        self.pos.encode(w);
        self.face.encode(w);
        w.put_f32(self.cursor.0);
        w.put_f32(self.cursor.1);
        w.put_f32(self.cursor.2);
        w.put_bool(self.inside);
        w.put_bool(self.world_border);
    }
}
impl Decode for BlockHit {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(BlockHit {
            pos: BlockPos::decode(r)?,
            face: Direction::decode(r)?,
            cursor: (r.f32()?, r.f32()?, r.f32()?),
            inside: r.bool()?,
            world_border: r.bool()?,
        })
    }
}

packet! {
    /// vanilla: ServerboundUseItemOnPacket
    UseItemOn = sb::USE_ITEM_ON, "use_item_on" { hand: Hand, hit: BlockHit, sequence: i32 as VarInt }
}
packet! {
    /// vanilla: ServerboundUseItemPacket
    UseItem = sb::USE_ITEM, "use_item" { hand: Hand, sequence: i32 as VarInt, y_rot: f32, x_rot: f32 }
}

/// `ArgumentSignatures` list (max 8)
pub struct ArgSigList;
impl FieldCodec<Vec<ArgumentSignature>> for ArgSigList {
    fn enc(v: &Vec<ArgumentSignature>, w: &mut Vec<u8>) {
        v.encode(w);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<ArgumentSignature>> {
        let n = r.count("argument signatures", 8, 1)?;
        (0..n).map(|_| ArgumentSignature::decode(r)).collect()
    }
}

crate::packet_enum!(
    Serverbound,
    "play",
    sb::NAMES {
        AcceptTeleportation,
        Attack,
        ChangeGameModeS,
        ChatAck,
        ChatCommand,
        ChatCommandSigned,
        Chat,
        ChatSessionUpdate,
        ChunkBatchReceived,
        ClientCommand,
        ClientTickEnd,
        ClientInformationPlay,
        CommandSuggestion,
        ConfigurationAcknowledged,
        ContainerClose,
        CustomPayloadPlay,
        Interact,
        KeepAlivePlay,
        MovePlayerPos,
        MovePlayerPosRot,
        MovePlayerRot,
        MovePlayerStatusOnly,
        PickItemFromBlock,
        PingRequestPlay,
        PlayerAbilitiesS,
        PlayerAction,
        PlayerCommand,
        PlayerInput,
        PlayerLoaded,
        PongPlay,
        Punch,
        SetCarriedItem,
        SetCreativeModeSlot,
        UseItemOn,
        UseItem,
        ContainerClick,
        ContainerButtonClick,
        SignUpdate,
        PickItemFromEntity,
        RenameItem,
        SelectTrade,
        SetBeacon,
        PlaceRecipe,
        RecipeBookChangeSettings,
        RecipeBookSeenRecipe,
        ContainerSlotStateChanged,
        SelectBundleItem,
        SeenAdvancements,
        EditBook
    }
);

crate::packet_enum!(
    Clientbound,
    "play",
    cb::NAMES {
        BundleDelimiter,
        AddEntity,
        Animate,
        BlockChangedAck,
        BlockDestruction,
        BlockUpdate,
        ChangeDifficulty,
        ChunkBatchFinished,
        ChunkBatchStart,
        ContainerSetContent,
        ContainerSetSlot,
        CustomPayload,
        Disconnect,
        DisguisedChat,
        EntityEvent,
        EntityPositionSync,
        ForgetLevelChunk,
        GameEvent,
        InitializeBorder,
        KeepAlive,
        LevelChunkWithLight,
        LevelEvent,
        LightUpdate,
        Login,
        MoveEntityPos,
        MoveEntityPosRot,
        MoveEntityRot,
        PingPlay,
        PongResponsePlay,
        PlayerAbilities,
        PlayerChat,
        PlayerInfoRemove,
        PlayerInfoUpdate,
        PlayerPosition,
        RemoveEntities,
        Respawn,
        RotateHead,
        SectionBlocksUpdate,
        ServerData,
        SetActionBarText,
        SetChunkCacheCenter,
        SetChunkCacheRadius,
        SetDefaultSpawnPosition,
        SetEntityData,
        SetEntityMotion,
        SetEquipment,
        SetExperience,
        SetHealth,
        SetHeldSlot,
        SetSimulationDistance,
        SetTime,
        SetTitleText,
        SystemChat,
        TabList,
        TeleportEntity,
        TickingState,
        TickingStep,
        StartConfiguration,
        Commands,
        CommandSuggestions,
        SwingAnimation,
        BlockEntityData,
        BlockEvent,
        Sound,
        TakeItemEntity,
        OpenScreen,
        ContainerCloseC,
        ContainerSetData,
        SetCursorItem,
        SetPlayerInventory,
        AddTransientBlock,
        OpenSignEditor,
        SetPassengers
    }
);

#[cfg(test)]
mod gameplay_tests {
    use super::*;
    use crate::packets::{Packet, decode_body, encode_packet, split_id};

    fn round_trip<P: Packet + PartialEq + std::fmt::Debug>(p: &P) {
        let payload = encode_packet(p);
        let (id, body) = split_id(&payload).unwrap();
        assert_eq!(id, P::ID);
        assert_eq!(&decode_body::<P>(body).unwrap(), p);
    }

    #[test]
    fn container_click_round_trip() {
        let h = HashedStack { item: 1, count: 3, added: vec![(5, -12345)], removed: vec![7] };
        round_trip(&ContainerClick {
            container_id: 0,
            state_id: 9,
            slot: 36,
            button: 1,
            input: 5,
            changed: vec![(36, Some(h.clone())), (37, None)],
            carried: Some(h),
        });
        // a negative slot (-999 = clicked outside) and an empty carried stack
        round_trip(&ContainerClick { container_id: 2, state_id: 0, slot: -999, button: 0, input: 0, changed: vec![], carried: None });
    }

    #[test]
    fn gameplay_packets_round_trip() {
        let mut tag = mc_nbt::Compound::new();
        tag.insert("Text".into(), mc_nbt::Tag::String("hi".into()));
        round_trip(&BlockEntityData { pos: BlockPos::new(1, -2, 3), kind: 7, tag });
        round_trip(&BlockEvent { pos: BlockPos::new(0, 64, 0), b0: 1, b1: 2, block: 180 });
        round_trip(&TakeItemEntity { item_id: 10, player_id: 1, amount: 64 });
        round_trip(&OpenScreen { container_id: 1, menu: 2, title: Component::text("Chest") });
        round_trip(&ContainerSetData { container_id: 1, id: 0, value: -5 });
        round_trip(&SetCursorItem { item: ItemStack::new(1, 2) });
        round_trip(&SignUpdate { pos: BlockPos::new(0, 0, 0), lines: vec!["a".into(), "".into(), "c".into(), "d".into()], slot: 1 });
        let data = SetEntityData {
            id: 4,
            values: vec![
                (8, EntityDataValue::Item(ItemStack::new(3, 1))),
                (9, EntityDataValue::BlockPos(BlockPos::new(1, 2, 3))),
                (10, EntityDataValue::OptBlockState(0)),
                (11, EntityDataValue::OptUnsignedInt(Some(4))),
                (12, EntityDataValue::OptUnsignedInt(None)),
            ],
        };
        round_trip(&data);
    }
}
