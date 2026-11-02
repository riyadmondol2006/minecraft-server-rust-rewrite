//! Persona bots: protocol clients that play like real survival players at 20 Hz (movement with
//! vanilla client physics, survival dig timing, block placement, attacks, eating, containers,
//! crafting, chat and commands), reconnect after restarts, and record outcomes (kicks,
//! rubber-banding, rejected actions, inventory resyncs, persistence mismatches, latencies).
//! Behaviour lives in `persona.rs`; this module is the client "engine". Every decision draws from
//! a per-bot RNG seeded by (scenario seed, bot name), so Java and mcrs get the same workload.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use mc_data::BlockState;
use mc_data::packets::play::clientbound as cb;
use mc_protocol::codec::Reader;
use mc_protocol::frame::{Compressor, FrameDecoder, encode_frame};
use mc_protocol::packets::config::{self, ClientInformation};
use mc_protocol::packets::play::{self, BlockHit, HashedStack, player_action};
use mc_protocol::packets::{Packet, decode_body, encode_packet, handshake, login};
use mc_protocol::types::{BlockPos, Direction, Hand};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::bot::in_view;
use crate::persona::{self, Kind, Persona};
use crate::physics::{self, Body, Input};
use crate::world::ClientWorld;

// ------------------------------------------------------------------ RNG

/// SplitMix64 — tiny, deterministic, good enough for workload choices.
#[derive(Clone, Debug)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64, name: &str) -> Rng {
        let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
        for b in name.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01B3);
        }
        Rng(h)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi.saturating_sub(lo) + 1)
    }
    pub fn f(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.f() < p
    }
}

// ------------------------------------------------------------------ control + stats

/// Driver → bots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Run,
    /// The server is being restarted or killed on purpose: disconnects are expected; keep retrying.
    Restarting,
    /// Like `Restarting`, but the server is SIGKILLed (losses since the last save are expected).
    Killing,
    Stop,
}

#[derive(Clone, Debug)]
pub struct PCfg {
    pub host: String,
    pub port: u16,
    pub name: String,
    pub kind: Kind,
    pub seed: u64,
    pub view: u8,
    /// Index of this bot among bots of its kind (site placement).
    pub index: u32,
    /// For login-storm bots: leave after this long and do not come back.
    pub leave_after: Option<Duration>,
    /// Other bot names (for /msg and /tp targets).
    pub peers: Vec<String>,
    /// (kind, index) of every persona in the fleet (sites keep their distance deterministically).
    pub others: Vec<(Kind, u32)>,
}

const CAP: usize = 40;

