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
pub mod chunk; // agent D: chunk status pipeline
pub mod combat; // agent A: combat, player living state
pub mod command; // agent C: command engine, scoreboard, storage, NBT paths
pub mod data;
pub mod enchant; // agent C: enchantments
pub mod entity;
pub mod fluid; // agent B: fluids
pub mod game;
pub mod item;
pub mod light; // agent D: mc-light integration
pub mod logging; // logging & diagnostics: latest.log/debug.log, rotation, crash reports
pub mod loot; // agent C: loot tables
pub mod menu;
pub mod metrics;
pub mod mgmt;
pub mod net;
pub mod perf_monitor; // feature D: performance advisor data
pub mod physics;
pub mod predicate; // agent C: data-driven predicates
pub mod recipe; // agent C: recipes
pub mod redstone; // agent B: redstone components
pub mod shared;
pub mod ticks;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    /// what `init_logging` set up (for the startup summary)
    pub log_setup: Option<std::sync::Arc<logging::LogSetup>>,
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
                "--version" => {
                    println!("{}", logging::version_line());
                    std::process::exit(0);
                }
                "--help" | "-h" => {
                    println!("mcrs [--nogui] [--port N] [--world NAME] [--universe DIR] [--vanilla server.jar|dir] [--threads N]");
                    std::process::exit(0);
                }
                other => anyhow::bail!("unknown option {other}"),
            }
        }
        Ok(o)
    }
}

/// Install logging (console, `logs/latest.log` with vanilla rotation, `logs/debug.log`) and the
/// crash-report panic hook. See `logging` and docs/logging.md.
pub fn init_logging(dir: &Path) -> logging::LogSetup {
    let setup = logging::init(dir);
    logging::crash::install(dir);
    for w in &setup.warnings {
        if w.contains("cannot") {
            eprintln!("mcrs: logging: {w}");
        }
    }
    setup
}

/// One-line facts about this process for the log (no secrets).
fn log_startup_summary(dir: &Path, setup: Option<&logging::LogSetup>) {
    let s = logging::sysinfo::SystemInfo::collect();
    info!("{}", logging::version_line());
    let ram = match (s.mem_total, s.mem_available) {
        (Some(t), Some(a)) => format!("{} total / {} available", logging::sysinfo::gib(t), logging::sysinfo::gib(a)),
        _ => "unknown".into(),
    };
    let disk = logging::sysinfo::disk_space(dir)
        .map(|(f, t)| format!("{} free of {}", logging::sysinfo::gib(f), logging::sysinfo::gib(t)))
        .unwrap_or_else(|| "unknown".into());
    info!(
        "System: {} ({}), CPU: {} ({} logical), RAM: {ram}, disk: {disk}, Java: not used (native server)",
        s.os,
        s.distro.as_deref().unwrap_or("unknown distribution"),
        s.cpu_model.as_deref().unwrap_or("unknown CPU"),
        s.logical_cpus
    );
    if let Some(st) = setup {
        let c = &st.config;
        tracing::debug!(
            "Logging: console={} file={} debug-file={} ({}, {} MiB x {}) archives kept={} repeat-limit={}/{}s modules={:?}; previous latest.log archived to {}",
            c.console_level,
            c.file_level,
            c.debug_file,
            c.debug_level,
            c.debug_max_size_mb,
            c.debug_max_files,
            if c.archive_max_files == 0 { "all".to_string() } else { c.archive_max_files.to_string() },
            c.repeat_limit,
            c.repeat_window_secs,
            c.modules,
            st.rotated.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "-".into())
        );
    }
}

/// Configuration summary after loading (never includes secrets).
fn log_config_summary(props: &ServerProperties, engine: &config::engine::EngineConfig, net_threads: usize, gen_threads: usize) {
    info!(
        "Config: level-name={} online-mode={} max-players={} view-distance={} simulation-distance={} compression-threshold={} white-list={} management-server={} threads: net={net_threads} chunk-gen={gen_threads} io={} chunk-cache={}",
        props.level_name,
        props.online_mode,
        props.max_players,
        props.view_distance,
        props.simulation_distance,
        props.network_compression_threshold,
        props.white_list,
        if props.management_server_enabled { "enabled (secret not logged)" } else { "disabled" },
        engine.threads.io_threads,
        engine.cache.chunk_cache_size,
    );
    let redacted = logging::redact::redact_properties(&config::properties::write_properties(&props.raw, "server.properties"));
    tracing::debug!("server.properties (secrets redacted):\n{}", redacted.trim_end());
}

