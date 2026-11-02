//! Instance endpoints: CRUD, lifecycle, console, metrics, logs, settings, gamerules, profiles,
//! pre-generation, scheduled jobs and backups.

use std::io::Read;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::system::{RangeQuery, range_of};
use super::{
    Actor, ApiError, ApiResult, access, bad, conflict, effective, forbidden, internal, not_found, str_field, unavailable, unsupported,
};
use crate::app::App;
use crate::instance::{self, Instance, InstanceConfig, Kind, Status};
use crate::properties::PropertiesFile;
use crate::props_schema;
use crate::rbac::{PanelPerm, Perm};

// ---------------------------------------------------------------------------------------------
// CRUD

pub async fn list(State(app): State<Arc<App>>, actor: Actor) -> ApiResult<Json<Value>> {
    let v: Vec<Value> = app
        .instances
        .read()
        .iter()
        .filter_map(|(id, inst)| {
            let role = effective(&app, &actor, id)?;
            let mut s = inst.summary();
            s["role"] = json!(role);
            Some(s)
        })
        .collect();
    Ok(Json(json!(v)))
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(40).collect()
}

const EULA_TEXT: &str =
    "#By changing the setting below to TRUE you are indicating your agreement to our EULA (https://aka.ms/MinecraftEULA).\n";

fn write_eula(dir: &FsPath) -> std::io::Result<()> {
    let date = chrono::Local::now().format("%a %b %d %H:%M:%S %Z %Y");
    crate::fsutil::write_atomic(&dir.join("eula.txt"), format!("{EULA_TEXT}#{date} (accepted via mcrs-panel)\neula=true\n").as_bytes())
}

pub async fn create(State(app): State<Arc<App>>, actor: Actor, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    actor.require_panel(PanelPerm::CreateInstance)?;
    let name = str_field(&b, "name")?.trim().to_string();
    let kind = match b["kind"].as_str() {
        Some("java") => Kind::Java,
        Some("rust") => Kind::Rust,
        _ => return Err(bad("kind must be \"java\" or \"rust\"")),
    };
    let id = b["id"].as_str().map(str::to_string).unwrap_or_else(|| slugify(&name));
    if id.is_empty() {
        return Err(bad("could not derive an id from the name; give an id"));
    }
    if app.instance(&id).is_some() {
        return Err(conflict(format!("an instance with id {id} already exists")));
    }
    let dir = match b["dir"].as_str() {
        Some(d) => PathBuf::from(d),
        None => app.cfg.instances_dir(&app.data_dir).join(&id),
    };
    let adopt = b["adopt_existing"].as_bool().unwrap_or(false);
    if dir.exists() && !adopt && std::fs::read_dir(&dir).map(|mut r| r.next().is_some()).unwrap_or(true) {
        return Err(conflict(format!(
            "{} exists and is not empty (set adopt_existing to manage an existing server directory)",
            dir.display()
        )));
    }
    if app.instances.read().values().any(|i| i.cfg.read().dir == dir) {
        return Err(conflict("another instance already uses this directory"));
    }
    let mut cfg = InstanceConfig { id: id.clone(), name, kind, dir: dir.clone(), ..Default::default() };
    if let Some(v) = b["java_path"].as_str() {
        cfg.java_path = v.to_string();
    }
    if let Some(v) = b["xms_mb"].as_u64() {
        cfg.xms_mb = v as u32;
    }
    if let Some(v) = b["xmx_mb"].as_u64() {
        cfg.xmx_mb = v as u32;
    }
    if let Some(v) = b["binary"].as_str() {
        cfg.binary = v.to_string();
    }
    cfg.rpc_port = match b["rpc_port"].as_u64() {
        Some(p) if (1024..=65535).contains(&p) => p as u16,
        Some(_) => return Err(bad("rpc_port must be 1024-65535")),
        None => instance::allocate_rpc_port(&app).ok_or_else(|| conflict("no free management port in rpc-port-range"))?,
    };
    if app.instances.read().values().any(|i| i.cfg.read().rpc_port == cfg.rpc_port) {
        return Err(conflict("management port already used by another instance"));
    }
    // Java: the jar is copied into the instance so it is self-contained.
    // Rust: the official server.jar is the vanilla data source (`--vanilla`), copied in as well.
    let jar_src = match kind {
        Kind::Java => b["server_jar"].as_str(),
        Kind::Rust => b["vanilla_jar"].as_str().or(b["server_jar"].as_str()),
    }
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(PathBuf::from);
    let check_jar = |src: &PathBuf| -> ApiResult<()> {
        if !src.is_file() {
            return Err(bad(format!("server jar not found: {}", src.display())));
        }
        let mut head = [0u8; 4];
        std::fs::File::open(src).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| bad(format!("cannot read jar: {e}")))?;
        if &head != b"PK\x03\x04" {
            return Err(bad(format!("{} is not a jar (zip) file", src.display())));
        }
        Ok(())
    };
    match (kind, &jar_src) {
        (Kind::Java, None) => return Err(bad("server_jar (path to the official server.jar) is required for Java instances")),
        (Kind::Rust, None) if !dir.join("server.jar").is_file() && std::env::var_os("MCRS_VANILLA").is_none() => {
            return Err(bad("vanilla_jar is required: the path to your official 26.3 server.jar (mcrs reads the vanilla data from it)"));
        }
        (_, Some(src)) => check_jar(src)?,
        _ => {}
    }
    cfg.validate().map_err(bad)?;
    std::fs::create_dir_all(&dir).map_err(|e| bad(format!("cannot create {}: {e}", dir.display())))?;
    if let Some(src) = jar_src {
        let canon_src = src.canonicalize().unwrap_or(src.clone());
        let target = dir.join("server.jar");
        if canon_src != target.canonicalize().unwrap_or(target.clone()) {
            std::fs::copy(&src, &target).map_err(|e| internal(format!("copying the jar failed: {e}")))?;
        }
        if kind == Kind::Java {
            cfg.server_jar = "server.jar".into();
        } else {
            cfg.vanilla_jar = "server.jar".into();
        }
    }
    if b["accept_eula"].as_bool() == Some(true) {
        write_eula(&dir).map_err(internal)?;
    }
    // Initial server.properties (only keys the user chose; the server fills in the rest).
    let ppath = dir.join("server.properties");
    let mut props =
        std::fs::read(&ppath).map(|b| PropertiesFile::parse(&instance::decode_properties(&b))).unwrap_or_else(|_| PropertiesFile::new());
    if let Some(p) = b["server_port"].as_u64() {
        if !(1..=65535).contains(&p) {
            return Err(bad("server_port must be 1-65535"));
        }
        props.set("server-port", &p.to_string());
    }
    if let Some(o) = b["online_mode"].as_bool() {
        props.set("online-mode", if o { "true" } else { "false" });
    }
    if let Some(m) = b["motd"].as_str() {
        props_schema::validate("motd", m, 32).map_err(bad)?;
        props.set("motd", m);
    }
    crate::fsutil::write_atomic(&ppath, props.to_string_preserving().as_bytes()).map_err(internal)?;
    instance::ensure_management_config(&cfg).map_err(internal)?;
    instance::save_config(&app, &cfg)?;
    let inst = Arc::new(Instance::new(cfg.clone(), app.data_dir.join("console").join(&id)));
    app.instances.write().insert(id.clone(), inst.clone());
    actor.audit(&app, "instance.create", Some(&id), &cfg.name, json!({"kind": kind, "dir": dir, "adopt": adopt}), true);
    Ok(Json(inst.summary()))
}