fn push_capped<T>(v: &mut Vec<T>, x: T) {
    if v.len() < CAP {
        v.push(x);
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Counted {
    pub count: u64,
    /// First distinct messages (capped).
    pub examples: Vec<String>,
}
impl Counted {
    pub fn add(&mut self, msg: impl Into<String>) {
        self.count += 1;
        let m = msg.into();
        if self.examples.len() < 12 && !self.examples.contains(&m) {
            self.examples.push(m);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PStats {
    pub name: String,
    pub kind: String,
    pub sessions: u64,
    pub connect_failures: Counted,
    pub login_ms: Vec<f64>,
    /// Server-initiated disconnects with a reason while no restart was in progress (kicks).
    pub kicks: Counted,
    /// Connection lost without a disconnect packet while no restart was in progress.
    pub connection_lost: Counted,
    pub expected_disconnects: u64,
    pub voluntary_quits: u64,
    pub play_seconds: f64,
    /// Server teleports we did not cause (moved wrongly / too quickly / into a block ...).
    pub corrections: u64,
    pub correction_examples: Vec<String>,
    /// Server teleports within 3 s of a (re)spawn (vanilla 26.3 flags a fast teleport accept as
    /// "moved too quickly" before the connection's first tick; kept apart from `corrections`).
    pub login_corrections: u64,
    pub expected_teleports: u64,
    pub commands_sent: u64,
    pub command_errors: Counted,
    pub command_replies: u64,
    pub command_no_reply: Counted,
    pub chat_sent: u64,
    pub chat_echoed: u64,
    pub digs_started: u64,
    pub digs_finished: u64,
    pub digs_confirmed: u64,
    pub digs_rejected: Counted,
    pub places: u64,
    pub places_confirmed: u64,
    pub places_rejected: Counted,
    pub items_picked: u64,
    pub inventory_resyncs: u64,
    pub attacks: u64,
    pub hits_landed: u64,
    pub damage_taken: f64,
    pub deaths: u64,
    pub death_messages: Counted,
    pub respawns: u64,
    pub eats_started: u64,
    pub eats_finished: u64,
    pub container_open_requests: u64,
    pub container_opens: u64,
    pub container_open_failures: Counted,
    pub clicks: u64,
    pub crafts_ok: u64,
    pub crafts_failed: Counted,
    pub smelts_ok: u64,
    pub smelts_failed: Counted,
    pub toggles: u64,
    pub toggles_confirmed: u64,
    pub toggles_failed: Counted,
    pub mobs_summoned: u64,
    pub chunks: u64,
    pub chunk_latency_ms: Vec<f64>,
    pub wire_in: u64,
    pub wire_out: u64,
    pub persistence_checks: u64,
    pub persistence_block_mismatches: Counted,
    pub persistence_blocks_checked: u64,
    pub persistence_inventory_mismatches: Counted,
    pub persistence_position_mismatches: Counted,
    pub item_decode_errors: Counted,
    pub chunk_decode_errors: u64,
    pub bot_errors: Counted,
    pub stuck_events: u64,
    /// Free-form persona progress counters (blocks mined, huts built, ...).
    pub progress: std::collections::BTreeMap<String, u64>,
    /// Set by the benchmark driver during its measurement window.
    #[serde(skip)]
    pub measure: bool,
    /// Chunk delivery latencies observed while `measure` was set (capped).
    pub window_latency_ms: Vec<f64>,
    /// Current tracked view (centre x, centre z, effective radius).
    pub view: Option<(i32, i32, i32)>,
}

impl PStats {
    pub fn bump(&mut self, key: &str, n: u64) {
        *self.progress.entry(key.to_owned()).or_default() += n;
    }
    fn sample_latency(&mut self, v: f64, rng: &mut Rng) {
        if self.measure && self.window_latency_ms.len() < 50_000 {
            self.window_latency_ms.push(v);
        }
        // bounded reservoir
        const MAX: usize = 4000;
        if self.chunk_latency_ms.len() < MAX {
            self.chunk_latency_ms.push(v);
        } else {
            let i = rng.below(self.chunks.max(1)) as usize;
            if i < MAX {
                self.chunk_latency_ms[i] = v;
            }
        }
    }
}

// ------------------------------------------------------------------ items

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: i32,
    pub count: i32,
    pub damage: i32,
    /// Has components the bot does not model (cannot be hashed for clicks).
    pub extra: bool,
}
impl Item {
    pub fn is_empty(&self) -> bool {
        self.count <= 0 || self.id == 0
    }
    pub fn name(&self) -> &'static str {
        mc_data::registries::ITEM.name_of(self.id as u32).unwrap_or("?")
    }
    fn hashed(&self) -> Option<HashedStack> {
        (!self.is_empty()).then(|| HashedStack { item: self.id, count: self.count, added: vec![], removed: vec![] })
    }
}

pub fn item_id(name: &str) -> i32 {
    let n = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
    mc_data::registries::ITEM.id_of(&n).map(|v| v as i32).unwrap_or(0)
}

struct CompIds {
    damage: i32,
    repair_cost: i32,
}
fn comp_ids() -> &'static CompIds {
    use std::sync::OnceLock;
    static C: OnceLock<CompIds> = OnceLock::new();
    C.get_or_init(|| {
        let r = &mc_data::registries::DATA_COMPONENT_TYPE;
        CompIds {
            damage: r.id_of("minecraft:damage").map(|v| v as i32).unwrap_or(-1),
            repair_cost: r.id_of("minecraft:repair_cost").map(|v| v as i32).unwrap_or(-1),
        }
    })
}

/// vanilla `ItemStack.OPTIONAL_STREAM_CODEC`, decoding the components survival tools carry.
fn read_item(r: &mut Reader<'_>) -> Result<Item> {
    let count = r.varint()?;
    if count <= 0 {
        return Ok(Item::default());
    }
    let id = r.varint()?;
    let added = r.varint()?;
    let removed = r.varint()?;
    if !(0..=64).contains(&added) || !(0..=64).contains(&removed) {
        bail!("bad component patch sizes");
    }
    let c = comp_ids();
    let mut it = Item { id, count, damage: 0, extra: false };
    for _ in 0..added {
        let t = r.varint()?;
        if t == c.damage {
            it.damage = r.varint()?;
        } else if t == c.repair_cost {
            let _ = r.varint()?;
            it.extra = true;
        } else {
            let n = mc_data::registries::DATA_COMPONENT_TYPE.name_of(t as u32).unwrap_or("?");
            bail!("unmodelled item component {n} on {}", mc_data::registries::ITEM.name_of(id as u32).unwrap_or("?"));
        }
    }
    for _ in 0..removed {
        r.varint()?;
        it.extra = true;
    }
    Ok(it)
}

// ------------------------------------------------------------------ bot state

#[derive(Clone, Debug)]
pub struct Ent {
    pub kind: &'static str,
    pub pos: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub id: i32,
    pub kind: String,
    pub slots: Vec<Item>,
    pub state_id: i32,
    pub data: HashMap<i16, i16>,
}

#[derive(Clone, Debug)]
pub struct Dig {
    pub pos: (i32, i32, i32),
    pub face: Direction,
    pub progress: f32,
    pub seq: i32,
    pub stopped_at: Option<u64>,
    pub started_at: u64,
}

#[derive(Clone, Debug)]
struct PendingPlace {
    pos: (i32, i32, i32),
    block: u16,
    at: u64,
}

#[derive(Clone, Debug)]
struct PendingToggle {
    pos: (i32, i32, i32),
    before: u16,
    at: u64,
}

/// What survives reconnects (the "player's memory").
#[derive(Default)]
pub struct Memory {
    /// Blocks the server confirmed (pos → state), checked after every reconnect.
    pub ledger: HashMap<(i32, i32, i32), u16>,
    pub inv_snapshot: Option<Vec<Item>>,
    pub last_pos: Option<[f64; 3]>,
    /// The previous session ended because of a planned restart or our own quit.
    pub check_on_rejoin: bool,
    pub kill_recovery: bool,
}

pub struct Bot {
    pub cfg: PCfg,
    pub rng: Rng,
    pub stats: Arc<Mutex<PStats>>,
    pub mem: Memory,
    // session
    pub tick: u64,
    pub eid: i32,
    pub body: Body,
    pub spawned: bool,
    loaded_sent: bool,
    /// Tick of the last (re)spawn teleport (the loading screen stays up ≥ 10 ticks).
    spawn_tick: u64,
    pub world: ClientWorld,
    pub health: f32,
    pub food: i32,
    pub dead_since: Option<u64>,
    pub inv: Vec<Item>,
    pub inv_state: i32,
    pub held: u8,
    pub carried: Item,
    pub menu: Option<Menu>,
    pub menu_opened_at: Option<u64>,
    pub entities: HashMap<i32, Ent>,
    pub spawn: Option<(i32, i32, i32)>,
    pub dimension: String,
    seq: i32,
    pub dig: Option<Dig>,
    pub dig_delay: u8,
    places: Vec<PendingPlace>,
    toggles: Vec<PendingToggle>,
    pub using_since: Option<u64>,
    expected_tp: u32,
    expected_tp_until: u64,
    last_sent_pos: [f64; 3],
    last_sent_rot: (f32, f32),
    last_sent_ground: (bool, bool),
    reminder: u32,
    /// A position packet was sent since the last client_tick_end (vanilla allows one per tick).
    pos_sent_this_tick: bool,
    input_flags: u8,
    sprint_sent: bool,
    pub sprinting: bool,
    pending_cmds: VecDeque<(String, u64)>,
    pending_chat: VecDeque<(String, u64)>,
    pub last_attack: u64,
    pub out: Vec<Vec<u8>>,
    view_center: Option<(i32, i32)>,
    view_radius: Option<i32>,
    need_center: Option<(i32, i32)>,
    need_since: HashMap<(i32, i32), Instant>,
    pub inventory_ready: bool,
    pub quit: bool,
    pub persistence_pending: bool,
    pub rejoin_pos_checked: bool,
    pub last_hurt_tick: u64,
    pub messages: VecDeque<String>,
    pub time_of_day: i64,
}

pub const HOSTILE: &[&str] = &[
    "minecraft:zombie",
    "minecraft:husk",
    "minecraft:drowned",
    "minecraft:skeleton",
    "minecraft:stray",
    "minecraft:bogged",
    "minecraft:creeper",
    "minecraft:spider",
    "minecraft:cave_spider",
    "minecraft:witch",
    "minecraft:zombie_villager",
    "minecraft:slime",
    "minecraft:phantom",
    "minecraft:pillager",
    "minecraft:silverfish",
];

impl Bot {
    fn new(cfg: PCfg, stats: Arc<Mutex<PStats>>) -> Bot {
        let rng = Rng::new(cfg.seed, &cfg.name);
        Bot {
            cfg,
            rng,
            stats,
            mem: Memory::default(),
            tick: 0,
            eid: 0,
            body: Body::new([0.0; 3]),
            spawned: false,
            loaded_sent: false,
            spawn_tick: 0,
            world: ClientWorld::new(),
            health: 20.0,
            food: 20,
            dead_since: None,
            inv: vec![Item::default(); 46],
            inv_state: 0,
            held: 0,
            carried: Item::default(),
            menu: None,
            menu_opened_at: None,
            entities: HashMap::new(),
            spawn: None,
            dimension: "minecraft:overworld".into(),
            seq: 0,
            dig: None,
            dig_delay: 0,
            places: Vec::new(),
            toggles: Vec::new(),
            using_since: None,
            expected_tp: 0,
            expected_tp_until: 0,
            last_sent_pos: [f64::NAN; 3],
            last_sent_rot: (f32::NAN, f32::NAN),
            last_sent_ground: (false, false),
            reminder: 0,
            pos_sent_this_tick: false,
            input_flags: 0,
            sprint_sent: false,
            sprinting: false,
            pending_cmds: VecDeque::new(),
            pending_chat: VecDeque::new(),
            last_attack: 0,
            out: Vec::new(),
            view_center: None,
            view_radius: None,
            need_center: None,
            need_since: HashMap::new(),
            inventory_ready: false,
            quit: false,
            persistence_pending: false,
            rejoin_pos_checked: false,
            last_hurt_tick: 0,
            messages: VecDeque::new(),
            time_of_day: 0,
        }
    }

    fn reset_session(&mut self) {
        self.tick = 0;
        self.spawned = false;
        self.loaded_sent = false;
        self.world.clear();
        self.health = 20.0;
        self.food = 20;
        self.dead_since = None;
        self.inv = vec![Item::default(); 46];
        self.inventory_ready = false;
        self.carried = Item::default();
        self.menu = None;
        self.menu_opened_at = None;
        self.entities.clear();
        self.dig = None;
        self.places.clear();
        self.toggles.clear();
        self.using_since = None;
        self.expected_tp = 0;
        self.last_sent_pos = [f64::NAN; 3];
        self.last_sent_rot = (f32::NAN, f32::NAN);
        self.input_flags = 0;
        self.sprint_sent = false;
        self.sprinting = false;
        self.pending_cmds.clear();
        self.pending_chat.clear();
        self.view_center = None;
        self.view_radius = None;
        self.need_center = None;
        self.need_since.clear();
        self.quit = false;
        self.rejoin_pos_checked = false;
        self.messages.clear();
    }

    pub fn st(&self) -> std::sync::MutexGuard<'_, PStats> {
        self.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send<P: Packet>(&mut self, p: &P) {
        self.out.push(encode_packet(p));
    }

    fn next_seq(&mut self) -> i32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    // ---------------------------------------------------------------- queries

    pub fn pos(&self) -> [f64; 3] {
        self.body.pos
    }
    pub fn eye(&self) -> [f64; 3] {
        [self.body.pos[0], self.body.pos[1] + physics::EYE, self.body.pos[2]]
    }
    pub fn feet(&self) -> (i32, i32, i32) {
        self.body.block_pos()
    }
    pub fn alive(&self) -> bool {
        self.dead_since.is_none() && self.health > 0.0
    }
    pub fn hotbar(&self, i: u8) -> Item {
        self.inv[36 + i as usize]
    }
    pub fn held_item(&self) -> Item {
        self.hotbar(self.held)
    }
    pub fn count_item(&self, id: i32) -> i32 {
        self.inv[9..45].iter().filter(|i| i.id == id && !i.is_empty()).map(|i| i.count).sum()
    }
    /// First inventory-menu slot (9..45) holding `id`.
    pub fn find_slot(&self, id: i32) -> Option<usize> {
        (36..45).chain(9..36).find(|&s| self.inv[s].id == id && !self.inv[s].is_empty())
    }
    pub fn empty_slot(&self) -> Option<usize> {
        (9..36).chain(36..45).find(|&s| self.inv[s].is_empty())
    }
    pub fn exact(&self, p: (i32, i32, i32)) -> Option<BlockState> {
        self.world.exact(p.0, p.1, p.2)
    }
    pub fn nearest_hostile(&self, max: f64) -> Option<(i32, [f64; 3], f64)> {
        let p = self.pos();
        self.entities
            .iter()
            .filter(|(_, e)| HOSTILE.contains(&e.kind))
            .map(|(id, e)| {
                let d = ((e.pos[0] - p[0]).powi(2) + (e.pos[1] - p[1]).powi(2) + (e.pos[2] - p[2]).powi(2)).sqrt();
                (*id, e.pos, d)
            })
            .filter(|x| x.2 <= max)
            .min_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
    }

    // ---------------------------------------------------------------- actions

    pub fn command(&mut self, cmd: &str) {
        let c = cmd.trim_start_matches('/').to_owned();
        self.send(&play::ChatCommand { command: c.clone() });
        self.pending_cmds.push_back((c.clone(), self.tick));
        if self.pending_cmds.len() > 32 {
            self.pending_cmds.pop_front();
        }
        if c.starts_with("tp ") || c.starts_with("teleport ") {
            self.expect_teleport();
        }
        self.st().commands_sent += 1;
    }

    pub fn expect_teleport(&mut self) {
        self.expected_tp += 1;
        self.expected_tp_until = self.tick + 100;
    }

    pub fn chat(&mut self, msg: &str) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let salt = self.rng.next_u64() as i64;
        self.send(&play::Chat {
            message: msg.to_owned(),
            timestamp: now,
            salt,
            signature: None,
            last_seen: play::LastSeenUpdate { offset: 0, acknowledged: 0, checksum: 0 },
        });
        self.pending_chat.push_back((msg.to_owned(), self.tick));
        if self.pending_chat.len() > 16 {
            self.pending_chat.pop_front();
        }
        self.st().chat_sent += 1;
    }

    pub fn select_hotbar(&mut self, i: u8) {
        if i != self.held && i < 9 {
            self.held = i;
            self.send(&play::SetCarriedItem { slot: i as i16 });
        }
    }

    pub fn look_at(&mut self, t: [f64; 3]) {
        let e = self.eye();
        self.body.yaw = physics::yaw_to(e, t);
        self.body.pitch = physics::pitch_to(e, t).clamp(-90.0, 90.0);
    }

    /// vanilla Player.getDestroySpeed / BlockBehaviour.getDestroyProgress for the held item.
    pub fn destroy_progress(&self, s: BlockState) -> f32 {
        let hardness = s.hardness();
        if hardness < 0.0 {
            return 0.0;
        }
        if hardness == 0.0 {
            return 1.0;
        }
        let item = self.held_item();
        let (mut speed, correct) = crate::persona::tool_speed(&self.world, item, s);
        let needs_tool = s.physical().correct_tool;
        let harvest = !needs_tool || correct;
        if self.body.in_water {
            speed *= 0.2;
        }
        if !self.body.on_ground {
            speed /= 5.0;
        }
        speed / hardness / if harvest { 30.0 } else { 100.0 }
    }

    pub fn face_toward(&self, p: (i32, i32, i32)) -> Direction {
        let e = self.eye();
        let c = [p.0 as f64 + 0.5, p.1 as f64 + 0.5, p.2 as f64 + 0.5];
        let d = [e[0] - c[0], e[1] - c[1], e[2] - c[2]];
        let (ax, ay, az) = (d[0].abs(), d[1].abs(), d[2].abs());
        if ay >= ax && ay >= az {
            if d[1] > 0.0 { Direction::Up } else { Direction::Down }
        } else if ax >= az {
            if d[0] > 0.0 { Direction::East } else { Direction::West }
        } else if d[2] > 0.0 {
            Direction::South
        } else {
            Direction::North
        }
    }

    /// Start digging `p` (survival timing; continues in `tick_dig`).
    pub fn start_dig(&mut self, p: (i32, i32, i32)) -> bool {
        if self.dig.is_some() || self.dig_delay > 0 {
            return false;
        }
        let Some(s) = self.exact(p) else { return false };
        if s.is_air() || s.hardness() < 0.0 {
            return false;
        }
        let face = self.face_toward(p);
        self.look_at([p.0 as f64 + 0.5, p.1 as f64 + 0.5, p.2 as f64 + 0.5]);
        let seq = self.next_seq();
        self.send(&play::PlayerAction { action: player_action::START_DESTROY_BLOCK, pos: bp(p), direction: face as u8, sequence: seq });
        self.send(&play::Punch {});
        self.st().digs_started += 1;
        let prog = self.destroy_progress(s);
        if prog >= 1.0 {
            // instant break (client destroys on START)
            self.dig = Some(Dig { pos: p, face, progress: 1.0, seq, stopped_at: Some(self.tick), started_at: self.tick });
            self.st().digs_finished += 1;
        } else {
            self.dig = Some(Dig { pos: p, face, progress: 0.0, seq, stopped_at: None, started_at: self.tick });
        }
        true
    }

    pub fn abort_dig(&mut self) {
        if let Some(d) = self.dig.take()
            && d.stopped_at.is_none()
        {
            let seq = self.next_seq();
            self.send(&play::PlayerAction {
                action: player_action::ABORT_DESTROY_BLOCK,
                pos: bp(d.pos),
                direction: d.face as u8,
                sequence: seq,
            });
        }
    }

    /// Advance digging; resolves finished digs (confirmed / rejected).
    fn tick_dig(&mut self) {
        if self.dig_delay > 0 {
            self.dig_delay -= 1;
        }
        let Some(mut d) = self.dig.clone() else { return };
        let state = self.exact(d.pos);
        if d.stopped_at.is_none() {
            let Some(s) = state else {
                self.dig = None;
                return;
            };
            if s.is_air() {
                // removed by someone else / physics
                self.dig = None;
                return;
            }
            d.progress += self.destroy_progress(s);
            if self.tick.is_multiple_of(4) {
                self.send(&play::Punch {});
            }
            if d.progress >= 1.0 {
                let seq = self.next_seq();
                self.send(&play::PlayerAction {
                    action: player_action::STOP_DESTROY_BLOCK,
                    pos: bp(d.pos),
                    direction: d.face as u8,
                    sequence: seq,
                });
                d.seq = seq;
                d.stopped_at = Some(self.tick);
                self.dig_delay = 5;
                self.st().digs_finished += 1;
            } else if self.tick - d.started_at > 20 * 30 {
                self.abort_dig();
                self.st().digs_rejected.add("dig took longer than 30 s (bot gave up)");
                return;
            }
            self.dig = Some(d);
        } else if let Some(at) = d.stopped_at {
            let gone = state.is_some_and(|s| s.is_air() || s.collision_shapes().is_empty() && !s.has_fluid() && s.hardness() == 0.0);
            if gone || state.is_some_and(|s| s.has_fluid()) {
                self.st().digs_confirmed += 1;
                self.dig = None;
                if gone {
                    let above = self.exact((d.pos.0, d.pos.1 + 1, d.pos.2));
                    let falling = above.is_some_and(persona::is_falling_block);
                    if !falling && !self.near_fluid(d.pos) {
                        self.mem.ledger.insert(d.pos, state.map(|s| s.0).unwrap_or(0));
                    }
                }
            } else if self.tick - at > 40 {
                let name = state.map(|s| s.block().name()).unwrap_or("?");
                self.st().digs_rejected.add(format!("{name} still present 2 s after STOP_DESTROY_BLOCK"));
                self.dig = None;
            }
        }
    }

    pub fn near_fluid(&self, p: (i32, i32, i32)) -> bool {
        [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1), (0, 0, 0)]
            .iter()
            .any(|d| self.exact((p.0 + d.0, p.1 + d.1, p.2 + d.2)).is_some_and(|s| s.has_fluid()))
    }

    /// Place the held block against `against` on `face` (target cell = against + face).
    pub fn place(&mut self, against: (i32, i32, i32), face: Direction, expect: BlockState) {
        let target = offset(against, face);
        let replaceable_click = face == Direction::Up && self.exact(against).is_some_and(|s| s.is_replaceable() && !s.is_air());
        let (hit_pos, cell) = if replaceable_click { (against, against) } else { (against, target) };
        let cursor = match face {
            Direction::Up => (0.5, 1.0, 0.5),
            Direction::Down => (0.5, 0.0, 0.5),
            Direction::North => (0.5, 0.5, 0.0),
            Direction::South => (0.5, 0.5, 1.0),
            Direction::West => (0.0, 0.5, 0.5),
            Direction::East => (1.0, 0.5, 0.5),
        };
        self.look_at([hit_pos.0 as f64 + cursor.0 as f64, hit_pos.1 as f64 + cursor.1 as f64, hit_pos.2 as f64 + cursor.2 as f64]);
        let seq = self.next_seq();
        self.send(&play::UseItemOn {
            hand: Hand::Main,
            hit: BlockHit { pos: bp(hit_pos), face, cursor, inside: false, world_border: false },
            sequence: seq,
        });
        self.places.push(PendingPlace { pos: cell, block: expect.block().0, at: self.tick });
        self.st().places += 1;
    }

    /// Right-click a block (lever, button, chest, crafting table ...).
    pub fn use_block(&mut self, p: (i32, i32, i32), face: Direction) {
        self.look_at([p.0 as f64 + 0.5, p.1 as f64 + 0.5, p.2 as f64 + 0.5]);
        let seq = self.next_seq();
        self.send(&play::UseItemOn {
            hand: Hand::Main,
            hit: BlockHit { pos: bp(p), face, cursor: (0.5, 0.5, 0.5), inside: false, world_border: false },
            sequence: seq,
        });
    }

    pub fn toggle(&mut self, p: (i32, i32, i32)) {
        let before = self.exact(p).map(|s| s.0).unwrap_or(0);
        self.use_block(p, Direction::Up);
        self.toggles.push(PendingToggle { pos: p, before, at: self.tick });
        self.st().toggles += 1;
    }

    pub fn open_container(&mut self, p: (i32, i32, i32)) {
        self.close_menu();
        self.use_block(p, Direction::Up);
        self.menu_opened_at = Some(self.tick);
        self.st().container_open_requests += 1;
    }

    pub fn close_menu(&mut self) {
        if let Some(m) = self.menu.take() {
            self.send(&play::ContainerClose { container_id: m.id });
        }
    }

    /// Start eating/using the held item (32 ticks for food).
    pub fn use_item(&mut self) {
        let seq = self.next_seq();
        self.send(&play::UseItem { hand: Hand::Main, sequence: seq, y_rot: self.body.yaw, x_rot: self.body.pitch });
        self.using_since = Some(self.tick);
    }

    pub fn attack(&mut self, id: i32) {
        if let Some(e) = self.entities.get(&id) {
            let t = [e.pos[0], e.pos[1] + 1.0, e.pos[2]];
            self.look_at(t);
        }
        self.send(&play::Attack { entity_id: id });
        self.send(&play::Punch {});
        self.last_attack = self.tick;
        self.st().attacks += 1;
    }

    /// Menu slot index of an inventory-menu slot (9..45) in the open menu.
    pub fn menu_slot_of_inv(&self, inv_slot: usize) -> Option<usize> {
        let m = self.menu.as_ref()?;
        let n = m.slots.len().checked_sub(36)?;
        match inv_slot {
            9..=35 => Some(n + inv_slot - 9),
            36..=44 => Some(n + 27 + inv_slot - 36),
            _ => None,
        }
    }

    /// PICKUP click (button 0 = left, 1 = right) on a slot of the open menu (or the inventory
    /// menu when none is open), predicting the result like the vanilla client.
    pub fn click(&mut self, slot: usize, button: i8) {
        let (cid, state, mut slots) = match &self.menu {
            Some(m) => (m.id, m.state_id, m.slots.clone()),
            None => (0, self.inv_state, self.inv.clone()),
        };
        let Some(cur) = slots.get(slot).copied() else { return };
        let mut carried = self.carried;
        let is_result = (cid == 0 && slot == 0)
            || self
                .menu
                .as_ref()
                .is_some_and(|m| (m.kind.ends_with("crafting") && slot == 0) || (m.kind.ends_with("furnace") && slot == 2));
        let max = |it: &Item| mc_data::properties::Item::from_id(it.id as u32).map(|i| i.max_stack_size() as i32).unwrap_or(64);
        if is_result {
            if !cur.is_empty() && (carried.is_empty() || (carried.id == cur.id && carried.count + cur.count <= max(&cur))) {
                if carried.is_empty() {
                    carried = cur;
                } else {
                    carried.count += cur.count;
                }
                slots[slot] = Item::default();
            }
        } else if carried.is_empty() {
            if !cur.is_empty() {
                if button == 0 {
                    carried = cur;
                    slots[slot] = Item::default();
                } else {
                    let take = (cur.count + 1) / 2;
                    carried = Item { count: take, ..cur };
                    slots[slot].count -= take;
                    if slots[slot].count <= 0 {
                        slots[slot] = Item::default();
                    }
                }
            }
        } else if cur.is_empty() {
            let n = if button == 0 { carried.count } else { 1 };
            slots[slot] = Item { count: n, ..carried };
            carried.count -= n;
            if carried.count <= 0 {
                carried = Item::default();
            }
        } else if cur.id == carried.id && !cur.extra && !carried.extra {
            let room = max(&cur) - cur.count;
            let n = if button == 0 { carried.count.min(room) } else { 1.min(room) };
            slots[slot].count += n;
            carried.count -= n;
            if carried.count <= 0 {
                carried = Item::default();
            }
        } else if button == 0 {
            slots[slot] = carried;
            carried = cur;
        }
        let mut changed = Vec::new();
        let old = match &self.menu {
            Some(m) => &m.slots,
            None => &self.inv,
        };
        for (i, (a, b)) in old.iter().zip(&slots).enumerate() {
            if a != b {
                changed.push((i as i16, b.hashed()));
            }
        }
        if is_result && changed.iter().any(|c| c.0 == slot as i16) {
            // crafting consumes ingredients: predict one of each grid slot
            let grid: Vec<usize> = if cid == 0 {
                (1..5).collect()
            } else if self.menu.as_ref().is_some_and(|m| m.kind.ends_with("crafting")) {
                (1..10).collect()
            } else {
                vec![]
            };
            for g in grid {
                if !slots[g].is_empty() {
                    slots[g].count -= 1;
                    if slots[g].count <= 0 {
                        slots[g] = Item::default();
                    }
                    changed.push((g as i16, slots[g].hashed()));
                }
            }
        }
        self.send(&play::ContainerClick {
            container_id: cid,
            state_id: state,
            slot: slot as i16,
            button,
            input: 0,
            changed,
            carried: carried.hashed(),
        });
        self.carried = carried;
        match &mut self.menu {
            Some(m) => m.slots = slots,
            None => self.inv = slots,
        }
        self.sync_inv_from_menu();
        self.st().clicks += 1;
    }

    fn sync_inv_from_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        let Some(n) = m.slots.len().checked_sub(36) else { return };
        for k in 0..27 {
            self.inv[9 + k] = m.slots[n + k];
        }
        for k in 0..9 {
            self.inv[36 + k] = m.slots[n + 27 + k];
        }
    }

    pub fn respawn(&mut self) {
        self.send(&play::ClientCommand { action: 0 });
    }

    // ---------------------------------------------------------------- packet handling

    fn on_packet(&mut self, id: i32, body: &[u8]) -> Result<Option<String>> {
        match id {
            cb::KEEP_ALIVE => {
                let k: play::KeepAlive = decode_body(body)?;
                self.send(&play::KeepAlivePlay { id: k.id });
            }
            cb::PING => {
                let p: play::PingPlay = decode_body(body)?;
                self.send(&play::PongPlay { id: p.id });
            }
            cb::LOGIN => {
                let l: play::Login = decode_body(body)?;
                self.eid = l.player_id;
                self.dimension = l.spawn.dimension.clone();
                self.world.set_dimension(&l.spawn.dimension);
                self.view_radius = Some((self.cfg.view as i32).clamp(2, l.chunk_radius.max(2)));
            }
            cb::RESPAWN => {
                let r: play::Respawn = decode_body(body)?;
                if r.spawn.dimension != self.dimension {
                    self.world.set_dimension(&r.spawn.dimension);
                    self.dimension = r.spawn.dimension.clone();
                }
                self.entities.clear();
                self.dead_since = None;
                self.health = 20.0;
                self.expect_teleport();
                // vanilla client: a new loading screen, then `player_loaded` again
                self.loaded_sent = false;
                self.spawn_tick = self.tick;
                self.st().respawns += 1;
            }
            cb::SET_CHUNK_CACHE_RADIUS => {
                let r: play::SetChunkCacheRadius = decode_body(body)?;
                self.view_radius = Some((self.cfg.view as i32).clamp(2, r.radius.max(2)));
                self.retarget_view();
            }
            cb::SET_CHUNK_CACHE_CENTER => {
                let c: play::SetChunkCacheCenter = decode_body(body)?;
                self.view_center = Some((c.x, c.z));
                self.retarget_view();
            }
            cb::SET_DEFAULT_SPAWN_POSITION => {
                let s: play::SetDefaultSpawnPosition = decode_body(body)?;
                let sp = (s.pos.pos.x, s.pos.pos.y, s.pos.pos.z);
                self.spawn = Some(sp);
                // keep full block data around our site from the first chunk on (the spawn
                // position arrives before any chunk; a fast server must not lose site data)
                if let Some((nx, nz)) = persona::nominal_site_of(self.cfg.kind, self.cfg.index, sp) {
                    let a = (nx >> 4, nz >> 4);
                    if !self.world.anchors.contains(&a) {
                        self.world.anchors.push(a);
                    }
                }
            }
            cb::SET_TIME => {
                let t: play::SetTime = decode_body(body)?;
                // overworld clock is the first clock entry in 26.3
                if let Some(c) = t.clocks.first() {
                    self.time_of_day = c.state.total_ticks;
                }
            }
            cb::PLAYER_POSITION => {
                let t: play::PlayerPosition = decode_body(body)?;
                let rel = t.relatives;
                let o = self.body.pos;
                let p = &t.change.pos;
                let nx = if rel & 1 != 0 { o[0] + p.x } else { p.x };
                let ny = if rel & 2 != 0 { o[1] + p.y } else { p.y };
                let nz = if rel & 4 != 0 { o[2] + p.z } else { p.z };
                let yaw = if rel & 8 != 0 { self.body.yaw + t.change.y_rot } else { t.change.y_rot };
                let pitch = if rel & 16 != 0 { self.body.pitch + t.change.x_rot } else { t.change.x_rot };
                let was = self.body.pos;
                self.body.pos = [nx, ny, nz];
                self.body.vel = [0.0; 3];
                self.body.yaw = yaw;
                self.body.pitch = pitch;
                self.send(&play::AcceptTeleportation { id: t.teleport_id, x: nx, y: ny, z: nz, y_rot: yaw, x_rot: pitch });
                if !self.pos_sent_this_tick {
                    self.send(&play::MovePlayerPosRot { x: nx, y: ny, z: nz, y_rot: yaw, x_rot: pitch, flags: 0 });
                    self.pos_sent_this_tick = true;
                }
                self.last_sent_pos = [nx, ny, nz];
                self.last_sent_rot = (yaw, pitch);
                if !self.spawned {
                    self.spawned = true;
                    self.spawn_tick = self.tick;
                    let a = ((nx.floor() as i32) >> 4, (nz.floor() as i32) >> 4);
                    if !self.world.anchors.contains(&a) {
                        self.world.anchors.push(a);
                    }
                    if !self.rejoin_pos_checked {
                        self.rejoin_pos_checked = true;
                        if self.mem.check_on_rejoin
                            && let Some(lp) = self.mem.last_pos
                        {
                            let d = ((lp[0] - nx).powi(2) + (lp[1] - ny).powi(2) + (lp[2] - nz).powi(2)).sqrt();
                            if d > 1.5 {
                                let kill = self.mem.kill_recovery;
                                self.st().persistence_position_mismatches.add(format!(
                                    "rejoined {d:.1} blocks from the last position ({:.1},{:.1},{:.1}) → ({nx:.1},{ny:.1},{nz:.1}){}",
                                    lp[0],
                                    lp[1],
                                    lp[2],
                                    if kill { " [after kill -9]" } else { "" }
                                ));
                            }
                        }
                    }
                } else if self.expected_tp > 0 && self.tick <= self.expected_tp_until {
                    self.expected_tp -= 1;
                    self.st().expected_teleports += 1;
                } else if self.tick.saturating_sub(self.spawn_tick) < 60 {
                    self.st().login_corrections += 1;
                } else {
                    let d = ((was[0] - nx).powi(2) + (was[1] - ny).powi(2) + (was[2] - nz).powi(2)).sqrt();
                    let mut st = self.st();
                    st.corrections += 1;
                    let msg = format!("t={}s moved back {d:.2} blocks to ({nx:.2},{ny:.2},{nz:.2})", self.tick / 20);
                    push_capped(&mut st.correction_examples, msg);
                }
            }
            cb::LEVEL_CHUNK_WITH_LIGHT => {
                if body.len() < 8 {
                    bail!("short chunk packet");
                }
                let x = i32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let z = i32::from_be_bytes([body[4], body[5], body[6], body[7]]);
                let needs_world = persona::needs_world(self.cfg.kind);
                if needs_world || self.anchor_near(x, z) {
                    match decode_body::<play::LevelChunkWithLight>(body) {
                        Ok(c) => {
                            let before = self.world.decode_errors;
                            self.world.load_chunk(x, z, &c.data);
                            if self.world.decode_errors > before {
                                self.st().chunk_decode_errors += 1;
                            }
                        }
                        Err(_) => self.st().chunk_decode_errors += 1,
                    }
                }
                let lat = self.need_since.remove(&(x, z)).map(|t| t.elapsed().as_secs_f64() * 1000.0);
                let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                st.chunks += 1;
                if let Some(l) = lat {
                    st.sample_latency(l, &mut self.rng);
                }
            }
            cb::FORGET_LEVEL_CHUNK => {
                let f: play::ForgetLevelChunk = decode_body(body)?;
                self.world.unload_chunk(f.pos as i32, (f.pos >> 32) as i32);
            }
            cb::CHUNK_BATCH_FINISHED => {
                self.send(&play::ChunkBatchReceived { desired_chunks_per_tick: 64.0 });
            }
            cb::BLOCK_UPDATE => {
                let u: play::BlockUpdate = decode_body(body)?;
                self.world.set_block(u.pos.x, u.pos.y, u.pos.z, u.state.clamp(0, u16::MAX as i32) as u16);
                self.on_block_changed((u.pos.x, u.pos.y, u.pos.z), u.state as u16);
            }
            cb::SECTION_BLOCKS_UPDATE => {
                let u: play::SectionBlocksUpdate = decode_body(body)?;
                let sx = (u.section_pos >> 42) as i32;
                let sy = ((u.section_pos << 44) >> 44) as i32;
                let sz = ((u.section_pos << 22) >> 42) as i32;
                for (p, s) in u.changes {
                    let (x, y, z) = (sx * 16 + (p >> 8 & 15) as i32, sy * 16 + (p & 15) as i32, sz * 16 + (p >> 4 & 15) as i32);
                    self.world.set_block(x, y, z, s.clamp(0, u16::MAX as i32) as u16);
                    self.on_block_changed((x, y, z), s as u16);
                }
            }
            cb::BLOCK_CHANGED_ACK => {}
            cb::SET_HEALTH => {
                let h: play::SetHealth = decode_body(body)?;
                if h.health < self.health {
                    self.st().damage_taken += (self.health - h.health) as f64;
                    self.last_hurt_tick = self.tick;
                }
                self.health = h.health;
                self.food = h.food;
                if h.health <= 0.0 && self.dead_since.is_none() {
                    self.dead_since = Some(self.tick);
                    self.st().deaths += 1;
                    self.dig = None;
                    self.using_since = None;
                    self.menu = None;
                }
            }
            id if id == mc_data::packets::play::clientbound::PLAYER_COMBAT_KILL => {
                let mut r = Reader::new(body);
                let _pid = r.varint()?;
                let msg =
                    <mc_protocol::Component as mc_protocol::Decode>::decode(&mut r).map(|c| c.to_plain()).unwrap_or_else(|_| "?".into());
                self.st().death_messages.add(msg);
            }
            cb::CONTAINER_SET_CONTENT => {
                let mut r = Reader::new(body);
                let cid = r.varint()?;
                let state = r.varint()?;
                let n = r.varint()?;
                if !(0..=256).contains(&n) {
                    bail!("bad slot count {n}");
                }
                let mut items = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    match read_item(&mut r) {
                        Ok(it) => items.push(it),
                        Err(e) => {
                            self.st().item_decode_errors.add(format!("{e:#}"));
                            return Ok(None);
                        }
                    }
                }
                let carried = read_item(&mut r).unwrap_or_default();
                self.carried = carried;
                if cid == 0 {
                    if items.len() == 46 {
                        if self.inventory_ready {
                            self.st().inventory_resyncs += 1;
                        }
                        self.inv = items;
                        self.inv_state = state;
                        if !self.inventory_ready {
                            self.inventory_ready = true;
                            self.on_initial_inventory();
                        }
                    }
                } else if let Some(m) = &mut self.menu
                    && m.id == cid
                {
                    let resync = !m.slots.is_empty();
                    m.slots = items;
                    m.state_id = state;
                    if resync {
                        self.st().inventory_resyncs += 1;
                    }
                    self.sync_inv_from_menu();
                }
            }
            cb::CONTAINER_SET_SLOT => {
                let mut r = Reader::new(body);
                let cid = r.varint()?;
                let state = r.varint()?;
                let slot = r.i16()?;
                let it = match read_item(&mut r) {
                    Ok(it) => it,
                    Err(e) => {
                        self.st().item_decode_errors.add(format!("{e:#}"));
                        return Ok(None);
                    }
                };
                if cid == 0 {
                    if let Some(s) = self.inv.get_mut(slot as usize) {
                        *s = it;
                    }
                    self.inv_state = state;
                } else if cid == -1 && slot == -1 {
                    self.carried = it;
                } else if let Some(m) = &mut self.menu
                    && m.id == cid
                {
                    if let Some(s) = m.slots.get_mut(slot as usize) {
                        *s = it;
                    }
                    m.state_id = state;
                    self.sync_inv_from_menu();
                }
            }
            cb::SET_PLAYER_INVENTORY => {
                let mut r = Reader::new(body);
                let slot = r.varint()?;
                if let Ok(it) = read_item(&mut r) {
                    // Inventory numbering: 0..9 hotbar, 9..36 main
                    let idx = match slot {
                        0..=8 => Some(36 + slot as usize),
                        9..=35 => Some(slot as usize),
                        _ => None,
                    };
                    if let Some(i) = idx {
                        self.inv[i] = it;
                    }
                }
            }
            cb::SET_CURSOR_ITEM => {
                let mut r = Reader::new(body);
                if let Ok(it) = read_item(&mut r) {
                    self.carried = it;
                }
            }
            cb::SET_HELD_SLOT => {
                let h: play::SetHeldSlot = decode_body(body)?;
                if (0..9).contains(&h.slot) {
                    self.held = h.slot as u8;
                }
            }
            cb::OPEN_SCREEN => {
                let o: play::OpenScreen = decode_body(body)?;
                let kind = mc_data::registries::MENU.name_of(o.menu as u32).unwrap_or("?").to_owned();
                self.menu = Some(Menu { id: o.container_id, kind, slots: Vec::new(), state_id: 0, data: HashMap::new() });
                self.menu_opened_at = None;
                self.st().container_opens += 1;
            }
            cb::CONTAINER_CLOSE => {
                self.menu = None;
            }
            cb::CONTAINER_SET_DATA => {
                let d: play::ContainerSetData = decode_body(body)?;
                if let Some(m) = &mut self.menu
                    && m.id == d.container_id
                {
                    m.data.insert(d.id, d.value);
                }
            }
            cb::ADD_ENTITY => {
                let a: play::AddEntity = decode_body(body)?;
                let kind = mc_data::registries::ENTITY_TYPE.name_of(a.entity_type as u32).unwrap_or("?");
                if HOSTILE.contains(&kind) {
                    self.st().bump("hostiles_seen", 1);
                }
                if self.entities.len() < 4096 {
                    self.entities.insert(a.id, Ent { kind, pos: [a.x, a.y, a.z] });
                }
            }
            cb::MOVE_ENTITY_POS | cb::MOVE_ENTITY_POS_ROT => {
                let (eid, d) = if id == cb::MOVE_ENTITY_POS {
                    let m: play::MoveEntityPos = decode_body(body)?;
                    (m.id, m.delta.total())
                } else {
                    let m: play::MoveEntityPosRot = decode_body(body)?;
                    (m.id, m.delta.total())
                };
                if let Some(e) = self.entities.get_mut(&eid) {
                    e.pos[0] += d.0 as f64 / 4096.0;
                    e.pos[1] += d.1 as f64 / 4096.0;
                    e.pos[2] += d.2 as f64 / 4096.0;
                }
            }
            cb::TELEPORT_ENTITY => {
                let t: play::TeleportEntity = decode_body(body)?;
                if let Some(e) = self.entities.get_mut(&t.id) {
                    let p = t.change.pos;
                    e.pos = [
                        if t.relatives & 1 != 0 { e.pos[0] + p.x } else { p.x },
                        if t.relatives & 2 != 0 { e.pos[1] + p.y } else { p.y },
                        if t.relatives & 4 != 0 { e.pos[2] + p.z } else { p.z },
                    ];
                }
            }
            cb::ENTITY_POSITION_SYNC => {
                let s: play::EntityPositionSync = decode_body(body)?;
                if let Some(e) = self.entities.get_mut(&s.id) {
                    let p = s.path.end();
                    e.pos = [p.x, p.y, p.z];
                }
            }
            cb::REMOVE_ENTITIES => {
                let r: play::RemoveEntities = decode_body(body)?;
                for i in r.ids {
                    self.entities.remove(&i);
                }
            }
            cb::TAKE_ITEM_ENTITY => {
                let t: play::TakeItemEntity = decode_body(body)?;
                if t.player_id == self.eid {
                    self.st().items_picked += t.amount.max(0) as u64;
                }
            }
            id if id == cb::DAMAGE_EVENT => {
                let mut r = Reader::new(body);
                let target = r.varint()?;
                if target != self.eid && self.entities.contains_key(&target) && self.tick.saturating_sub(self.last_attack) < 5 {
                    self.st().hits_landed += 1;
                }
            }
            cb::SYSTEM_CHAT => {
                let s: play::SystemChat = decode_body(body)?;
                if !s.overlay {
                    self.on_text(s.content.to_plain(), true);
                }
            }
            cb::DISGUISED_CHAT => {
                let s: play::DisguisedChat = decode_body(body)?;
                self.on_text(s.message.to_plain(), false);
            }
            cb::PLAYER_CHAT => {
                if let Ok(s) = decode_body::<play::PlayerChat>(body) {
                    self.on_text(s.content.clone(), false);
                }
            }
            cb::DISCONNECT => {
                let d: play::Disconnect = decode_body(body)?;
                return Ok(Some(d.reason.to_plain()));
            }
            cb::START_CONFIGURATION => {
                // vanilla client acknowledges and re-runs configuration; the bot treats it as an error
                return Err(anyhow!("server requested reconfiguration"));
            }
            _ => {}
        }
        Ok(None)
    }

    fn anchor_near(&self, cx: i32, cz: i32) -> bool {
        self.world.anchors.iter().any(|&(ax, az)| (cx - ax).abs() <= 1 && (cz - az).abs() <= 1)
    }

    fn retarget_view(&mut self) {
        let (Some((cx, cz)), Some(r)) = (self.view_center, self.view_radius) else { return };
        self.st().view = Some((cx, cz, r));
    }

    /// Chunk delivery latency is measured from the client's side: when the bot itself enters a
    /// new chunk, every chunk of the new tracked view it does not hold yet is "needed" from now
    /// on (independent of when or whether the server announces its new view centre).
    fn track_need(&mut self) {
        let Some(r) = self.view_radius else { return };
        if !persona::needs_world(self.cfg.kind) {
            return;
        }
        let c = ((self.body.pos[0].floor() as i32) >> 4, (self.body.pos[2].floor() as i32) >> 4);
        if self.need_center == Some(c) {
            return;
        }
        self.need_center = Some(c);
        let (cx, cz) = c;
        self.need_since.retain(|&(x, z), _| in_view(cx, cz, r, x, z, true));
        let now = Instant::now();
        for x in cx - r - 2..=cx + r + 2 {
            for z in cz - r - 2..=cz + r + 2 {
                if in_view(cx, cz, r, x, z, true) && !self.world.loaded(x, z) {
                    self.need_since.entry((x, z)).or_insert(now);
                }
            }
        }
    }

    fn on_block_changed(&mut self, p: (i32, i32, i32), state: u16) {
        let s = BlockState(state);
        if let Some(i) = self.places.iter().position(|pp| pp.pos == p && s.block().0 == pp.block) {
            self.places.remove(i);
            self.st().places_confirmed += 1;
            self.mem.ledger.insert(p, state);
        }
        if let Some(i) = self.toggles.iter().position(|t| t.pos == p && t.before != state) {
            self.toggles.remove(i);
            self.st().toggles_confirmed += 1;
        }
        if self.mem.ledger.contains_key(&p) && !self.persistence_pending {
            // our own later changes keep the ledger current
            self.mem.ledger.insert(p, state);
        }
    }

    fn on_text(&mut self, text: String, system: bool) {
        if self.messages.len() > 50 {
            self.messages.pop_front();
        }
        self.messages.push_back(text.clone());
        if let Some(i) = self.pending_chat.iter().position(|(m, _)| text.contains(m.as_str())) {
            self.pending_chat.remove(i);
            self.st().chat_echoed += 1;
            return;
        }
        if system && let Some((cmd, _)) = self.pending_cmds.pop_front() {
            let lower = text.to_lowercase();
            let err = [
                "command.unknown",
                "unknown or incomplete command",
                "incorrect argument",
                "argument.",
                "permissions.requires",
                "not implemented",
                "unimplemented",
                "unknown command",
                "invalid",
                "expected",
                "no entity was found",
                "no player was found",
                "commands.generic",
                "is not a valid",
                "can't",
                "cannot",
                "failed",
            ]
            .iter()
            .any(|k| lower.contains(k));
            let mut st = self.st();
            st.command_replies += 1;
            if err {
                let head: String = cmd.split_whitespace().next().unwrap_or("").into();
                st.command_errors.add(format!("/{head}: {}", text.chars().take(160).collect::<String>()));
            }
        }
    }

    fn on_initial_inventory(&mut self) {
        if self.mem.check_on_rejoin
            && let Some(snap) = self.mem.inv_snapshot.clone()
        {
            let a = summarize(&snap);
            let b = summarize(&self.inv);
            if a != b {
                let kill = self.mem.kill_recovery;
                self.st().persistence_inventory_mismatches.add(format!(
                    "inventory before {:?} after {:?}{}",
                    a,
                    b,
                    if kill { " [after kill -9]" } else { "" }
                ));
            }
            self.persistence_pending = true;
        }
    }

    /// Compare the ledger with the world once the relevant chunks have full data.
    fn check_persistence(&mut self) {
        if !self.persistence_pending || self.tick < 100 {
            return;
        }
        let entries: Vec<((i32, i32, i32), u16)> = self.mem.ledger.iter().map(|(k, v)| (*k, *v)).collect();
        let mut checked = 0u64;
        let mut bad = Vec::new();
        for (p, want) in &entries {
            let Some(have) = self.exact(*p) else { continue };
            checked += 1;
            let w = BlockState(*want);
            let same = have.block() == w.block() || (w.is_air() && have.is_air());
            if !same {
                bad.push(format!("({},{},{}) expected {} found {}", p.0, p.1, p.2, w.block().name(), have.block().name()));
            }
        }
        let kill = self.mem.kill_recovery;
        {
            let mut st = self.st();
            st.persistence_checks += 1;
            st.persistence_blocks_checked += checked;
            for b in &bad {
                st.persistence_block_mismatches.add(format!("{b}{}", if kill { " [after kill -9]" } else { "" }));
            }
        }
        // after the check the ledger follows the world as it is now
        for (p, _) in entries {
            if let Some(h) = self.exact(p) {
                self.mem.ledger.insert(p, h.0);
            }
        }
        self.persistence_pending = false;
        self.mem.check_on_rejoin = false;
        self.mem.kill_recovery = false;
    }

    fn tick_pending(&mut self) {
        let t = self.tick;
        let mut failed = Vec::new();
        self.places.retain(|p| {
            if t - p.at > 40 {
                failed.push(p.clone());
                false
            } else {
                true
            }
        });
        for p in failed {
            let have = self.exact(p.pos).map(|s| s.block().name()).unwrap_or("?");
            let want = mc_data::Block(p.block).name();
            self.st().places_rejected.add(format!("{want} not placed (cell holds {have})"));
        }
        let mut tf = Vec::new();
        self.toggles.retain(|p| {
            if t - p.at > 30 {
                tf.push(p.clone());
                false
            } else {
                true
            }
        });
        for p in tf {
            let have = self.exact(p.pos).map(|s| s.block().name()).unwrap_or("?");
            self.st().toggles_failed.add(format!("{have} did not change state"));
        }
        while let Some((c, at)) = self.pending_cmds.front().cloned() {
            if t - at > 100 {
                self.pending_cmds.pop_front();
                // many successful vanilla commands are silent for the sender only when they fail
                let head: String = c.split_whitespace().next().unwrap_or("").into();
                self.st().command_no_reply.add(format!("/{head}"));
            } else {
                break;
            }
        }
        while let Some((_, at)) = self.pending_chat.front() {
            if t - at > 100 {
                self.pending_chat.pop_front();
            } else {
                break;
            }
        }
        if let Some(at) = self.menu_opened_at
            && t - at > 40
        {
            self.menu_opened_at = None;
            self.st().container_open_failures.add("no open_screen within 2 s");
        }
        if let Some(s) = self.using_since
            && t - s > 40
        {
            self.using_since = None;
        }
    }

    /// One client tick: persona decision, physics, movement packets, tick end.
    fn client_tick(&mut self, persona: &mut Persona) {
        self.client_tick_inner(persona);
        self.pos_sent_this_tick = false;
    }

    fn client_tick_inner(&mut self, persona: &mut Persona) {
        self.tick += 1;
        if !self.spawned {
            return;
        }
        if !self.loaded_sent {
            let (cx, cz) = ((self.body.pos[0].floor() as i32) >> 4, (self.body.pos[2].floor() as i32) >> 4);
            let waited = self.tick.saturating_sub(self.spawn_tick);
            if (self.world.loaded(cx, cz) && waited >= 10) || waited > 60 {
                self.send(&play::PlayerLoaded {});
                self.loaded_sent = true;
            } else {
                self.send(&play::ClientTickEnd {});
                return;
            }
        }
        self.check_persistence();
        self.tick_dig();
        self.tick_pending();
        if let Some(d) = self.dead_since {
            // vanilla death screen: respawn after a second, retry every 5 s if the server ignores it
            let since = self.tick - d;
            if since == 20 || (since > 200 && since.is_multiple_of(100)) {
                self.respawn();
            }
            self.send(&play::ClientTickEnd {});
            return;
        }
        let mut inp = persona.tick(self);
        if self.pos_sent_this_tick {
            // a teleport was answered with a position in this tick: stand still until the next one
            inp = Input::default();
        }
        if self.food <= 6 {
            inp.sprint = false;
        }
        if self.using_since.is_some() {
            inp.sprint = false;
            inp.forward = inp.forward.min(0.2);
        }
        self.body.tick(&self.world, inp);
        self.track_need();
        self.send_input(inp);
        self.send_position();
        self.send(&play::ClientTickEnd {});
    }

    fn send_input(&mut self, inp: Input) {
        let mut f = 0u8;
        if inp.forward > 0.0 {
            f |= 1;
        }
        if inp.forward < 0.0 {
            f |= 2;
        }
        if inp.strafe > 0.0 {
            f |= 4;
        }
        if inp.strafe < 0.0 {
            f |= 8;
        }
        if inp.jump {
            f |= 16;
        }
        if inp.sneak {
            f |= 32;
        }
        if inp.sprint {
            f |= 64;
        }
        if f != self.input_flags {
            self.input_flags = f;
            self.send(&play::PlayerInput { flags: f });
        }
        let sprint = inp.sprint && inp.forward > 0.0;
        self.sprinting = sprint;
        if sprint != self.sprint_sent {
            self.sprint_sent = sprint;
            self.send(&play::PlayerCommand { id: self.eid, action: if sprint { 1 } else { 2 }, data: 0 });
        }
    }

    /// vanilla LocalPlayer.sendPosition.
    fn send_position(&mut self) {
        let p = self.body.pos;
        let lp = self.last_sent_pos;
        self.reminder += 1;
        let d2 = (p[0] - lp[0]).powi(2) + (p[1] - lp[1]).powi(2) + (p[2] - lp[2]).powi(2);
        // NaN (nothing sent yet) counts as moved
        let moved = d2.is_nan() || d2 > 4.0e-8 || self.reminder >= 20;
        let rot = (self.body.yaw, self.body.pitch);
        let rotated = rot != self.last_sent_rot;
        let mut flags = 0u8;
        if self.body.on_ground {
            flags |= 1;
        }
        if self.body.horizontal_collision {
            flags |= 2;
        }
        let ground = (self.body.on_ground, self.body.horizontal_collision);
        let moved = moved && !self.pos_sent_this_tick;
        if moved && rotated {
            self.send(&play::MovePlayerPosRot { x: p[0], y: p[1], z: p[2], y_rot: rot.0, x_rot: rot.1, flags });
        } else if moved {
            self.send(&play::MovePlayerPos { x: p[0], y: p[1], z: p[2], flags });
        } else if rotated {
            self.send(&play::MovePlayerRot { y_rot: rot.0, x_rot: rot.1, flags });
        } else if ground != self.last_sent_ground {
            self.send(&play::MovePlayerStatusOnly { flags });
        }
        if moved {
            self.pos_sent_this_tick = true;
            self.last_sent_pos = p;
            self.reminder = 0;
            self.mem.last_pos = Some(p);
        }
        if rotated {
            self.last_sent_rot = rot;
        }
        self.last_sent_ground = ground;
    }
}

