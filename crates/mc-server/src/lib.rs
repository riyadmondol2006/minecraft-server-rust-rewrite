//! mcrs: Minecraft Java Edition 26.3 dedicated server. The `mcrs` binary is a thin wrapper
//! around [`run`].

pub mod config {
    pub mod engine;
    pub mod lists;
    pub mod properties;
}
pub mod advancement; // agent C: advancements, stats, recipe book
pub mod block;
pub mod block_entity;
pub mod command; // agent C: command engine, scoreboard, storage, NBT paths
pub mod chunk; // agent D: chunk status pipeline
pub mod combat; // agent A: combat, player living state
pub mod data;
pub mod enchant; // agent C: enchantments
pub mod entity;
pub mod fluid; // agent B: fluids
pub mod game;
pub mod item;
pub mod light; // agent D: mc-light integration
pub mod loot; // agent C: loot tables
pub mod menu;
pub mod metrics;
pub mod mgmt;
pub mod net;
pub mod physics;
pub mod predicate; // agent C: data-driven predicates
pub mod recipe; // agent C: recipes
pub mod redstone; // agent B: redstone components
pub mod shared;
pub mod ticks;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use tracing::{error, info, warn};

use config::lists::UserLists;
use config::properties::{ServerProperties, check_eula};
use shared::{GameMsg, Shared};

/// Command-line options (vanilla `Main` accepts `--nogui`, `--port`, `--world`, `--universe`).
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub dir: PathBuf,
    pub port: Option<u16>,
    pub world: Option<String>,
    pub vanilla: Option<PathBuf>,
    pub threads: Option<usize>,
}

impl Options {
    pub fn from_args(args: impl Iterator<Item = String>) -> anyhow::Result<Options> {
        let mut o = Options { dir: PathBuf::from("."), ..Default::default() };
        let mut it = args.peekable();
        while let Some(a) = it.next() {
            let mut val = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
            match a.as_str() {
                "--nogui" | "nogui" => {}
                "--port" => o.port = Some(val("--port")?.parse()?),
                "--world" => o.world = Some(val("--world")?),
                "--universe" | "--dir" => o.dir = PathBuf::from(val("--universe")?),
                "--vanilla" => o.vanilla = Some(PathBuf::from(val("--vanilla")?)),
                "--threads" => o.threads = Some(val("--threads")?.parse()?),
                "--help" | "-h" => {
                    println!(
                        "mcrs [--nogui] [--port N] [--world NAME] [--universe DIR] [--vanilla server.jar|dir] [--threads N]"
                    );
                    std::process::exit(0);
                }
                other => anyhow::bail!("unknown option {other}"),
            }
        }
        Ok(o)
    }
}