pub async fn get_one(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let mut s = inst.summary();
    let cfg = inst.cfg.read().clone();
    s["config"] = json!(cfg);
    s["role"] = json!(effective(&app, &actor, &id));
    s["eula_accepted"] = json!(
        std::fs::read_to_string(cfg.dir.join("eula.txt"))
            .map(|t| PropertiesFile::parse(&t).get("eula").is_some_and(|v| v.eq_ignore_ascii_case("true")))
            .unwrap_or(false)
    );
    s["capabilities"] = json!(app.caps);
    s["features"] = features(&inst);
    if cfg.kind == Kind::Rust {
        s["resolved_binary"] = json!(cfg.binary_path());
        s["resolved_vanilla"] =
            if cfg.has_explicit_vanilla_arg() { json!("(--vanilla in engine arguments)") } else { json!(cfg.vanilla_path()) };
    }
    Ok(Json(s))
}

/// Addresses players join with: this machine, the local network and the internet.
pub async fn join_info(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let path = inst.cfg.read().properties_path();
    let props = std::fs::read_to_string(&path).map(|t| PropertiesFile::parse(&t)).unwrap_or_else(|_| PropertiesFile::parse(""));
    let port = props.get("server-port").and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p != 0).unwrap_or(25565);
    let bind = props.get("server-ip").map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let bind_ip = bind.as_deref().and_then(|b| b.parse::<std::net::IpAddr>().ok());
    let loopback_only = bind_ip.is_some_and(|ip| ip.is_loopback());
    let local: Vec<String> = match (&bind, bind_ip) {
        // bound to one address: only that one is reachable
        (Some(_), Some(ip)) if !ip.is_unspecified() => {
            if loopback_only {
                vec![]
            } else {
                vec![crate::join::address(&ip.to_string(), port)]
            }
        }
        _ => crate::join::local_ipv4().iter().map(|ip| crate::join::address(&ip.to_string(), port)).collect(),
    };
    let public = if loopback_only {
        json!({"address": null, "error": "server-ip is a loopback address: only this machine can join"})
    } else {
        match crate::join::public_ipv4(&app.http).await {
            Ok(ip) => json!({"address": crate::join::address(&ip.to_string(), port), "error": null}),
            Err(e) => json!({"address": null, "error": e}),
        }
    };
    Ok(Json(json!({
        "port": port,
        "server_ip": bind,
        "this_machine": crate::join::address("localhost", port),
        "local": local,
        "public": public,
    })))
}

/// What this instance supports, so the UI can label unavailable features honestly.
fn features(inst: &Instance) -> Value {
    let kind = inst.cfg.read().kind;
    let ext = inst.rt.lock().extensions;
    let rust = kind == Kind::Rust;
    let ext_state = |name: &str| -> Value {
        if !rust {
            json!({"supported": false, "reason": format!("{name} is not supported by the official server")})
        } else if ext == Some(false) {
            json!({"supported": false, "reason": "this mcrs build does not answer mcrs:* extension methods"})
        } else {
            json!({"supported": true, "reason": if ext.is_none() { Value::from("will be confirmed when the server is running") } else { Value::Null }})
        }
    };
    json!({
        "pregen": ext_state("Chunk pre-generation"),
        "extended_metrics": ext_state("Extended metrics (chunks, entities, chunk-gen rate, network)"),
        "mcrs_toml": if rust { json!({"supported": true}) } else { json!({"supported": false, "reason": "mcrs.toml only applies to the mcrs (Rust) server"}) },
        "tps": if rust { json!({"supported": true, "source": "mcrs:metrics"}) } else { json!({"supported": true, "source": "vanilla `tick query` console command (probe interval configurable; 0 disables)"}) },
    })
}

pub async fn update(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    let mut cfg = serde_json::to_value(&*inst.cfg.read()).map_err(internal)?;
    for (k, v) in &b {
        if ["id", "kind"].contains(&k.as_str()) {
            return Err(bad(format!("{k} cannot be changed")));
        }
        if k == "dir" && inst.is_alive() {
            return Err(conflict("stop the instance before moving its directory"));
        }
        if cfg.get(k).is_none() {
            return Err(bad(format!("unknown field {k}")));
        }
        cfg[k] = v.clone();
    }
    let new: InstanceConfig = serde_json::from_value(cfg).map_err(|e| bad(format!("invalid config: {e}")))?;
    new.validate().map_err(bad)?;
    if new.rpc_port != inst.cfg.read().rpc_port
        && app.instances.read().values().any(|i| i.id() != id && i.cfg.read().rpc_port == new.rpc_port)
    {
        return Err(conflict("management port already used by another instance"));
    }
    instance::save_config(&app, &new)?;
    *inst.cfg.write() = new;
    actor.audit(&app, "instance.update", Some(&id), "", Value::Object(b), true);
    app.emit(Some(&id), "status", inst.summary());
    get_one(State(app), actor, Path(id)).await
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    delete_files: Option<bool>,
    delete_backups: Option<bool>,
    confirm: Option<String>,
}

pub async fn remove(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    if q.confirm.as_deref() != Some(id.as_str()) {
        return Err(bad("confirm must equal the instance id"));
    }
    let _g = inst.op.lock().await;
    if inst.is_alive() {
        return Err(conflict("stop the instance first"));
    }
    let dir = inst.cfg.read().dir.clone();
    app.instances.write().remove(&id);
    app.db.with(|c| {
        c.execute("DELETE FROM instances WHERE id=?1", [&id])?;
        c.execute("DELETE FROM jobs WHERE instance_id=?1", [&id])?;
        c.execute("DELETE FROM instance_access WHERE instance_id=?1", [&id])
    })?;
    let mut removed_files = false;
    if q.delete_files == Some(true) {
        let d = dir.clone();
        tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&d))
            .await
            .map_err(internal)?
            .map_err(|e| internal(format!("deleting files failed: {e}")))?;
        removed_files = true;
    }
    if q.delete_backups == Some(true) {
        for b in crate::backup::list(&app, &id) {
            let _ = crate::backup::delete(&app, &b);
        }
    }
    actor.audit(&app, "instance.delete", Some(&id), "", json!({"delete_files": removed_files, "dir": dir}), true);
    Ok(Json(json!({"ok": true, "files_deleted": removed_files})))
}

pub async fn accept_eula(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if b["accept"].as_bool() != Some(true) {
        return Err(bad("set accept: true to agree to the Minecraft EULA (https://aka.ms/MinecraftEULA)"));
    }
    write_eula(&inst.cfg.read().dir).map_err(internal)?;
    actor.audit(&app, "instance.eula", Some(&id), "", json!({}), true);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------------------------
// Lifecycle

pub async fn start(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Control)?;
    let _g = inst.op.lock().await;
    let r = instance::start(&app, &inst).await;
    actor.audit(&app, "instance.start", Some(&id), "", json!({"error": r.as_ref().err()}), r.is_ok());
    if let Err(e) = &r {
        inst.rt.lock().last_error = Some(e.clone());
    }
    r.map_err(conflict)?;
    Ok(Json(inst.summary()))
}

pub async fn stop(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Control)?;
    // Run detached: a client that disconnects mid-operation (tab closed, navigation) must not abort it.
    let r = {
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move {
            let _g = inst2.op.lock().await;
            instance::stop(&app2, &inst2).await
        })
        .await
        .unwrap_or_else(|e| Err(format!("stop task failed: {e}")))
    };
    actor.audit(&app, "instance.stop", Some(&id), "", json!({"result": r}), r.is_ok());
    let msg = r.map_err(conflict)?;
    Ok(Json(json!({"result": msg, "instance": inst.summary()})))
}

pub async fn restart(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Control)?;
    // Run detached: if the client disconnects between the stop and the start (tab closed, navigation),
    // the request future is dropped and the server would stay down.
    let r = {
        let (app2, inst2) = (app.clone(), inst.clone());
        tokio::spawn(async move {
            let _g = inst2.op.lock().await;
            instance::restart(&app2, &inst2).await
        })
        .await
        .unwrap_or_else(|e| Err(format!("restart task failed: {e}")))
    };
    actor.audit(&app, "instance.restart", Some(&id), "", json!({"result": r}), r.is_ok());
    let msg = r.map_err(conflict)?;
    Ok(Json(json!({"result": msg, "instance": inst.summary()})))
}