fn summarize(inv: &[Item]) -> Vec<(String, i32)> {
    let mut m: std::collections::BTreeMap<String, i32> = std::collections::BTreeMap::new();
    for it in inv.iter().skip(9).take(36) {
        if !it.is_empty() {
            *m.entry(it.name().to_owned()).or_default() += it.count;
        }
    }
    m.into_iter().collect()
}

pub fn bp(p: (i32, i32, i32)) -> BlockPos {
    BlockPos { x: p.0, y: p.1, z: p.2 }
}

pub fn offset(p: (i32, i32, i32), d: Direction) -> (i32, i32, i32) {
    match d {
        Direction::Down => (p.0, p.1 - 1, p.2),
        Direction::Up => (p.0, p.1 + 1, p.2),
        Direction::North => (p.0, p.1, p.2 - 1),
        Direction::South => (p.0, p.1, p.2 + 1),
        Direction::West => (p.0 - 1, p.1, p.2),
        Direction::East => (p.0 + 1, p.1, p.2),
    }
}

// ------------------------------------------------------------------ connection

struct Conn {
    rd: tokio::net::tcp::OwnedReadHalf,
    wr: tokio::net::tcp::OwnedWriteHalf,
    frames: FrameDecoder,
    rcomp: Option<Compressor>,
    wcomp: Option<Compressor>,
    buf: Vec<u8>,
    out: Vec<u8>,
    stats: Arc<Mutex<PStats>>,
}