/// Read `server-icon.png` (vanilla requires a 64x64 PNG) as a data URL.
fn load_favicon(dir: &Path) -> Option<String> {
    use base64::Engine;
    let bytes = std::fs::read(dir.join("server-icon.png")).ok()?;
    let ok = bytes.len() > 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR";
    let (w, h) =
        if ok { (u32::from_be_bytes(bytes[16..20].try_into().ok()?), u32::from_be_bytes(bytes[20..24].try_into().ok()?)) } else { (0, 0) };
    if w != 64 || h != 64 {
        warn!("server-icon.png must be a 64x64 PNG; ignoring it");
        return None;
    }
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Give memory freed by world generation back to the OS. glibc keeps it in the worker threads'
/// arenas (~250 MB of a 1.2 GB RSS after a view-distance-32 join). `malloc_trim` runs on its own
/// thread, only once generation and loading have been quiet for 10 s (no contention with the
/// workers' arena locks) and otherwise at most every 5 minutes (unloads free memory too).
fn spawn_memory_trimmer(metrics: Arc<metrics::Metrics>) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::atomic::Ordering::Relaxed;
        let activity = move || metrics.chunks_generated.load(Relaxed) + metrics.chunks_loaded_from_disk.load(Relaxed);
        let spawned = std::thread::Builder::new().name("mcrs-trim".into()).spawn(move || {
            let (mut seen, mut quiet_since, mut trimmed_at) = (activity(), Instant::now(), Instant::now());
            let mut dirty = false;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let now = activity();
                if now != seen {
                    (seen, quiet_since, dirty) = (now, Instant::now(), true);
                    continue;
                }
                let quiet = quiet_since.elapsed() >= Duration::from_secs(10);
                if quiet && (dirty || trimmed_at.elapsed() >= Duration::from_secs(300)) {
                    // SAFETY: malloc_trim only releases free heap pages; it is thread-safe.
                    unsafe { libc::malloc_trim(0) };
                    (dirty, trimmed_at) = (false, Instant::now());
                }
            }
        });
        if let Err(e) = spawned {
            warn!("memory trimmer not started: {e}");
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    drop(metrics);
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
    info!("Starting minecraft server version {}", mc_data::GAME_VERSION);
    log_startup_summary(&dir, opts.log_setup.as_deref());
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
    info!("Loaded {} synchronized registries, tags for {} registries", data.registry_packets.len(), data.tags_packet.registries.len());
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
        warn!(
            "enforce-secure-profile=true: secure (signed) chat is not implemented by mcrs; chat is relayed unsigned and clients are told secure chat is not enforced"
        );
    }
    let favicon = load_favicon(&dir);
    let (to_game, rx) = crossbeam_channel::unbounded::<GameMsg>();
    let metrics = Arc::new(metrics::Metrics::new());
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let threads = opts.threads.unwrap_or_else(|| engine.gen_threads(cores));
    let net_threads = engine.net_threads(cores);
    log_config_summary(&props, &engine, net_threads, threads);
    let ip = if props.server_ip.is_empty() { "0.0.0.0".to_string() } else { props.server_ip.clone() };
    let port = props.server_port;
    let shared = Arc::new(Shared::new(dir.clone(), props, lists, data, keypair, sessions, favicon, to_game.clone(), metrics, engine));

    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(net_threads).thread_name("mcrs-net").enable_all().build()?;
    info!("Starting Minecraft server on {}:{port}", if ip == "0.0.0.0" { "*" } else { &ip });
    let listener =
        runtime.block_on(tokio::net::TcpListener::bind((ip.as_str(), port))).with_context(|| format!("FAILED TO BIND TO PORT {port}"))?;
    let source: Arc<dyn mc_registry::ResourceSource> = Arc::from(source);
    let game = game::Game::new(shared.clone(), rx, threads, source.clone())?;
    register_crash_hooks(&shared);
    spawn_memory_trimmer(shared.metrics.clone());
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
    // test hook (e2e crash-report test): MCRS_TEST_CRASH=tick panics on the Server thread,
    // =worker on a plain thread (exercises the emergency save)
    match std::env::var("MCRS_TEST_CRASH").as_deref() {
        Ok("tick") => panic!("MCRS_TEST_CRASH=tick: deliberate test panic on the Server thread"),
        Ok("worker") => {
            warn!("test hook MCRS_TEST_CRASH=worker: panicking a helper thread after startup");
            let _ = std::thread::Builder::new().name("mcrs-test-crash".into()).spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                panic!("MCRS_TEST_CRASH=worker: deliberate test panic outside the tick thread");
            });
        }
        _ => {}
    }
    game.run();
    shared.running.store(false, std::sync::atomic::Ordering::Relaxed);
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    info!("Server stopped");
    Ok(())
}

/// Emergency save (a panic outside the tick thread) and live status for crash reports.
fn register_crash_hooks(shared: &Arc<Shared>) {
    let tx = shared.to_game.clone();
    logging::crash::set_emergency_save(move |timeout| {
        let (ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
        let task: Box<dyn FnOnce(&mut game::Game) + Send> = Box::new(move |g| {
            g.save_all(true, true);
            let _ = ack_tx.send(());
        });
        tx.send(GameMsg::Task(task)).map_err(|_| "the tick thread has stopped".to_string())?;
        match ack_rx.recv_timeout(timeout) {
            Ok(()) => Ok(()),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                Err(format!("no answer from the tick thread within {}s", timeout.as_secs()))
            }
            Err(_) => Err("the tick thread stopped before saving".into()),
        }
    });
    let s = Arc::downgrade(shared);
    logging::crash::set_status(move || {
        let Some(s) = s.upgrade() else { return Vec::new() };
        let max = s.props.try_read().map(|p| p.max_players).unwrap_or(0);
        let online = s.online.try_read().map(|o| o.len().to_string()).unwrap_or_else(|| "?".into());
        vec![
            ("Server Running".into(), s.is_running().to_string()),
            ("Server Started".into(), s.started.load(std::sync::atomic::Ordering::Relaxed).to_string()),
            ("Player Count".into(), format!("{online} / {max}")),
        ]
    });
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