pub async fn kill(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Control)?;
    // Deliberately not waiting for `op`: kill must work even while a stop is hanging.
    let r = instance::kill(&app, &inst).await;
    actor.audit(&app, "instance.kill", Some(&id), "", json!({"error": r.as_ref().err()}), r.is_ok());
    r.map_err(conflict)?;
    Ok(Json(inst.summary()))
}

// ---------------------------------------------------------------------------------------------
// Console

#[derive(Deserialize)]
pub struct ConsoleQuery {
    after: Option<u64>,
    limit: Option<usize>,
}

pub async fn console(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<ConsoleQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    Ok(Json(json!(inst.console.backlog(q.after.unwrap_or(0), q.limit.unwrap_or(1000).min(crate::console::RING_LINES)))))
}

pub async fn command(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Console)?;
    let cmd = str_field(&b, "command")?.trim().trim_start_matches('/').to_string();
    super::validate_command(&cmd).map_err(bad)?;
    inst.console.push("cmd", &format!("> {cmd}  ({})", actor.user.username), false);
    let r = inst.send_stdin(&cmd).await;
    actor.audit(&app, "instance.command", Some(&id), &cmd, json!({}), r.is_ok());
    r.map_err(conflict)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn system_message(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Console)?;
    let msg = str_field(&b, "message")?;
    if msg.is_empty() || msg.len() > 1000 {
        return Err(bad("message must be 1-1000 characters"));
    }
    let c = inst.rpc_client().ok_or_else(|| unavailable("management connection not available (is the server running?)"))?;
    let r = c
        .call1(
            "minecraft:server/system_message",
            "message",
            json!({"message": {"literal": msg}, "overlay": b["overlay"].as_bool().unwrap_or(false)}),
        )
        .await;
    actor.audit(&app, "instance.system_message", Some(&id), msg, json!({}), r.is_ok());
    Ok(Json(json!({"sent": r?})))
}

pub async fn metrics(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<RangeQuery>,
) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::View)?;
    let (from, to) = range_of(&q);
    Ok(Json(crate::metrics::query(&app.db, &id, from, to, q.tier, q.points.unwrap_or(1500).clamp(10, 5000))))
}

// ---------------------------------------------------------------------------------------------
// Logs and diagnostics

fn log_sources(inst: &Instance) -> Vec<(&'static str, PathBuf)> {
    vec![("server", inst.cfg.read().dir.join("logs")), ("panel", inst.console.log_dir().to_path_buf())]
}

fn list_log_files(dir: &FsPath) -> Vec<(String, u64, i64)> {
    let mut v: Vec<(String, u64, i64)> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if !(n.ends_with(".log") || n.ends_with(".log.gz") || n.ends_with(".txt")) {
                        return None;
                    }
                    let m = e.metadata().ok()?;
                    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
                    Some((n, m.len(), t))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|x| std::cmp::Reverse(x.2));
    v
}

pub async fn logs(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let mut out = Vec::new();
    for (src, dir) in log_sources(&inst) {
        for (name, size, modified) in list_log_files(&dir) {
            out.push(json!({"source": src, "name": name, "size": size, "modified": modified}));
        }
    }
    Ok(Json(json!(out)))
}

const MAX_LOG_READ: u64 = 32 << 20;

fn read_log(path: &FsPath) -> std::io::Result<String> {
    let f = crate::fsutil::open_read_nofollow(path)?;
    let mut buf = Vec::new();
    if path.to_string_lossy().ends_with(".gz") {
        flate2::read::MultiGzDecoder::new(f).take(MAX_LOG_READ).read_to_end(&mut buf)?;
    } else {
        let len = f.metadata()?.len();
        let mut f = f;
        if len > MAX_LOG_READ {
            use std::io::Seek;
            f.seek(std::io::SeekFrom::Start(len - MAX_LOG_READ))?;
        }
        f.take(MAX_LOG_READ).read_to_end(&mut buf)?;
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn resolve_log(inst: &Instance, source: &str, name: &str) -> ApiResult<PathBuf> {
    let dir =
        log_sources(inst).into_iter().find(|(s, _)| *s == source).map(|x| x.1).ok_or_else(|| bad("source must be server or panel"))?;
    if crate::fsutil::normalize(name).map(|p| p.len()) != Ok(1) {
        return Err(bad("invalid log name"));
    }
    let p = crate::fsutil::resolve(&dir, name)?;
    if !p.is_file() {
        return Err(not_found("no such log file"));
    }
    Ok(p)
}

#[derive(Deserialize)]
pub struct LogFileQuery {
    source: String,
    name: String,
    tail: Option<usize>,
    /// live tail: return only lines after this byte offset (plain files; from `next_offset`)
    offset: Option<u64>,
    /// minimum level: trace|debug|info|warn|error (lines without a level are kept)
    level: Option<String>,
    /// case-insensitive substring filter
    q: Option<String>,
    /// time range on the line timestamp, `HH:MM[:SS]` (latest.log) or a `YYYY-MM-DD HH:MM` prefix (debug.log)
    from: Option<String>,
    to: Option<String>,
}

fn level_rank(s: &str) -> Option<u8> {
    Some(match s.to_ascii_uppercase().as_str() {
        "TRACE" => 0,
        "DEBUG" => 1,
        "INFO" => 2,
        "WARN" | "WARNING" => 3,
        "ERROR" | "FATAL" => 4,
        _ => return None,
    })
}

/// Level and timestamp of a vanilla (`[HH:MM:SS] [t/LEVEL]:`) or debug.log line.
fn line_meta(l: &str) -> (Option<u8>, Option<&str>) {
    if !l.starts_with('[') {
        return (None, None);
    }
    let ts = l[1..].split(']').next();
    let lvl = l.find("]: ").or_else(|| l.find("] [")).and_then(|_| {
        // the `/LEVEL]` part of `[thread/LEVEL]`
        let i = l.find("/")?;
        let rest = &l[i + 1..];
        let end = rest.find(']')?;
        level_rank(&rest[..end])
    });
    (lvl, ts)
}

/// Lines kept by the level / text / time filters.
pub fn filter_log_lines<'a>(
    lines: impl Iterator<Item = &'a str>,
    level: Option<u8>,
    q: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
) -> Vec<&'a str> {
    let q = q.map(str::to_lowercase).filter(|s| !s.is_empty());
    let mut keep_cont = true; // continuation lines (stack traces) follow their head line
    lines
        .filter(|l| {
            let (lv, ts) = line_meta(l);
            if ts.is_none() {
                return keep_cont && q.as_ref().is_none_or(|q| l.to_lowercase().contains(q));
            }
            let mut ok = level.is_none_or(|min| lv.is_none_or(|x| x >= min));
            if let (Some(f), Some(t)) = (from, ts) {
                ok &= t >= f;
            }
            if let (Some(to), Some(t)) = (to, ts) {
                ok &= t[..to.len().min(t.len())] <= *to;
            }
            keep_cont = ok;
            ok && q.as_ref().is_none_or(|q| l.to_lowercase().contains(q))
        })
        .collect()
}