impl Conn {
    async fn next(&mut self) -> Result<(i32, Vec<u8>)> {
        loop {
            if let Some(frame) = self.frames.next_frame()? {
                let payload = match &mut self.rcomp {
                    Some(c) => c.decompress(&frame, false)?,
                    None => frame,
                };
                let mut r = Reader::new(&payload);
                let id = r.varint()?;
                return Ok((id, r.rest().to_vec()));
            }
            let n = self.rd.read(&mut self.buf).await?;
            if n == 0 {
                bail!("connection closed by server");
            }
            self.stats.lock().unwrap_or_else(|e| e.into_inner()).wire_in += n as u64;
            self.frames.feed(&self.buf[..n]);
        }
    }
    async fn send_raw(&mut self, payload: &[u8]) -> Result<()> {
        self.out.clear();
        encode_frame(payload, self.wcomp.as_mut(), &mut self.out)?;
        self.wr.write_all(&self.out).await?;
        self.stats.lock().unwrap_or_else(|e| e.into_inner()).wire_out += self.out.len() as u64;
        Ok(())
    }
    async fn send<P: Packet>(&mut self, p: &P) -> Result<()> {
        let payload = encode_packet(p);
        self.send_raw(&payload).await
    }
}

enum End {
    Stop,
    Quit,
    Kicked(String),
    Lost(String),
}

