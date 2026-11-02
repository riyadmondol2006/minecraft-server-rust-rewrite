//! In-process panel + HTTP client for integration tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use mc_panel::app::{App, Capabilities};
use mc_panel::config::{PanelConfig, TlsMode};
use mc_panel::db::Db;
use reqwest::StatusCode;
use serde_json::{Value, json};

pub struct Panel {
    pub app: Arc<App>,
    pub base: String,
    pub dir: tempfile::TempDir,
}

pub async fn start_panel() -> Panel {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = PanelConfig { tls: TlsMode::Off, ..Default::default() };
    cfg.instances_dir = Some(dir.path().join("instances"));
    cfg.bench_dir = Some(dir.path().join("bench"));
    std::fs::create_dir_all(dir.path().join("instances")).unwrap();
    let db = Db::open(&dir.path().join("panel.db")).unwrap();
    let app = App::build(db, cfg, dir.path().to_path_buf(), Capabilities::default(), false);
    *app.setup_token.lock() = Some("test-setup-token-123456".into());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = mc_panel::api::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Panel { app, base: format!("http://{addr}"), dir }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub base: String,
    pub cookie: Option<String>,
    pub csrf: Option<String>,
    pub bearer: Option<String>,
    pub origin: Option<String>,
}

impl Client {
    pub fn new(base: &str) -> Client {
        Client { http: reqwest::Client::new(), base: base.to_string(), cookie: None, csrf: None, bearer: None, origin: None }
    }

    pub async fn req(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.raw(method, path, body.map(|b| (b.to_string().into_bytes(), "application/json"))).await
    }

    pub async fn raw(&mut self, method: &str, path: &str, body: Option<(Vec<u8>, &str)>) -> (StatusCode, Value) {
        let url = format!("{}/api/v1{path}", self.base);
        let mut r = self.http.request(method.parse().unwrap(), &url);
        if let Some(c) = &self.cookie {
            r = r.header("cookie", c);
        }
        if let Some(t) = &self.csrf {
            r = r.header("x-csrf-token", t);
        }
        if let Some(b) = &self.bearer {
            r = r.header("authorization", format!("Bearer {b}"));
        }
        if let Some(o) = &self.origin {
            r = r.header("origin", o);
        }
        if let Some((b, ct)) = body {
            r = r.header("content-type", ct).body(b);
        }
        let resp = r.send().await.unwrap();
        let status = resp.status();
        if let Some(sc) = resp.headers().get("set-cookie").and_then(|v| v.to_str().ok()) {
            let kv = sc.split(';').next().unwrap_or("").to_string();
            self.cookie = if kv.ends_with('=') { None } else { Some(kv) };
        }
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    pub async fn get(&mut self, p: &str) -> (StatusCode, Value) {
        self.req("GET", p, None).await
    }
    pub async fn post(&mut self, p: &str, b: Value) -> (StatusCode, Value) {
        self.req("POST", p, Some(b)).await
    }

    /// Log in with username/password; stores cookie and CSRF token.
    pub async fn login(&mut self, user: &str, pw: &str) -> (StatusCode, Value) {
        let (s, v) = self.post("/auth/login", json!({"username": user, "password": pw})).await;
        if s.is_success() {
            self.csrf = v["csrf"].as_str().map(str::to_string);
        }
        (s, v)
    }
}

pub const OWNER_PW: &str = "owner-password-long";

/// Complete first-run setup and return a logged-in owner client.
pub async fn owner(p: &Panel) -> Client {
    let mut c = Client::new(&p.base);
    let (s, v) = c.post("/setup", json!({"setup_token": "test-setup-token-123456", "username": "owner", "password": OWNER_PW})).await;
    assert_eq!(s, 200, "{v}");
    c.csrf = v["csrf"].as_str().map(str::to_string);
    c
}

/// Create a stopped Java instance backed by a dummy jar (never started in these tests).
pub async fn java_instance(p: &Panel, c: &mut Client, id: &str) -> Value {
    let jar = p.dir.path().join("dummy.jar");
    if !jar.exists() {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        z.start_file("x", zip::write::SimpleFileOptions::default()).unwrap();
        use std::io::Write;
        z.write_all(b"x").unwrap();
        z.finish().unwrap();
    }
    let (s, v) = c
        .post("/instances", json!({"name": id, "id": id, "kind": "java", "server_jar": jar, "accept_eula": true, "server_port": 25670, "online_mode": false}))
        .await;
    assert_eq!(s, 200, "{v}");
    v
}

/// Poll `path` until `pred` holds (panics after `secs`).
pub async fn wait_for(c: &mut Client, path: &str, secs: u64, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let (_, v) = c.get(path).await;
        if pred(&v) {
            return v;
        }
        assert!(std::time::Instant::now() < deadline, "timed out waiting on {path}: {v}");
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

pub mod bot {
    //! A protocol-level bot (mc_protocol::client, offline mode) kept online in a thread.
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use mc_protocol::client::{Client, SessionLog};

    pub struct Bot {
        pub name: String,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
        pub messages: Arc<Mutex<Vec<String>>>,
        pub disconnect: Arc<Mutex<Option<String>>>,
    }

    impl Bot {
        pub fn join(port: u16, name: &str) -> Bot {
            let stop = Arc::new(AtomicBool::new(false));
            let messages = Arc::new(Mutex::new(Vec::new()));
            let disconnect = Arc::new(Mutex::new(None));
            let (s2, m2, d2, n2) = (stop.clone(), messages.clone(), disconnect.clone(), name.to_string());
            let (tx, rx) = std::sync::mpsc::channel();
            let handle = std::thread::spawn(move || {
                let mut log = SessionLog::default();
                let deadline = Instant::now() + Duration::from_secs(60);
                let mut c = loop {
                    match Client::join("127.0.0.1", port, &n2, &mut log) {
                        Ok(c) => break c,
                        Err(e) if Instant::now() < deadline => {
                            eprintln!("[bot {n2}] join failed ({e}); retrying");
                            std::thread::sleep(Duration::from_secs(1));
                        }
                        Err(e) => panic!("bot {n2} could not join: {e}"),
                    }
                };
                let _ = tx.send(());
                while !s2.load(Ordering::SeqCst) {
                    if let Err(e) = c.play_for(Duration::from_millis(250), &mut log) {
                        *d2.lock().unwrap() = Some(format!("connection error: {e}"));
                        break;
                    }
                    m2.lock().unwrap().append(&mut log.system_messages);
                    if let Some(d) = log.disconnect.take() {
                        *d2.lock().unwrap() = Some(d);
                        break;
                    }
                }
            });
            rx.recv_timeout(Duration::from_secs(70)).expect("bot joined");
            Bot { name: name.to_string(), stop, handle: Some(handle), messages, disconnect }
        }

        pub fn saw(&self, needle: &str) -> bool {
            self.messages.lock().unwrap().iter().any(|m| m.contains(needle))
        }

        pub fn disconnected(&self) -> Option<String> {
            self.disconnect.lock().unwrap().clone()
        }
    }

    impl Drop for Bot {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}