pub async fn log_file(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<LogFileQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let p = resolve_log(&inst, &q.source, &q.name)?;
    let level = match q.level.as_deref().filter(|s| !s.is_empty()) {
        Some(l) => Some(level_rank(l).ok_or_else(|| bad("level must be trace, debug, info, warn or error"))?),
        None => None,
    };
    if q.q.as_ref().is_some_and(|s| s.len() > 500) {
        return Err(bad("q must be at most 500 characters"));
    }
    let gz = q.name.ends_with(".gz");
    let offset = q.offset.filter(|_| !gz);
    let (text, size, reset) = tokio::task::spawn_blocking(move || -> std::io::Result<(String, u64, bool)> {
        match offset {
            Some(off) => {
                use std::io::{Read, Seek};
                let mut f = crate::fsutil::open_read_nofollow(&p)?;
                let size = f.metadata()?.len();
                // the file was rotated/truncated: start over
                let (start, reset) = if off > size { (0, true) } else { (off, false) };
                let start = start.max(size.saturating_sub(4 << 20));
                f.seek(std::io::SeekFrom::Start(start))?;
                let mut buf = Vec::new();
                f.take(size - start).read_to_end(&mut buf)?;
                // only complete lines; the rest comes next time
                let cut = buf.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
                buf.truncate(cut);
                Ok((String::from_utf8_lossy(&buf).into_owned(), start + cut as u64, reset))
            }
            None => {
                let size = std::fs::metadata(&p)?.len();
                Ok((read_log(&p)?, size, false))
            }
        }
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    let all: Vec<&str> = text.lines().collect();
    let filtered = level.is_some() || q.q.is_some() || q.from.is_some() || q.to.is_some();
    let lines = if filtered {
        filter_log_lines(all.iter().copied(), level, q.q.as_deref(), q.from.as_deref(), q.to.as_deref())
    } else {
        all.clone()
    };
    let tail = q.tail.unwrap_or(5000).min(100_000);
    let start = lines.len().saturating_sub(tail);
    Ok(Json(json!({
        "name": q.name, "total_lines": all.len(), "matched_lines": lines.len(), "truncated": start > 0,
        "lines": &lines[start..], "next_offset": if gz { Value::Null } else { json!(size) }, "reset": reset,
    })))
}

/// Raw download of one log file (viewer: the same data the viewer can already read).
pub async fn log_download(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<LogFileQuery>,
) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let p = resolve_log(&inst, &q.source, &q.name)?;
    let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        let f = crate::fsutil::open_read_nofollow(&p)?;
        let mut v = Vec::new();
        f.take(512 << 20).read_to_end(&mut v)?;
        Ok(v)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    let ctype = if q.name.ends_with(".gz") { "application/gzip" } else { "text/plain; charset=utf-8" };
    let fname: String = format!("{id}-{}", q.name).chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
    Ok(([(header::CONTENT_TYPE, ctype.to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{fname}\""))], bytes)
        .into_response())
}

/// One-click diagnostic bundle (admin, audited). docs/logging.md.
pub async fn diagnostic_bundle(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    let cfg = inst.cfg.read().clone();
    let mut info = json!({
        "generated_at": chrono::Local::now().to_rfc3339(),
        "panel": {"version": env!("CARGO_PKG_VERSION"), "commit": crate::panel_log::COMMIT},
        "instance": inst.summary(),
        "last_exit": inst.rt.lock().last_exit,
        "system": crate::diag_bundle::system_info(&cfg.dir),
    });
    let now = crate::db::now();
    info["metrics_last_15min"] = crate::metrics::query(&app.db, &id, now - 900, now, None, 30);
    info["game_metrics_now"] = serde_json::to_value(&*inst.game.lock()).unwrap_or(Value::Null);
    if cfg.kind == Kind::Rust {
        let bin = cfg.binary_path();
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::process::Command::new(&bin).arg("--version").kill_on_drop(true).output(),
        )
        .await;
        info["server_version"] = match r {
            Ok(Ok(o)) if o.status.success() => json!(String::from_utf8_lossy(&o.stdout).trim()),
            Ok(Ok(o)) => json!(format!("{} --version failed: {}", bin.display(), o.status)),
            Ok(Err(e)) => json!(format!("cannot run {}: {e}", bin.display())),
            Err(_) => json!("timed out"),
        };
    } else {
        info["server_version"] = json!(format!("official server, jar {}", cfg.server_jar));
    }
    let input = crate::diag_bundle::BundleInput {
        instance_id: id.clone(),
        instance_dir: cfg.dir.clone(),
        console_dir: inst.console.log_dir().to_path_buf(),
        panel_log_dir: Some(app.data_dir.join("logs")),
        info,
        extra_secrets: Vec::new(),
    };
    let r = tokio::task::spawn_blocking(move || crate::diag_bundle::build(&input)).await.map_err(internal)?;
    let (bytes, manifest) = match r {
        Ok(v) => v,
        Err(e) => {
            actor.audit(&app, "instance.diagnostics_bundle", Some(&id), "", json!({"error": e.to_string()}), false);
            tracing::error!("{id}: diagnostic bundle failed: {e}");
            return Err(internal(e));
        }
    };
    actor.audit(&app, "instance.diagnostics_bundle", Some(&id), "", json!({"bytes": bytes.len(), "files": manifest.len()}), true);
    tracing::info!("{id}: diagnostic bundle downloaded by {} ({} bytes, {} files)", actor.user.username, bytes.len(), manifest.len());
    let fname = format!("mcrs-diagnostics-{id}-{}.zip", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    let fname: String = fname.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
    Ok((
        [(header::CONTENT_TYPE, "application/zip".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{fname}\""))],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    regex: Option<bool>,
    case: Option<bool>,
    limit: Option<usize>,
}

pub async fn log_search(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    if q.q.is_empty() || q.q.len() > 500 {
        return Err(bad("query must be 1-500 characters"));
    }
    let case = q.case.unwrap_or(false);
    let pattern = if q.regex.unwrap_or(false) { q.q.clone() } else { regex::escape(&q.q) };
    let re = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| bad(format!("invalid regex: {e}")))?;
    let limit = q.limit.unwrap_or(500).min(5000);
    let sources = log_sources(&inst);
    let res = tokio::task::spawn_blocking(move || {
        let mut hits = Vec::new();
        let mut scanned = 0usize;
        'outer: for (src, dir) in sources {
            for (name, _, _) in list_log_files(&dir) {
                if scanned >= 64 {
                    break 'outer;
                }
                scanned += 1;
                let Ok(text) = read_log(&dir.join(&name)) else { continue };
                for (i, line) in text.lines().enumerate() {
                    if re.is_match(line) {
                        hits.push(json!({"source": src, "file": name, "line": i + 1, "text": line.chars().take(2000).collect::<String>()}));
                        if hits.len() >= limit {
                            break 'outer;
                        }
                    }
                }
            }
        }
        (hits, scanned)
    })
    .await
    .map_err(internal)?;
    Ok(Json(json!({"results": res.0, "files_scanned": res.1, "limited": res.0.len() >= limit})))
}

pub async fn diagnostics(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let mut lines = inst.console.tail_text(3000);
    let dir = inst.cfg.read().dir.clone();
    let d2 = dir.clone();
    let latest = tokio::task::spawn_blocking(move || read_log(&d2.join("logs/latest.log")).ok()).await.map_err(internal)?;
    if let Some(t) = latest {
        let v: Vec<&str> = t.lines().collect();
        lines.extend(v[v.len().saturating_sub(5000)..].iter().map(|s| s.to_string()));
    }
    let findings = crate::diagnostics::diagnose_lines(&lines);
    let reports = crate::diagnostics::crash_reports(&dir);
    Ok(Json(json!({"findings": findings, "crash_reports": reports, "last_exit": inst.rt.lock().last_exit})))
}