async fn connect_and_login(cfg: &PCfg, bot: &mut Bot) -> Result<Conn> {
    let t0 = Instant::now();
    let stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect((cfg.host.as_str(), cfg.port)))
        .await
        .map_err(|_| anyhow!("connect timeout"))??;
    stream.set_nodelay(true)?;
    let (rd, wr) = stream.into_split();
    let mut c = Conn {
        rd,
        wr,
        frames: FrameDecoder::new(),
        rcomp: None,
        wcomp: None,
        buf: vec![0; 1 << 16],
        out: Vec::new(),
        stats: bot.stats.clone(),
    };
    c.send(&handshake::Intention {
        protocol_version: mc_protocol::PROTOCOL_VERSION,
        host: cfg.host.clone(),
        port: cfg.port,
        intent: handshake::INTENT_LOGIN,
    })
    .await?;
    c.send(&login::LoginStart { name: cfg.name.clone(), profile_id: mc_protocol::profile::offline_uuid(&cfg.name) }).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (id, body) = tokio::time::timeout_at(deadline, c.next()).await.map_err(|_| anyhow!("login timeout"))??;
        match login::Clientbound::decode(id, &body)? {
            login::Clientbound::LoginCompression(x) => {
                c.rcomp = Some(Compressor::new(x.threshold));
                c.wcomp = Some(Compressor::new(x.threshold));
            }
            login::Clientbound::LoginFinished(_) => {
                c.send(&login::LoginAcknowledged {}).await?;
                break;
            }
            login::Clientbound::LoginDisconnect(d) => bail!("login disconnect: {}", d.reason.to_plain()),
            login::Clientbound::Hello(_) => bail!("server requires online-mode authentication"),
            login::Clientbound::CustomQuery(q) => {
                c.send(&login::CustomQueryAnswer { transaction_id: q.transaction_id, data: vec![0] }).await?;
            }
            _ => {}
        }
    }
    c.send(&config::ClientInformationS {
        info: ClientInformation { view_distance: cfg.view as i8, allows_listing: true, ..Default::default() },
    })
    .await?;
    use mc_data::packets::configuration::clientbound as ccb;
    loop {
        let (id, body) = tokio::time::timeout_at(deadline, c.next()).await.map_err(|_| anyhow!("configuration timeout"))??;
        match id {
            ccb::SELECT_KNOWN_PACKS => {
                let k: config::SelectKnownPacksC = decode_body(&body)?;
                c.send(&config::SelectKnownPacksS { packs: k.packs }).await?;
            }
            ccb::KEEP_ALIVE => {
                let k: config::KeepAlive = decode_body(&body)?;
                c.send(&config::KeepAliveS { id: k.id }).await?;
            }
            ccb::PING => {
                let p: config::Ping = decode_body(&body)?;
                c.send(&config::Pong { id: p.id }).await?;
            }
            ccb::UPDATE_TAGS => {
                if let Ok(t) = decode_body::<config::UpdateTags>(&body) {
                    for reg in t.registries {
                        if reg.registry == "minecraft:block" {
                            bot.world.block_tags.clear();
                            for tag in reg.tags {
                                let set: HashSet<u16> = tag.entries.iter().map(|&e| e as u16).collect();
                                let name = if tag.name.contains(':') { tag.name } else { format!("minecraft:{}", tag.name) };
                                bot.world.block_tags.insert(name, set);
                            }
                        }
                    }
                }
            }
            ccb::FINISH_CONFIGURATION => {
                c.send(&config::FinishConfigurationS {}).await?;
                break;
            }
            ccb::DISCONNECT => {
                let d: config::Disconnect = decode_body(&body)?;
                bail!("configuration disconnect: {}", d.reason.to_plain());
            }
            _ => {}
        }
    }
    bot.st().login_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    Ok(c)
}