/// Writes log lines to stdout and `logs/latest.log`.
#[derive(Clone)]
struct LogWriter {
    file: Option<Arc<parking_lot::Mutex<std::fs::File>>>,
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::stdout().write_all(buf)?;
        if let Some(f) = &self.file {
            let _ = f.lock().write_all(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = LogWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// `[HH:MM:SS]` timestamps like the vanilla log layout.
struct VanillaTime;

impl tracing_subscriber::fmt::time::FormatTime for VanillaTime {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", chrono::Local::now().format("[%H:%M:%S]"))
    }
}

pub fn init_logging(dir: &Path) {
    let logs = dir.join("logs");
    let file = std::fs::create_dir_all(&logs)
        .ok()
        .and_then(|_| std::fs::File::create(logs.join("latest.log")).ok())
        .map(|f| Arc::new(parking_lot::Mutex::new(f)));
    let filter = tracing_subscriber::EnvFilter::try_from_env("MCRS_LOG").unwrap_or_else(|_| "info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_ansi(false)
        .with_writer(LogWriter { file })
        .with_timer(VanillaTime)
        .try_init();
}

/// Read `server-icon.png` (vanilla requires a 64x64 PNG) as a data URL.
fn load_favicon(dir: &Path) -> Option<String> {
    use base64::Engine;
    let bytes = std::fs::read(dir.join("server-icon.png")).ok()?;
    let ok = bytes.len() > 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR";
    let (w, h) = if ok {
        (u32::from_be_bytes(bytes[16..20].try_into().ok()?), u32::from_be_bytes(bytes[20..24].try_into().ok()?))
    } else {
        (0, 0)
    };
    if w != 64 || h != 64 {
        warn!("server-icon.png must be a 64x64 PNG; ignoring it");
        return None;
    }
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// glibc raises its mmap threshold dynamically after large frees, after which ~200 KB proto
/// chunks (generation churns through one per chunk) are carved from the arenas and kept there:
/// a view-distance-64 load ended at ~5 GB RSS. A fixed threshold returns them to the OS on free
/// (`malloc_trim` would stall the tick thread on the arena locks instead).
fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only changes glibc allocator parameters; called once at startup
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// Start the server and block until it stops.
pub fn run(opts: Options) -> anyhow::Result<()> {
    tune_allocator();
    let started = Instant::now();
    let dir = opts.dir.clone();
    info!("Starting minecraft server version {} (mcrs {})", mc_data::GAME_VERSION, env!("CARGO_PKG_VERSION"));
    info!("Loading properties");
    let props_path = dir.join("server.properties");
    let mut props = ServerProperties::load(&props_path).context("reading server.properties")?;
    if let Some(p) = opts.port {
        props.set("server-port", &p.to_string());
    }
    if let Some(w) = &opts.world {
        props.set("level-name", w);
    }
    if let Err(e) = props.store(&props_path) {
        warn!("Failed to store properties to file: {e}");
    }
    if !check_eula(&dir).context("reading eula.txt")? {
        info!("You need to agree to the EULA in order to run the server. Go to eula.txt for more info.");
        return Ok(());
    }
    let engine = config::engine::EngineConfig::load(&dir)?;
    let lists = UserLists::load(&dir)?;
    if let Err(e) = lists.save_all() {
        warn!("could not write user list files: {e}");
    }
    let vanilla = data::GameData::locate(&dir, opts.vanilla.as_deref())?;
    info!("Loading vanilla data from {}", vanilla.display());
    let (data, source) = data::GameData::load(&vanilla)?;
    match data::GameData::load_language(&vanilla) {
        Ok(lang) => mc_protocol::text::set_language(lang),
        Err(e) => warn!("could not load en_us.json for console messages: {e}"),
    }
    info!(
        "Loaded {} synchronized registries, tags for {} registries",
        data.registry_packets.len(),
        data.tags_packet.registries.len()
    );
    info!("Default game type: {}", props.gamemode.name().to_uppercase());
    info!("Generating keypair");
    let keypair = mc_protocol::crypto::ServerKeyPair::generate().map_err(|e| anyhow::anyhow!("{e}"))?;
    let sessions = if props.online_mode {
        // MCRS_SESSION_HOST overrides the session server (tests use a local mock).
        let host = std::env::var("MCRS_SESSION_HOST").unwrap_or_else(|_| mc_protocol::auth::SESSION_HOST.into());
        if host != mc_protocol::auth::SESSION_HOST {
            warn!("Using session server {host} (MCRS_SESSION_HOST)");
        }
        Some(mc_protocol::auth::SessionService::with_base(&host).map_err(|e| anyhow::anyhow!("{e}"))?)
    } else {
        warn!("**** SERVER IS RUNNING IN OFFLINE/INSECURE MODE!");
        warn!("The server will make no attempt to authenticate usernames. Beware.");
        None
    };
    if props.enforce_secure_profile {
        warn!("enforce-secure-profile=true: secure (signed) chat is not implemented by mcrs; chat is relayed unsigned and clients are told secure chat is not enforced");
    }
    let favicon = load_favicon(&dir);
    let (to_game, rx) = crossbeam_channel::unbounded::<GameMsg>();
    let metrics = Arc::new(metrics::Metrics::new());
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let threads = opts.threads.unwrap_or_else(|| engine.gen_threads(cores));
    let net_threads = engine.net_threads(cores);
    let ip = if props.server_ip.is_empty() { "0.0.0.0".to_string() } else { props.server_ip.clone() };
    let port = props.server_port;
    let shared = Arc::new(Shared::new(dir.clone(), props, lists, data, keypair, sessions, favicon, to_game.clone(), metrics, engine));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(net_threads)
        .thread_name("mcrs-net")
        .enable_all()
        .build()?;
    info!("Starting Minecraft server on {}:{port}", if ip == "0.0.0.0" { "*" } else { &ip });
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind((ip.as_str(), port)))
        .with_context(|| format!("FAILED TO BIND TO PORT {port}"))?;
    let source: Arc<dyn mc_registry::ResourceSource> = Arc::from(source);
    let game = game::Game::new(shared.clone(), rx, threads, source.clone())?;
    drop(source);
    runtime.spawn(net::run_listener(shared.clone(), listener));
    game::admin::install(&shared, runtime.handle().clone())?; // skins/admin integration
    runtime.spawn(mgmt::run(shared.clone()));
    {
        let tx = to_game.clone();
        runtime.spawn(async move {
            #[cfg(unix)]
            {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending::<()>().await } } => {}
                }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
            let _ = tx.send(GameMsg::Shutdown);
        });
    }
    spawn_console(to_game);
    info!("Done ({:.3}s)! For help, type \"help\"", started.elapsed().as_secs_f64());
    game.run();
    shared.running.store(false, std::sync::atomic::Ordering::Relaxed);
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    info!("Server stopped");
    Ok(())
}

/// vanilla: DedicatedServer console thread — each stdin line is a command.
fn spawn_console(tx: crossbeam_channel::Sender<GameMsg>) {
    let _ = std::thread::Builder::new().name("mcrs-console".into()).spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) => break, // EOF: keep running without console
                Ok(_) => {
                    if tx.send(GameMsg::Console(line.trim().to_owned())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    error!("Exception handling console input: {e}");
                    break;
                }
            }
        }
    });
}