pub async fn crash_report(State(app): State<Arc<App>>, actor: Actor, Path((id, name)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    if crate::fsutil::normalize(&name).map(|p| p.len()) != Ok(1) {
        return Err(bad("invalid name"));
    }
    let p = crate::fsutil::resolve(&inst.cfg.read().dir.join("crash-reports"), &name)?;
    let text = tokio::task::spawn_blocking(move || read_log(&p)).await.map_err(internal)?.map_err(|_| not_found("no such crash report"))?;
    Ok(Json(json!({"name": name, "text": text})))
}

// ---------------------------------------------------------------------------------------------
// server.properties

fn max_view(inst: &Instance) -> i64 {
    let cfg = inst.cfg.read();
    if cfg.kind == Kind::Java {
        return 32;
    }
    std::fs::read_to_string(cfg.dir.join("mcrs.toml"))
        .ok()
        .and_then(|t| crate::mcrs_toml::parse(&t).ok())
        .and_then(|d| crate::mcrs_toml::get(&d, "limits.view-distance-cap"))
        .and_then(|v| v.as_i64())
        .unwrap_or(32)
        .clamp(2, 64)
}

fn read_props(inst: &Instance) -> (bool, String) {
    match std::fs::read(inst.cfg.read().properties_path()) {
        Ok(b) => (true, instance::decode_properties(&b)),
        Err(_) => (false, String::new()),
    }
}

pub async fn properties(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let (exists, text) = read_props(&inst);
    let p = PropertiesFile::parse(&text);
    let can_manage = effective(&app, &actor, &id).is_some_and(|r| crate::rbac::role_allows(r, Perm::Manage));
    let entries: Vec<Value> = p
        .entries()
        .into_iter()
        .map(|(k, v)| {
            let secret = props_schema::find(&k).is_some_and(|d| matches!(d.kind, props_schema::Kind::Password | props_schema::Kind::Secret40));
            json!({"key": k, "value": if secret && !can_manage { Value::from("********") } else { Value::from(v) }, "known": props_schema::find(&k).is_some()})
        })
        .collect();
    let managed = inst.cfg.read().manage_rpc;
    Ok(Json(json!({
        "exists": exists,
        "entries": entries,
        "schema": props_schema::PROPERTIES,
        "running": inst.status() == Status::Running,
        "rpc_connected": inst.rpc_client().is_some(),
        "max_view_distance": max_view(&inst),
        "kind": inst.cfg.read().kind,
        "effects": props_schema::PROPERTIES.iter().map(|d| (d.key, props_schema::effect(d))).collect::<std::collections::BTreeMap<_, _>>(),
        "mcrs_notes": props_schema::PROPERTIES.iter().filter_map(|d| props_schema::mcrs_note(d.key).map(|n| (d.key, n))).collect::<std::collections::BTreeMap<_, _>>(),
        "managed_keys": if managed { json!(["management-server-enabled", "management-server-host", "management-server-port", "management-server-secret", "management-server-tls-enabled"]) } else { json!([]) },
    })))
}

struct PropPlan {
    new_text: String,
    errors: Map<String, Value>,
    changed: Vec<(String, Option<String>)>,
    diff: Vec<crate::diff::DiffLine>,
}

fn plan_properties(inst: &Instance, body: &Value) -> ApiResult<PropPlan> {
    let changes = body["changes"].as_object().ok_or_else(|| bad("changes (object of key → string value or null to remove) is required"))?;
    if changes.len() > 500 {
        return Err(bad("too many changes"));
    }
    let (_, text) = read_props(inst);
    let mut p = PropertiesFile::parse(&text);
    let maxv = max_view(inst);
    let mut errors = Map::new();
    let mut changed = Vec::new();
    for (k, v) in changes {
        if k.is_empty() || k.len() > 256 || k.contains(['\n', '\r', '\0']) {
            errors.insert(k.clone(), json!("invalid key"));
            continue;
        }
        match v {
            Value::Null => {
                if p.remove(k) {
                    changed.push((k.clone(), None));
                }
            }
            v => {
                let s = match v {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => {
                        errors.insert(k.clone(), json!("value must be a string"));
                        continue;
                    }
                };
                if let Err(e) = props_schema::validate(k, &s, maxv) {
                    errors.insert(k.clone(), json!(e));
                    continue;
                }
                if p.get(k) != Some(s.as_str()) {
                    p.set(k, &s);
                    changed.push((k.clone(), Some(s)));
                }
            }
        }
    }
    let new_text = p.to_string_preserving();
    let diff = crate::diff::compact(&crate::diff::diff_lines(&text, &new_text), 2);
    Ok(PropPlan { new_text, errors, changed, diff })
}

pub async fn preview_properties(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let plan = plan_properties(&inst, &b)?;
    let live: Vec<&str> = plan
        .changed
        .iter()
        .filter_map(|(k, v)| v.as_ref().and(props_schema::find(k)).and_then(|d| d.rpc_set).map(|_| k.as_str()))
        .collect();
    Ok(Json(
        json!({"errors": plan.errors, "diff": plan.diff, "changed": plan.changed.iter().map(|c| &c.0).collect::<Vec<_>>(), "live_applicable": live}),
    ))
}

fn rpc_value(key: &str, v: &str) -> Value {
    let def = props_schema::find(key);
    match def.map(|d| d.kind) {
        Some(props_schema::Kind::Bool) => json!(v.eq_ignore_ascii_case("true")),
        Some(props_schema::Kind::Int { .. }) => v.parse::<i64>().map(Value::from).unwrap_or(Value::Null),
        Some(props_schema::Kind::Enum { values, numeric_ids: true }) => match v.parse::<usize>() {
            Ok(i) => json!(values.get(i).copied().unwrap_or(v)),
            Err(_) => json!(v),
        },
        _ => json!(v),
    }
}

pub async fn save_properties(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let plan = plan_properties(&inst, &b)?;
    if !plan.errors.is_empty() {
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "validation", serde_json::to_string(&plan.errors).unwrap_or_default()));
    }
    let path = inst.cfg.read().properties_path();
    crate::fsutil::write_atomic(&path, plan.new_text.as_bytes()).map_err(internal)?;
    let mut live = Map::new();
    let mut restart_required = Vec::new();
    let mut new_world_only = Vec::new();
    let client = inst.rpc_client().filter(|_| inst.status() == Status::Running);
    for (k, v) in &plan.changed {
        let def = props_schema::find(k);
        let setter = def.and_then(|d| d.rpc_set);
        match (&client, setter, v, b["apply_live"].as_bool().unwrap_or(true)) {
            (Some(c), Some((method, param)), Some(v), true) => {
                let r = c.call1(method, param, rpc_value(k, v)).await;
                if r.is_err() && inst.is_alive() {
                    // The file has the new value but the running server rejected it.
                    restart_required.push(k.clone());
                }
                live.insert(
                    k.clone(),
                    match r {
                        Ok(x) => json!({"ok": true, "result": x}),
                        Err(e) => json!({"ok": false, "error": e.to_string()}),
                    },
                );
            }
            _ => {
                if inst.is_alive() {
                    if def.is_some_and(|d| props_schema::effect(d) == props_schema::Effect::NewWorld) {
                        new_world_only.push(k.clone());
                    } else {
                        restart_required.push(k.clone());
                    }
                }
            }
        }
    }
    // The server rewrites server.properties itself after every live change (vanilla
    // `Settings.store`, sorted, comments dropped); put the comment-preserving text back. The values
    // are identical, the running server does not re-read the file.
    if !live.is_empty() && live.values().all(|v| v["ok"] == true) {
        // The server stores the file shortly after answering; keep watching for a moment.
        let mut quiet = 0;
        for _ in 0..30 {
            if std::fs::read(&path).map(|cur| cur != plan.new_text.as_bytes()).unwrap_or(false) {
                let _ = crate::fsutil::write_atomic(&path, plan.new_text.as_bytes());
                quiet = 0;
            } else {
                quiet += 1;
                if quiet >= 4 {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    let audit_changes: Map<String, Value> = plan.changed.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    actor.audit(&app, "instance.properties", Some(&id), "", json!({"changes": audit_changes, "live": live}), true);
    Ok(Json(
        json!({"ok": true, "diff": plan.diff, "applied_live": live, "restart_required": restart_required, "new_world_only": new_world_only}),
    ))
}

// ---------------------------------------------------------------------------------------------
// mcrs.toml

fn require_rust(inst: &Instance) -> ApiResult<()> {
    if inst.cfg.read().kind != Kind::Rust {
        return Err(unsupported("mcrs.toml only applies to the mcrs (Rust) server, not the official server"));
    }
    Ok(())
}

pub async fn mcrs_toml(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    require_rust(&inst)?;
    let p = inst.cfg.read().dir.join("mcrs.toml");
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let doc = crate::mcrs_toml::parse(&text);
    let values: Map<String, Value> = match &doc {
        Ok(d) => crate::mcrs_toml::KEYS.iter().filter_map(|k| crate::mcrs_toml::get(d, k.key).map(|v| (k.key.to_string(), v))).collect(),
        Err(_) => Map::new(),
    };
    Ok(Json(json!({"exists": p.exists(), "text": text, "parse_error": doc.err(), "values": values, "schema": crate::mcrs_toml::KEYS})))
}

/// (old text, new text, validation errors)
type TomlPlan = (String, String, Vec<(String, String)>);

fn plan_toml(inst: &Instance, b: &Value) -> ApiResult<TomlPlan> {
    let p = inst.cfg.read().dir.join("mcrs.toml");
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    if let Some(raw) = b["text"].as_str() {
        let doc = crate::mcrs_toml::parse(raw).map_err(bad)?;
        let errs: Vec<(String, String)> = crate::mcrs_toml::KEYS
            .iter()
            .filter_map(|k| {
                crate::mcrs_toml::get(&doc, k.key).and_then(|v| crate::mcrs_toml::validate(k.key, &v).err().map(|e| (k.key.to_string(), e)))
            })
            .collect();
        return Ok((old, raw.to_string(), errs));
    }
    let changes = b["changes"].as_object().ok_or_else(|| bad("changes or text is required"))?;
    let mut doc = crate::mcrs_toml::parse(&old).map_err(bad)?;
    match crate::mcrs_toml::apply(&mut doc, changes) {
        Ok(()) => Ok((old, doc.to_string(), Vec::new())),
        Err(errs) => Ok((old.clone(), old, errs)),
    }
}

pub async fn preview_mcrs_toml(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    require_rust(&inst)?;
    let (old, new, errs) = plan_toml(&inst, &b)?;
    let errors: Map<String, Value> = errs.into_iter().map(|(k, e)| (k, json!(e))).collect();
    Ok(Json(json!({"errors": errors, "diff": crate::diff::compact(&crate::diff::diff_lines(&old, &new), 2)})))
}

pub async fn save_mcrs_toml(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    require_rust(&inst)?;
    let (old, new, errs) = plan_toml(&inst, &b)?;
    if !errs.is_empty() {
        let errors: Map<String, Value> = errs.into_iter().map(|(k, e)| (k, json!(e))).collect();
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "validation", Value::Object(errors).to_string()));
    }
    let p = inst.cfg.read().dir.join("mcrs.toml");
    crate::fsutil::write_atomic(&p, new.as_bytes()).map_err(internal)?;
    let diff = crate::diff::compact(&crate::diff::diff_lines(&old, &new), 2);
    actor.audit(&app, "instance.mcrs_toml", Some(&id), "", json!({"diff": diff}), true);
    Ok(Json(json!({"ok": true, "diff": diff, "restart_required": inst.is_alive()})))
}

// ---------------------------------------------------------------------------------------------
// Game rules

fn active_world_dir(inst: &Instance) -> PathBuf {
    let (_, text) = read_props(inst);
    let name = PropertiesFile::parse(&text)
        .get("level-name")
        .filter(|n| props_schema::validate_level_name(n).is_ok())
        .unwrap_or("world")
        .to_string();
    inst.cfg.read().dir.join(name)
}

pub async fn gamerules(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    if let Some(c) = inst.rpc_client().filter(|_| inst.status() == Status::Running) {
        let rules = c.call("minecraft:gamerules", Value::Null).await?;
        return Ok(Json(json!({"source": "management protocol (live)", "rules": rules, "schema": crate::gamerules::GAME_RULES})));
    }
    let f = active_world_dir(&inst).join("data/minecraft/game_rules.dat");
    if !f.is_file() {
        return Ok(Json(json!({"source": "none", "rules": [], "schema": crate::gamerules::GAME_RULES,
            "note": "the world has not been created yet (game rules are stored in <world>/data/minecraft/game_rules.dat after first start)"})));
    }
    let root = crate::world::read_nbt_file(&f, 4 << 20).map_err(|e| internal(format!("game_rules.dat: {e}")))?;
    let data = root.get("data").and_then(|t| t.as_compound()).cloned().unwrap_or_default();
    let rules: Vec<Value> = data
        .iter()
        .map(|(k, t)| {
            let def = crate::gamerules::find(k);
            let v = match (def.map(|d| d.kind), t) {
                (Some(crate::gamerules::RuleKind::Bool { .. }), mc_nbt::Tag::Byte(b)) => json!(*b != 0),
                (_, t) => t.as_i64().map(Value::from).unwrap_or(Value::Null),
            };
            let ty = match def.map(|d| d.kind) {
                Some(crate::gamerules::RuleKind::Bool { .. }) => "boolean",
                _ => "integer",
            };
            json!({"key": k, "type": ty, "value": v})
        })
        .collect();
    Ok(Json(json!({"source": "game_rules.dat (server stopped)", "rules": rules, "schema": crate::gamerules::GAME_RULES})))
}

pub async fn set_gamerule(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let key = str_field(&b, "key")?.to_string();
    let value = b["value"].clone();
    crate::gamerules::validate(&key, &value).map_err(bad)?;
    let full = if key.contains(':') { key.clone() } else { format!("minecraft:{key}") };
    if let Some(c) = inst.rpc_client().filter(|_| inst.status() == Status::Running) {
        let r = c.call1("minecraft:gamerules/update", "gamerule", json!({"key": full, "value": value})).await;
        actor.audit(&app, "instance.gamerule", Some(&id), &full, json!({"value": value, "live": true}), r.is_ok());
        return Ok(Json(json!({"ok": true, "live": true, "result": r?})));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping; try again when it is running or stopped"));
    }
    let f = active_world_dir(&inst).join("data/minecraft/game_rules.dat");
    let mut root = crate::world::read_nbt_file(&f, 4 << 20)
        .map_err(|_| conflict("start the server once to create the world before editing game rules offline"))?;
    let data = root.entry("data".to_string()).or_insert_with(|| mc_nbt::Tag::Compound(mc_nbt::Compound::new()));
    let data = data.as_compound_mut().ok_or_else(|| internal("game_rules.dat: data is not a compound"))?;
    let tag = match value {
        Value::Bool(b) => mc_nbt::Tag::Byte(b as i8),
        v => mc_nbt::Tag::Int(v.as_i64().unwrap_or(0) as i32),
    };
    data.insert(full.clone(), tag);
    let _ = std::fs::copy(&f, f.with_extension("dat_old"));
    crate::world::write_nbt_file_gz(&f, &root).map_err(internal)?;
    actor.audit(&app, "instance.gamerule", Some(&id), &full, json!({"value": b["value"], "live": false}), true);
    Ok(Json(json!({"ok": true, "live": false})))
}

// ---------------------------------------------------------------------------------------------
// Configuration profiles

const PROFILE_FORMAT: &str = "mcrs-panel-profile/1";
const SECRET_KEYS: &[&str] = &["management-server-secret", "rcon.password", "management-server-tls-keystore-password"];
const PROFILE_FIELDS: &[&str] = &[
    "java_path",
    "xms_mb",
    "xmx_mb",
    "jvm_args",
    "engine_args",
    "server_args",
    "env",
    "auto_start",
    "auto_restart",
    "restart_backoff_initial_secs",
    "restart_backoff_max_secs",
    "max_consecutive_restarts",
    "stop_timeout_secs",
    "term_timeout_secs",
    "nice",
    "cpu_affinity",
    "memory_limit_mb",
    "cpu_quota_percent",
    "tps_probe_secs",
    "alerts",
    "backup",
];

pub async fn export_profile(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let cfg = serde_json::to_value(&*inst.cfg.read()).map_err(internal)?;
    let fields: Map<String, Value> = PROFILE_FIELDS.iter().map(|k| (k.to_string(), cfg[*k].clone())).collect();
    let (_, text) = read_props(&inst);
    let props: Map<String, Value> = PropertiesFile::parse(&text)
        .entries()
        .into_iter()
        .filter(|(k, _)| !SECRET_KEYS.contains(&k.as_str()) && !k.starts_with("management-server-"))
        .map(|(k, v)| (k, json!(v)))
        .collect();
    let toml = (inst.cfg.read().kind == Kind::Rust).then(|| std::fs::read_to_string(inst.cfg.read().dir.join("mcrs.toml")).ok()).flatten();
    let profile = json!({
        "format": PROFILE_FORMAT, "exported_at": chrono::Utc::now().to_rfc3339(), "kind": cfg["kind"],
        "instance": fields, "properties": props, "mcrs_toml": toml,
        "note": "secrets (management secret, RCON and keystore passwords) are not exported",
    });
    actor.audit(&app, "instance.profile.export", Some(&id), "", json!({}), true);
    let mut r = Json(profile).into_response();
    r.headers_mut().insert(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{id}-profile.json\"").parse().map_err(internal)?);
    Ok(r)
}