async fn play(c: &mut Conn, bot: &mut Bot, persona: &mut Persona, ctrl: &mut watch::Receiver<Phase>, until: Option<Instant>) -> End {
    let mut ticker = tokio::time::interval(Duration::from_millis(50));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            r = ctrl.changed() => {
                if r.is_err() || *ctrl.borrow() == Phase::Stop {
                    return End::Stop;
                }
            }
            pkt = c.next() => {
                let (id, body) = match pkt {
                    Ok(p) => p,
                    Err(e) => return End::Lost(format!("{e:#}")),
                };
                match bot.on_packet(id, &body) {
                    Ok(Some(reason)) => return End::Kicked(reason),
                    Ok(None) => {}
                    Err(e) => {
                        let name = mc_data::packets::play::clientbound::NAMES.get(id as usize).copied().unwrap_or("?");
                        bot.st().bot_errors.add(format!("{name}: {e:#}"));
                    }
                }
                let out = std::mem::take(&mut bot.out);
                for p in out {
                    if let Err(e) = c.send_raw(&p).await {
                        return End::Lost(format!("{e:#}"));
                    }
                }
            }
            _ = ticker.tick() => {
                bot.client_tick(persona);
                let out = std::mem::take(&mut bot.out);
                for p in out {
                    if let Err(e) = c.send_raw(&p).await {
                        return End::Lost(format!("{e:#}"));
                    }
                }
                if bot.quit {
                    return End::Quit;
                }
                if until.is_some_and(|u| Instant::now() >= u) {
                    return End::Quit;
                }
            }
        }
    }
}

