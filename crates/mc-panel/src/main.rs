use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use mc_panel::app::App;
use mc_panel::config::{self, PanelConfig};
use mc_panel::{auth, db, instance, tls};

fn main() {
    let cli = match config::parse_cli(std::env::args()) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(if msg.starts_with("mcrs-panel —") { 0 } else { 2 });
        }
    };
    // the server mode logs to <data-dir>/logs/panel.log too (docs/logging.md)
    let file_log = cli.command.is_none() && prepare_data_dir(&cli.data_dir).is_ok();
    mc_panel::panel_log::init(file_log.then_some(cli.data_dir.as_path()));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    let code = rt.block_on(async move {
        match run(cli).await {
            Ok(()) => 0,
            Err(e) => {
                tracing::error!("{e:#}");
                1
            }
        }
    });
    std::process::exit(code);
}

fn prepare_data_dir(p: &std::path::Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p)?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

async fn run(cli: config::Cli) -> anyhow::Result<()> {
    match cli.command.as_deref() {
        Some("nbt-dump") => {
            let f = cli.args.first().ok_or_else(|| anyhow::anyhow!("usage: mcrs-panel nbt-dump <file>"))?;
            let c = mc_panel::world::read_nbt_file(std::path::Path::new(f), 256 << 20)?;
            println!("{}", mc_nbt::to_snbt(&mc_nbt::Tag::Compound(c)));
            return Ok(());
        }
        Some("reset-password") => {
            let user = cli.args.first().ok_or_else(|| anyhow::anyhow!("usage: mcrs-panel reset-password <username>"))?;
            prepare_data_dir(&cli.data_dir)?;
            let db = db::Db::open(&cli.data_dir.join("panel.db"))?;
            let pw = auth::random_token(15);
            let h = auth::hash_password(&pw)?;
            let n = db.with(|c| {
                c.execute(
                    "UPDATE users SET password_hash=?2, locked_until=0, failed_logins=0 WHERE username=?1",
                    rusqlite::params![user, h],
                )
            })?;
            anyhow::ensure!(n == 1, "no such user {user}");
            let id: i64 = db.with(|c| c.query_row("SELECT id FROM users WHERE username=?1", [user], |r| r.get(0)))?;
            auth::delete_user_sessions(&db, id, None);
            println!("New password for {user}: {pw}\n(all sessions were revoked; change it after logging in)");
            return Ok(());
        }
        Some(other) => anyhow::bail!("unknown command {other}\n\n{}", config::USAGE),
        None => {}
    }

    prepare_data_dir(&cli.data_dir)?;
    let data_dir = cli.data_dir.canonicalize()?;
    let mut cfg = PanelConfig::load(&data_dir)?;
    if let Some(b) = cli.bind {
        cfg.bind = b;
    }
    if let Some(t) = cli.tls {
        cfg.tls = t;
    }
    cfg.validate()?;
    std::fs::create_dir_all(cfg.instances_dir(&data_dir))?;
    let db = db::Db::open(&data_dir.join("panel.db"))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(data_dir.join("panel.db"), std::fs::Permissions::from_mode(0o600));
    }
    tls::install_crypto_provider();
    let tls_files = tls::prepare(&cfg, &data_dir)?;
    let caps = instance::detect_capabilities();
    for n in &caps.notes {
        tracing::warn!("{n}");
    }
    let app = App::build(db, cfg.clone(), data_dir.clone(), caps, tls_files.is_some());
    instance::load_all(&app)?;

    // First run: a one-time setup token proves the person creating the owner account has access
    // to the panel's console or data directory.
    if auth::user_count(&app.db) == 0 {
        let tok_path = data_dir.join("setup-token");
        let tok = std::fs::read_to_string(&tok_path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() >= 20)
            .unwrap_or_else(|| auth::random_token(18));
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tok_path)?;
            f.write_all(tok.as_bytes())?;
        }
        tracing::warn!(
            "first run: open the panel and create the owner account with setup token {tok} (also stored in {})",
            tok_path.display()
        );
        *app.setup_token.lock() = Some(tok);
    }

    tokio::spawn(mc_panel::metrics::run_sampler(app.clone()));
    tokio::spawn(mc_panel::scheduler::run_scheduler(app.clone()));
    {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(600)).await;
                auth::purge_expired(&app.db);
            }
        });
    }
    // Auto-start instances.
    let autostart: Vec<_> = app.instances.read().values().filter(|i| i.cfg.read().auto_start).cloned().collect();
    for inst in autostart {
        let app = app.clone();
        tokio::spawn(async move {
            let _g = inst.op.lock().await;
            if let Err(e) = instance::start(&app, &inst).await {
                tracing::error!("auto-start of {} failed: {e}", inst.id());
                inst.rt.lock().last_error = Some(e);
            }
        });
    }

    let router = mc_panel::api::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    {
        let (app, handle) = (app.clone(), handle.clone());
        tokio::spawn(async move {
            shutdown_signal().await;
            tracing::info!("shutting down: stopping all running servers gracefully");
            app.shutting_down.store(true, Ordering::SeqCst);
            let insts: Vec<_> = app.instances.read().values().cloned().collect();
            let mut tasks = Vec::new();
            for inst in insts.into_iter().filter(|i| i.is_alive()) {
                let app = app.clone();
                tasks.push(tokio::spawn(async move {
                    let _g = inst.op.lock().await;
                    match instance::stop(&app, &inst).await {
                        Ok(m) => tracing::info!("{}: {m}", inst.id()),
                        Err(e) => tracing::error!("{}: {e}", inst.id()),
                    }
                }));
            }
            for t in tasks {
                let _ = t.await;
            }
            handle.graceful_shutdown(Some(Duration::from_secs(5)));
        });
    }
    let scheme = if tls_files.is_some() { "https" } else { "http" };
    tracing::info!("mcrs-panel listening on {scheme}://{}", cfg.bind);
    if !mc_panel::web::has_frontend() {
        tracing::warn!("web UI not embedded (web/dist missing at build time); only the API is available");
    }
    match tls_files {
        Some(files) => {
            tracing::info!(
                "TLS certificate {} (SHA-256 {}){}",
                files.cert.display(),
                files.fingerprint,
                if files.generated { " — newly generated self-signed" } else { "" }
            );
            let rc = tls::rustls_config(&files).await?;
            axum_server::bind_rustls(cfg.bind, rc).handle(handle).serve(router).await?;
        }
        None => {
            axum_server::bind(cfg.bind).handle(handle).serve(router).await?;
        }
    }
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("signal handler");
    let mut int = signal(SignalKind::interrupt()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {},
        _ = int.recv() => {},
    }
}