struct ProfilePlan {
    new_cfg: InstanceConfig,
    instance_changes: Vec<Value>,
    props_body: Value,
    toml: Option<String>,
    errors: Vec<String>,
}

fn plan_profile(inst: &Instance, p: &Value) -> ApiResult<(ProfilePlan, PropPlan)> {
    if p["format"].as_str() != Some(PROFILE_FORMAT) {
        return Err(bad(format!("not a {PROFILE_FORMAT} profile")));
    }
    let mut errors = Vec::new();
    let cur = serde_json::to_value(&*inst.cfg.read()).map_err(internal)?;
    let mut merged = cur.clone();
    let mut changes = Vec::new();
    if let Some(fields) = p["instance"].as_object() {
        for (k, v) in fields {
            if !PROFILE_FIELDS.contains(&k.as_str()) {
                errors.push(format!("instance.{k} is not importable"));
                continue;
            }
            if cur[k] != *v {
                changes.push(json!({"key": k, "from": cur[k], "to": v}));
                merged[k] = v.clone();
            }
        }
    }
    let new_cfg: InstanceConfig = serde_json::from_value(merged).map_err(|e| bad(format!("invalid instance settings: {e}")))?;
    if let Err(e) = new_cfg.validate() {
        errors.push(e);
    }
    let mut props = Map::new();
    if let Some(pp) = p["properties"].as_object() {
        for (k, v) in pp {
            if SECRET_KEYS.contains(&k.as_str()) || k.starts_with("management-server-") {
                continue;
            }
            props.insert(k.clone(), v.clone());
        }
    }
    let props_body = json!({"changes": props});
    let pplan = plan_properties(inst, &props_body)?;
    for (k, e) in &pplan.errors {
        errors.push(format!("properties.{k}: {}", e.as_str().unwrap_or("")));
    }
    let toml = p["mcrs_toml"].as_str().map(str::to_string);
    if let Some(t) = &toml {
        if new_cfg.kind != Kind::Rust {
            errors.push("profile contains mcrs.toml but this is a Java instance".into());
        } else if let Err(e) = crate::mcrs_toml::parse(t) {
            errors.push(format!("mcrs_toml: {e}"));
        }
    }
    Ok((ProfilePlan { new_cfg, instance_changes: changes, props_body, toml, errors }, pplan))
}