/// Run one persona until the driver says stop. Reconnects after planned restarts (and after
/// unexpected disconnects, like a player clicking "reconnect").
pub async fn run_persona(cfg: PCfg, stats: Arc<Mutex<PStats>>, mut ctrl: watch::Receiver<Phase>) {
    {
        let mut s = stats.lock().unwrap_or_else(|e| e.into_inner());
        s.name = cfg.name.clone();
        s.kind = format!("{:?}", cfg.kind).to_lowercase();
    }
    let mut bot = Bot::new(cfg.clone(), stats.clone());
    let mut persona = Persona::new(cfg.kind, &mut bot.rng);
    let started = Instant::now();
    let leave_at = cfg.leave_after.map(|d| started + d);
    let mut backoff = 2u64;
    loop {
        if *ctrl.borrow() == Phase::Stop {
            return;
        }
        if matches!(*ctrl.borrow(), Phase::Restarting | Phase::Killing) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        bot.reset_session();
        let conn = connect_and_login(&cfg, &mut bot).await;
        let mut c = match conn {
            Ok(c) => c,
            Err(e) => {
                if *ctrl.borrow() == Phase::Run {
                    bot.st().connect_failures.add(format!("{e:#}"));
                }
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(30);
                continue;
            }
        };
        backoff = 2;
        bot.st().sessions += 1;
        persona.on_session_start(&mut bot);
        let until = persona.session_deadline(&mut bot).or(leave_at);
        let t = Instant::now();
        let end = play(&mut c, &mut bot, &mut persona, &mut ctrl, until).await;
        let restarting = *ctrl.borrow() != Phase::Run;
        if *ctrl.borrow() == Phase::Killing {
            bot.mark_kill();
        }
        {
            let secs = t.elapsed().as_secs_f64();
            let mut st = bot.st();
            st.play_seconds += secs;
        }
        // snapshot for the persistence check on the next session
        bot.mem.inv_snapshot = bot.inventory_ready.then(|| bot.inv.clone());
        match end {
            End::Stop => return,
            End::Quit => {
                bot.st().voluntary_quits += 1;
                bot.mem.check_on_rejoin = bot.alive();
                drop(c);
                if leave_at.is_some_and(|l| Instant::now() >= l) {
                    return;
                }
                let wait = persona.offline_time(&mut bot);
                tokio::time::sleep(wait).await;
            }
            End::Kicked(reason) => {
                if restarting {
                    bot.st().expected_disconnects += 1;
                    bot.mem.check_on_rejoin = bot.alive();
                } else {
                    bot.st().kicks.add(reason);
                    bot.mem.check_on_rejoin = false;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            End::Lost(e) => {
                if restarting {
                    bot.st().expected_disconnects += 1;
                    bot.mem.check_on_rejoin = bot.alive();
                } else {
                    bot.st().connection_lost.add(e);
                    bot.mem.check_on_rejoin = false;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

impl Bot {
    /// Driver hint: the next restart is a kill -9 (persistence losses are expected and labelled).
    pub fn mark_kill(&mut self) {
        self.mem.kill_recovery = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_per_name() {
        let mut a = Rng::new(1, "Miner0");
        let mut b = Rng::new(1, "Miner0");
        let mut c = Rng::new(1, "Miner1");
        let va: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        let vb: Vec<u64> = (0..5).map(|_| b.next_u64()).collect();
        let vc: Vec<u64> = (0..5).map(|_| c.next_u64()).collect();
        assert_eq!(va, vb);
        assert_ne!(va, vc);
    }

    #[test]
    fn item_codec_with_damage() {
        let c = comp_ids();
        let mut w = Vec::new();
        use mc_protocol::WriteExt;
        w.put_varint(1);
        w.put_varint(item_id("iron_pickaxe"));
        w.put_varint(1);
        w.put_varint(0);
        w.put_varint(c.damage);
        w.put_varint(17);
        let it = read_item(&mut Reader::new(&w)).unwrap();
        assert_eq!(it.name(), "minecraft:iron_pickaxe");
        assert_eq!(it.damage, 17);
    }
}
