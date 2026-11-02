//! State shared between network tasks, the management server and the tick thread.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossbeam_channel::Sender;
use mc_protocol::GameProfile;
use mc_protocol::crypto::ServerKeyPair;
use mc_protocol::packets::config::ClientInformation;
use mc_protocol::packets::play;
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use uuid::Uuid;

use crate::config::engine::EngineConfig;
use crate::config::lists::UserLists;
use crate::config::properties::ServerProperties;
use crate::data::GameData;
use crate::metrics::Metrics;
use crate::net::conn::Outbound;

pub type ConnId = u64;

/// A player that finished configuration and is entering the world.
pub struct JoinRequest {
    pub conn: ConnId,
    pub profile: GameProfile,
    pub info: ClientInformation,
    pub out: Outbound,
    pub addr: SocketAddr,
    pub transferred: bool,
}

/// Requests handled on the tick thread.
pub enum GameMsg {
    Join(Box<JoinRequest>),
    Packet {
        conn: ConnId,
        packet: Box<play::Serverbound>,
    },
    Disconnected {
        conn: ConnId,
        reason: String,
    },
    /// Kick every online player with this UUID (duplicate login); reply when done.
    KickDuplicate {
        id: Uuid,
        done: tokio::sync::oneshot::Sender<()>,
    },
    /// A console command line (without leading slash).
    Console(String),
    /// A management-protocol call that needs game state; reply with a JSON result or error.
    Rpc {
        method: String,
        params: Value,
        reply: tokio::sync::oneshot::Sender<Result<Value, RpcError>>,
    },
    Shutdown,
    /// Run a closure on the tick thread (skins/admin integration: async work hands its result
    /// back to the game state here).
    Task(Box<dyn FnOnce(&mut crate::game::Game) + Send>),
}

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    /// Structured JSON-RPC `error.data` (e.g. a list of field errors); `None` = the message.
    pub data: Option<Value>,
}

impl RpcError {
    pub fn invalid_params(m: impl Into<String>) -> Self {
        RpcError { code: -32602, message: m.into(), data: None }
    }
    pub fn internal(m: impl Into<String>) -> Self {
        RpcError { code: -32603, message: m.into(), data: None }
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        RpcError { code: -32601, message: m.into(), data: None }
    }
}

/// Snapshot of online players maintained by the tick thread (read by status/login/RPC).
#[derive(Default, Clone)]
pub struct OnlinePlayer {
    pub id: Uuid,
    pub name: String,
    pub allows_listing: bool,
}

pub struct Shared {
    pub dir: PathBuf,
    pub props: RwLock<ServerProperties>,
    pub lists: Mutex<UserLists>,
    pub data: Arc<GameData>,
    pub keypair: ServerKeyPair,
    pub sessions: Option<mc_protocol::auth::SessionService>,
    /// `data:image/png;base64,...` from server-icon.png
    pub favicon: Option<String>,
    pub online: RwLock<Vec<OnlinePlayer>>,
    pub to_game: Sender<GameMsg>,
    pub metrics: Arc<Metrics>,
    pub running: AtomicBool,
    /// vanilla: ServerConnectionListener session id sent in login_finished
    pub session_id: Uuid,
    next_conn: AtomicU64,
    /// Management notifications (method, params) broadcast to WebSocket clients.
    pub notify: tokio::sync::broadcast::Sender<(String, Value)>,
    pub started: AtomicBool,
    /// `mcrs.toml` engine settings (read at startup).
    pub engine: EngineConfig,
    /// Skins + admin integration (`game::admin`), installed once the runtime exists.
    pub ext: std::sync::OnceLock<crate::game::admin::Ext>,
    /// Tick-phase timing and profiles for `mcrs:perf/report` (performance advisor).
    pub perf: crate::perf_monitor::PerfMonitor,
}

impl Shared {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dir: PathBuf,
        props: ServerProperties,
        lists: UserLists,
        data: Arc<GameData>,
        keypair: ServerKeyPair,
        sessions: Option<mc_protocol::auth::SessionService>,
        favicon: Option<String>,
        to_game: Sender<GameMsg>,
        metrics: Arc<Metrics>,
        engine: EngineConfig,
    ) -> Self {
        let (notify, _) = tokio::sync::broadcast::channel(1024);
        Shared {
            dir,
            props: RwLock::new(props),
            lists: Mutex::new(lists),
            data,
            keypair,
            sessions,
            favicon,
            online: RwLock::new(Vec::new()),
            to_game,
            metrics,
            running: AtomicBool::new(true),
            session_id: Uuid::new_v4(),
            next_conn: AtomicU64::new(1),
            notify,
            started: AtomicBool::new(false),
            engine,
            ext: std::sync::OnceLock::new(),
            perf: Default::default(),
        }
    }
    pub fn next_conn_id(&self) -> ConnId {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }
    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.notify.send((method.to_owned(), params));
    }
}