pub async fn preview_profile(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    let (plan, pplan) = plan_profile(&inst, &p)?;
    let toml_diff = plan.toml.as_ref().map(|t| {
        let old = std::fs::read_to_string(inst.cfg.read().dir.join("mcrs.toml")).unwrap_or_default();
        crate::diff::compact(&crate::diff::diff_lines(&old, t), 2)
    });
    Ok(Json(
        json!({"errors": plan.errors, "instance_changes": plan.instance_changes, "properties_diff": pplan.diff, "mcrs_toml_diff": toml_diff}),
    ))
}

pub async fn apply_profile(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Admin)?;
    let (plan, pplan) = plan_profile(&inst, &p)?;
    if !plan.errors.is_empty() {
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "validation", plan.errors.join("; ")));
    }
    let _ = plan.props_body;
    crate::fsutil::write_atomic(&inst.cfg.read().properties_path(), pplan.new_text.as_bytes()).map_err(internal)?;
    if let Some(t) = &plan.toml {
        crate::fsutil::write_atomic(&inst.cfg.read().dir.join("mcrs.toml"), t.as_bytes()).map_err(internal)?;
    }
    instance::save_config(&app, &plan.new_cfg)?;
    *inst.cfg.write() = plan.new_cfg;
    actor.audit(
        &app,
        "instance.profile.apply",
        Some(&id),
        "",
        json!({"instance_changes": plan.instance_changes, "properties_changed": pplan.changed.len()}),
        true,
    );
    Ok(Json(json!({"ok": true, "restart_required": inst.is_alive()})))
}

// ---------------------------------------------------------------------------------------------
// Pre-generation (mcrs only)

fn pregen_client(inst: &Instance) -> ApiResult<Arc<crate::rpc::RpcClient>> {
    if inst.cfg.read().kind != Kind::Rust {
        return Err(unsupported("Chunk pre-generation is not supported by the official server"));
    }
    if inst.rt.lock().extensions == Some(false) {
        return Err(unsupported("this mcrs build does not implement mcrs:pregen"));
    }
    inst.rpc_client().ok_or_else(|| unavailable("the server must be running (management connection not available)"))
}

fn usage(inst: &Instance) -> Value {
    let s = inst.last_sample.lock().clone();
    json!({"cpu_pct": s["cpu_pct"], "rss_bytes": s["rss_bytes"], "chunk_gen_per_sec": s["chunk_gen_per_sec"]})
}

pub async fn pregen_status(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let c = pregen_client(&inst)?;
    let st = c.call("mcrs:pregen/status", Value::Null).await?;
    Ok(Json(json!({"tasks": st, "process": usage(&inst)})))
}

pub async fn pregen_start(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Pregen)?;
    let c = pregen_client(&inst)?;
    let dim = b["dimension"].as_str().unwrap_or("minecraft:overworld");
    if !dim.contains(':') || dim.len() > 128 {
        return Err(bad("dimension must be a resource location like minecraft:overworld"));
    }
    let r = b["radius_chunks"].as_u64().ok_or_else(|| bad("radius_chunks is required"))?;
    if !(1..=100_000).contains(&r) {
        return Err(bad("radius_chunks must be 1-100000"));
    }
    let cx = b["center_x"].as_i64().unwrap_or(0);
    let cz = b["center_z"].as_i64().unwrap_or(0);
    if cx.abs() > 30_000_000 || cz.abs() > 30_000_000 {
        return Err(bad("center is outside the world"));
    }
    let params = json!({"dimension": dim, "center_x": cx, "center_z": cz, "radius_chunks": r});
    let res = c.call("mcrs:pregen/start", params.clone()).await;
    actor.audit(&app, "instance.pregen.start", Some(&id), dim, params, res.is_ok());
    Ok(Json(res?))
}

pub async fn pregen_action(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, pid, action)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Pregen)?;
    if !["pause", "resume", "cancel"].contains(&action.as_str()) {
        return Err(bad("action must be pause, resume or cancel"));
    }
    let c = pregen_client(&inst)?;
    let idv: Value = pid.parse::<i64>().map(Value::from).unwrap_or(Value::String(pid.clone()));
    let res = c.call1(&format!("mcrs:pregen/{action}"), "id", idv).await;
    actor.audit(&app, &format!("instance.pregen.{action}"), Some(&id), &pid, json!({}), res.is_ok());
    Ok(Json(res?))
}

// ---------------------------------------------------------------------------------------------
// Jobs

pub async fn jobs(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::View)?;
    Ok(Json(json!(crate::scheduler::list(&app, Some(&id)))))
}

