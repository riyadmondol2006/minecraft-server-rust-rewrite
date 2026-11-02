//! Shared application state.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::auth::RateLimiter;
use crate::config::PanelConfig;
use crate::db::Db;
use crate::instance::Instance;

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub instance: Option<String>,
    /// "console", "status", "metrics", "notification", "alert", "pregen", "job", "host", "backup"
    pub kind: &'static str,
    pub ts: i64,
    pub data: Value,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Capabilities {
    /// `systemd-run --user --scope` works (used for memory/CPU limits).
    pub systemd_scope: bool,
    /// The memory controller is delegated to the user's systemd instance.
    pub memory_controller: bool,
    pub cpu_controller: bool,
    pub notes: Vec<String>,
}

pub struct App {
    pub db: Db,
    pub cfg: PanelConfig,
    pub data_dir: PathBuf,
    pub instances: RwLock<BTreeMap<String, Arc<Instance>>>,
    pub events: broadcast::Sender<Event>,
    pub login_limiter: RateLimiter,
    pub caps: Capabilities,
    pub http: reqwest::Client,
    pub setup_token: Mutex<Option<String>>,
    pub tls_enabled: bool,
    pub host: Mutex<Value>,
    pub shutting_down: std::sync::atomic::AtomicBool,
    /// Skin head previews (allow-listed texture fetches).
    pub textures: crate::skins::TextureCache,
}

impl App {
    /// Construct the shared state (used by main and integration tests).
    pub fn build(db: Db, cfg: PanelConfig, data_dir: PathBuf, caps: Capabilities, tls_enabled: bool) -> Arc<App> {
        // no `unwrap_or_default`: `Client::default()` panics when TLS cannot initialise
        let http = mc_skins::http::build_client(|| {
            reqwest::Client::builder()
                .user_agent(concat!("mcrs-panel/", env!("CARGO_PKG_VERSION")))
                .timeout(std::time::Duration::from_secs(20))
        })
        .expect("HTTP client with bundled root certificates");
        Arc::new(App {
            db,
            cfg,
            data_dir,
            instances: Default::default(),
            events: broadcast::channel(4096).0,
            login_limiter: RateLimiter::new(20, std::time::Duration::from_secs(600)),
            caps,
            http,
            setup_token: Default::default(),
            tls_enabled,
            host: Default::default(),
            shutting_down: Default::default(),
            textures: Default::default(),
        })
    }

    pub fn emit(&self, instance: Option<&str>, kind: &'static str, data: Value) {
        let _ = self.events.send(Event { instance: instance.map(str::to_string), kind, ts: crate::db::now_ms(), data });
    }

    pub fn instance(&self, id: &str) -> Option<Arc<Instance>> {
        self.instances.read().get(id).cloned()
    }

    pub fn backups_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("backups").join(id)
    }

    pub fn bench_dir(&self) -> PathBuf {
        self.cfg.bench_dir.clone().unwrap_or_else(|| PathBuf::from("bench-results"))
    }

    pub fn setting_bool(&self, key: &str) -> bool {
        self.db.kv_get(key).is_some_and(|v| v == "true")
    }
}