pub async fn create_job(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let kind = str_field(&b, "kind")?.to_string();
    let cron = str_field(&b, "cron")?.to_string();
    let params = if b["params"].is_null() { json!({}) } else { b["params"].clone() };
    let name = b["name"].as_str().unwrap_or(&kind).chars().take(64).collect::<String>();
    crate::scheduler::validate_job(&kind, &cron, &params).map_err(bad)?;
    if kind == "pregen" && inst.cfg.read().kind != Kind::Rust {
        return Err(unsupported("Chunk pre-generation is not supported by the official server"));
    }
    let jid = app.db.with(|c| {
        c.execute(
            "INSERT INTO jobs(instance_id,name,kind,cron,params,enabled,created_by) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![id, name, kind, cron, params.to_string(), b["enabled"].as_bool().unwrap_or(true) as i64, actor.user.username],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    app.db.kv_set(&format!("job_epoch:{jid}"), &crate::db::now().to_string())?;
    actor.audit(&app, "job.create", Some(&id), &name, json!({"kind": kind, "cron": cron, "params": params}), true);
    Ok(Json(json!(crate::scheduler::list(&app, Some(&id)).into_iter().find(|j| j.id == jid))))
}

fn job_of(app: &App, id: &str, jid: i64) -> ApiResult<crate::scheduler::Job> {
    crate::scheduler::list(app, Some(id)).into_iter().find(|j| j.id == jid).ok_or_else(|| not_found("no such job"))
}

pub async fn update_job(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, jid)): Path<(String, i64)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::Manage)?;
    let j = job_of(&app, &id, jid)?;
    let cron = b["cron"].as_str().unwrap_or(&j.cron).to_string();
    let params = if b["params"].is_null() { j.params.clone() } else { b["params"].clone() };
    crate::scheduler::validate_job(&j.kind, &cron, &params).map_err(bad)?;
    let enabled = b["enabled"].as_bool().unwrap_or(j.enabled);
    let name = b["name"].as_str().unwrap_or(&j.name).chars().take(64).collect::<String>();
    app.db.with(|c| {
        c.execute(
            "UPDATE jobs SET cron=?2, params=?3, enabled=?4, name=?5 WHERE id=?1",
            params![jid, cron, params.to_string(), enabled as i64, name],
        )
    })?;
    if enabled && !j.enabled {
        app.db.kv_set(&format!("job_epoch:{jid}"), &crate::db::now().to_string())?;
        app.db.with(|c| c.execute("UPDATE jobs SET last_run=NULL WHERE id=?1", [jid]))?;
    }
    actor.audit(&app, "job.update", Some(&id), &name, b.clone(), true);
    Ok(Json(json!(job_of(&app, &id, jid)?)))
}

pub async fn delete_job(State(app): State<Arc<App>>, actor: Actor, Path((id, jid)): Path<(String, i64)>) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::Manage)?;
    let j = job_of(&app, &id, jid)?;
    app.db.with(|c| c.execute("DELETE FROM jobs WHERE id=?1", [jid]))?;
    actor.audit(&app, "job.delete", Some(&id), &j.name, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn run_job(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, jid)): Path<(String, i64)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let perm = {
        let j = job_of(&app, &id, jid)?;
        if j.kind == "backup" { Perm::Backup } else { Perm::Control }
    };
    access(&app, &actor, &id, perm)?;
    let j = job_of(&app, &id, jid)?;
    actor.audit(&app, "job.run_now", Some(&id), &j.name, json!({}), true);
    let app2 = app.clone();
    tokio::spawn(async move { crate::scheduler::run_and_record(&app2, &j).await });
    Ok((StatusCode::ACCEPTED, Json(json!({"started": true}))))
}

// ---------------------------------------------------------------------------------------------
// Backups

pub async fn backups(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let list = crate::backup::list(&app, &id);
    let total: u64 = list.iter().map(|b| b.size).sum();
    let disk = crate::procfs::disk_usage(&app.data_dir);
    Ok(Json(json!({"backups": list, "total_bytes": total, "disk": disk, "policy": inst.cfg.read().backup})))
}

pub async fn create_backup(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let inst = access(&app, &actor, &id, Perm::Backup)?;
    let scope = b["scope"].as_str().map(str::to_string);
    if scope.as_deref().is_some_and(|s| s != "world" && s != "full") {
        return Err(bad("scope must be world or full"));
    }
    let note: String = b["note"].as_str().unwrap_or("").chars().take(200).collect();
    if inst.op.try_lock().is_err() {
        return Err(conflict("another operation (start/stop/backup/restore) is in progress"));
    }
    let (app2, actor2, id2) = (app.clone(), actor.clone(), id.clone());
    tokio::spawn(async move {
        let _g = inst.op.lock().await;
        app2.emit(Some(&id2), "backup", json!({"state": "running"}));
        let r = crate::backup::create(&app2, &inst, "manual", &note, scope.as_deref()).await;
        actor2.audit(
            &app2,
            "backup.create",
            Some(&id2),
            "",
            json!({"result": r.as_ref().map(|b| &b.file).map_err(|e| e.clone())}),
            r.is_ok(),
        );
        match r {
            Ok(_) => {}
            Err(e) => {
                app2.emit(Some(&id2), "backup", json!({"state": "failed", "error": e}));
                crate::alerts::raise(&app2, Some(&id2), "backup_failed", "warning", &format!("Backup failed: {e}")).await;
            }
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({"started": true}))))
}

fn backup_of(app: &App, id: &str, bid: i64) -> ApiResult<crate::backup::Backup> {
    crate::backup::get(app, id, bid).ok_or_else(|| not_found("no such backup"))
}

pub async fn delete_backup(State(app): State<Arc<App>>, actor: Actor, Path((id, bid)): Path<(String, i64)>) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::Manage)?;
    let b = backup_of(&app, &id, bid)?;
    crate::backup::delete(&app, &b).map_err(internal)?;
    actor.audit(&app, "backup.delete", Some(&id), &b.file, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn download_backup(State(app): State<Arc<App>>, actor: Actor, Path((id, bid)): Path<(String, i64)>) -> ApiResult<Response> {
    access(&app, &actor, &id, Perm::Manage)?;
    let b = backup_of(&app, &id, bid)?;
    let p = crate::backup::path_of(&app, &b);
    actor.audit(&app, "backup.download", Some(&id), &b.file, json!({}), true);
    super::files::stream_file(&p, &b.file, "application/zstd").await
}

pub async fn verify_backup(State(app): State<Arc<App>>, actor: Actor, Path((id, bid)): Path<(String, i64)>) -> ApiResult<Json<Value>> {
    access(&app, &actor, &id, Perm::Backup)?;
    let b = backup_of(&app, &id, bid)?;
    let r = crate::backup::verify(&app, &b).await;
    actor.audit(&app, "backup.verify", Some(&id), &b.file, json!({"result": r}), r.is_ok());
    Ok(Json(r.unwrap_or_else(|e| json!({"ok": false, "error": e}))))
}

pub async fn restore_backup(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, bid)): Path<(String, i64)>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if body["confirm"].as_bool() != Some(true) {
        return Err(bad("restoring replaces the current data; send confirm: true"));
    }
    let b = backup_of(&app, &id, bid)?;
    if inst.op.try_lock().is_err() {
        return Err(conflict("another operation is in progress"));
    }
    if actor.user.role < crate::rbac::Role::Operator {
        return Err(forbidden("insufficient role"));
    }
    let (app2, id2) = (app.clone(), id.clone());
    tokio::spawn(async move {
        let _g = inst.op.lock().await;
        app2.emit(Some(&id2), "backup", json!({"state": "restoring", "backup": b.id}));
        let r = crate::backup::restore(&app2, &inst, &b).await;
        actor.audit(&app2, "backup.restore", Some(&id2), &b.file, json!({"result": r}), r.is_ok());
        app2.emit(
            Some(&id2),
            "backup",
            json!({"state": if r.is_ok() { "restored" } else { "restore_failed" }, "message": r.unwrap_or_else(|e| e)}),
        );
    });
    Ok((StatusCode::ACCEPTED, Json(json!({"started": true}))))
}
