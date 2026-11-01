//! Worlds: list, create (applied on next start), activate, clone, rename, delete, import
//! (validated archive upload), export (streamed zip), validation, dimension reset, data packs,
//! world border and spawn.

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actor, ApiError, ApiResult, access, bad, conflict, internal, not_found, unavailable};
use crate::app::App;
use crate::instance::{self, Instance, Status};
use crate::properties::PropertiesFile;
use crate::props_schema;
use crate::rbac::Perm;

fn props(inst: &Instance) -> PropertiesFile {
    std::fs::read(inst.cfg.read().properties_path()).map(|b| PropertiesFile::parse(&instance::decode_properties(&b))).unwrap_or_default()
}

fn active_name(inst: &Instance) -> String {
    props(inst).get("level-name").filter(|n| props_schema::validate_level_name(n).is_ok()).unwrap_or("world").to_string()
}

fn world_dir(inst: &Instance, name: &str) -> ApiResult<PathBuf> {
    props_schema::validate_level_name(name).map_err(bad)?;
    let p = crate::fsutil::resolve(&inst.cfg.read().dir, name)?;
    Ok(p)
}

fn save_props(inst: &Instance, p: &PropertiesFile) -> ApiResult<()> {
    crate::fsutil::write_atomic(&inst.cfg.read().properties_path(), p.to_string_preserving().as_bytes()).map_err(internal)
}

pub async fn list(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let dir = inst.cfg.read().dir.clone();
    let active = active_name(&inst);
    let p = props(&inst);
    let pending = json!({
        "level-seed": p.get("level-seed"), "level-type": p.get("level-type"), "generator-settings": p.get("generator-settings"),
        "generate-structures": p.get("generate-structures"), "hardcore": p.get("hardcore"),
    });
    let worlds = tokio::task::spawn_blocking(move || {
        let mut v = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_dir() || !e.path().join("level.dat").is_file() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let summary = crate::world::summarize_level(&e.path());
                v.push(json!({
                    "name": name,
                    "size": crate::fsutil::dir_size(&e.path()),
                    "level": summary.as_ref().ok(),
                    "error": summary.as_ref().err().map(|e| e.to_string()),
                    "dimensions": crate::world::dimensions(&e.path()),
                }));
            }
        }
        v.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        v
    })
    .await
    .map_err(internal)?;
    let active_exists = worlds.iter().any(|w| w["name"] == active.as_str());
    Ok(Json(json!({
        "active": active, "active_exists": active_exists, "worlds": worlds, "running": inst.is_alive(),
        "creation_settings": pending, "data_version": crate::world::DATA_VERSION, "version": crate::world::VERSION_NAME,
    })))
}

#[derive(Deserialize)]
pub struct CreateWorld {
    name: String,
    #[serde(default)]
    seed: String,
    level_type: Option<String>,
    generator_settings: Option<Value>,
    difficulty: Option<String>,
    gamemode: Option<String>,
    hardcore: Option<bool>,
    generate_structures: Option<bool>,
}

/// "Create" a world the vanilla way: point level-name at a new folder and set the world-creation
/// keys; the server generates it on the next start.
pub async fn create(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<CreateWorld>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let wd = world_dir(&inst, &b.name)?;
    if wd.exists() {
        return Err(conflict("a world with that name already exists"));
    }
    if b.seed.len() > 32767 || b.seed.contains(['\n', '\r']) {
        return Err(bad("invalid seed"));
    }
    let mut p = props(&inst);
    let mut set = |k: &str, v: String| -> ApiResult<()> {
        props_schema::validate(k, &v, 64).map_err(|e| bad(format!("{k}: {e}")))?;
        p.set(k, &v);
        Ok(())
    };
    set("level-name", b.name.clone())?;
    set("level-seed", b.seed.clone())?;
    if let Some(t) = &b.level_type {
        let t = if t.contains(':') { t.clone() } else { format!("minecraft:{t}") };
        let t = if t == "minecraft:debug" { "minecraft:debug_all_block_states".to_string() } else { t };
        set("level-type", t)?;
    }
    match &b.generator_settings {
        None | Some(Value::Null) => set("generator-settings", "{}".into())?,
        Some(Value::String(s)) => set("generator-settings", if s.trim().is_empty() { "{}".into() } else { s.clone() })?,
        Some(v @ Value::Object(_)) => set("generator-settings", v.to_string())?,
        Some(_) => return Err(bad("generator_settings must be a JSON object")),
    }
    if let Some(d) = &b.difficulty {
        set("difficulty", d.clone())?;
    }
    if let Some(g) = &b.gamemode {
        set("gamemode", g.clone())?;
    }
    if let Some(h) = b.hardcore {
        set("hardcore", h.to_string())?;
    }
    if let Some(s) = b.generate_structures {
        set("generate-structures", s.to_string())?;
    }
    save_props(&inst, &p)?;
    let parsed = crate::world::parse_seed(&b.seed);
    actor.audit(&app, "world.create", Some(&id), &b.name, json!({"seed": b.seed, "level_type": b.level_type}), true);
    Ok(Json(json!({
        "ok": true,
        "seed_value": parsed.map(|s| s.to_string()),
        "seed_note": match parsed {
            None => "empty seed: the server picks a random seed",
            Some(_) if crate::world::java_parse_long(b.seed.trim_matches(|c: char| c <= ' ')).is_some() => "numeric seed used as-is",
            Some(_) => "text seed: converted with Java String.hashCode() like vanilla",
        },
        "restart_required": inst.is_alive(),
        "message": if inst.is_alive() { "the new world becomes active on the next restart" } else { "the world is generated when the server starts" },
    })))
}

fn require_stopped(inst: &Instance) -> ApiResult<()> {
    if inst.is_alive() {
        return Err(conflict("stop the server first"));
    }
    Ok(())
}

pub async fn activate(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let wd = world_dir(&inst, &world)?;
    if !wd.join("level.dat").is_file() {
        return Err(not_found("no such world"));
    }
    let v = crate::world::validate_world(&wd);
    if v.compatibility == "newer" {
        return Err(conflict(v.errors.join("; ")));
    }
    let mut p = props(&inst);
    p.set("level-name", &world);
    save_props(&inst, &p)?;
    actor.audit(&app, "world.activate", Some(&id), &world, json!({}), true);
    Ok(Json(json!({"ok": true, "restart_required": inst.is_alive(), "warnings": v.warnings})))
}

#[derive(Deserialize)]
pub struct NameBody {
    new_name: String,
}

pub async fn clone(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Json(b): Json<NameBody>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let src = world_dir(&inst, &world)?;
    let dst = world_dir(&inst, &b.new_name)?;
    if !src.join("level.dat").is_file() {
        return Err(not_found("no such world"));
    }
    if dst.exists() {
        return Err(conflict("target name exists"));
    }
    let running_active = inst.is_alive() && world == active_name(&inst);
    if running_active {
        // Flush to disk first so the copy is consistent.
        let _g = inst.op.lock().await;
        let _ = inst.command_and_wait("save-all flush", &["Saved the game"], std::time::Duration::from_secs(120)).await;
    }
    let (s2, d2) = (src.clone(), dst.clone());
    let bytes = tokio::task::spawn_blocking(move || crate::fsutil::copy_dir(&s2, &d2)).await.map_err(internal)?.map_err(|e| {
        let _ = std::fs::remove_dir_all(&dst);
        internal(e)
    })?;
    actor.audit(&app, "world.clone", Some(&id), &world, json!({"to": b.new_name, "bytes": bytes}), true);
    Ok(Json(json!({"ok": true, "bytes": bytes, "note": if running_active { "copied from a running server after save-all flush" } else { "" }})))
}

pub async fn rename(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Json(b): Json<NameBody>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let src = world_dir(&inst, &world)?;
    let dst = world_dir(&inst, &b.new_name)?;
    let active = world == active_name(&inst);
    if active {
        require_stopped(&inst)?;
    }
    if !src.join("level.dat").is_file() {
        return Err(not_found("no such world"));
    }
    if dst.exists() {
        return Err(conflict("target name exists"));
    }
    std::fs::rename(&src, &dst).map_err(internal)?;
    if active {
        let mut p = props(&inst);
        p.set("level-name", &b.new_name);
        save_props(&inst, &p)?;
    }
    actor.audit(&app, "world.rename", Some(&id), &world, json!({"to": b.new_name}), true);
    Ok(Json(json!({"ok": true, "level_name_updated": active})))
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    confirm: Option<String>,
    backup_first: Option<bool>,
}

async fn backup_world_copy(app: &Arc<App>, inst: &Arc<Instance>, world: &str) -> ApiResult<String> {
    // A scope="world" backup of an arbitrary (possibly inactive) world folder.
    let cfg = inst.cfg.read().clone();
    let dir = app.backups_dir(&cfg.id);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let file = format!("{}-{stamp}-world-{world}.tar.zst", cfg.id);
    let out = dir.join(&file);
    let (root, w, o, lvl) = (cfg.dir.clone(), world.to_string(), out.clone(), cfg.backup.compression_level);
    let (size, sha) = tokio::task::spawn_blocking(move || -> std::io::Result<(u64, String)> {
        std::fs::create_dir_all(o.parent().unwrap_or(FsPath::new(".")))?;
        let files = crate::archive::collect_files(&root, &[PathBuf::from(&w)], &|_| false)?;
        crate::archive::write_tar_zst(&root, &files, &o, lvl)
    })
    .await
    .map_err(internal)?
    .map_err(|e| internal(format!("backup failed: {e}")))?;
    app.db.with(|c| {
        c.execute(
            "INSERT INTO backups(instance_id,file,size,sha256,scope,kind,note,created_at,verified) VALUES(?1,?2,?3,?4,'world','pre-delete',?5,?6,1)",
            rusqlite::params![cfg.id, file, size as i64, sha, format!("before deleting/resetting {world}"), crate::db::now()],
        )
    })?;
    Ok(file)
}

pub async fn delete(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Query(q): Query<DeleteQuery>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if q.confirm.as_deref() != Some(world.as_str()) {
        return Err(bad("confirm must equal the world name"));
    }
    let wd = world_dir(&inst, &world)?;
    if world == active_name(&inst) {
        require_stopped(&inst)?;
    }
    if !wd.is_dir() {
        return Err(not_found("no such world"));
    }
    let _g = inst.op.lock().await;
    let backup = if q.backup_first.unwrap_or(true) { Some(backup_world_copy(&app, &inst, &world).await?) } else { None };
    tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&wd)).await.map_err(internal)?.map_err(internal)?;
    actor.audit(&app, "world.delete", Some(&id), &world, json!({"backup": backup}), true);
    Ok(Json(json!({"ok": true, "backup": backup})))
}

pub async fn validate(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Query(q): Query<std::collections::HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let wd = world_dir(&inst, &world)?;
    if !wd.is_dir() {
        return Err(not_found("no such world"));
    }
    let deep = q.get("deep").map(String::as_str) == Some("true");
    let running = inst.is_alive() && world == active_name(&inst);
    let v = tokio::task::spawn_blocking(move || validate_full(&wd, deep)).await.map_err(internal)?;
    Ok(Json(json!({"report": v, "note": if running { "the world is in use by the running server; results may include chunks being written" } else { "" }})))
}

/// Our header-level checks plus, if `deep`, mc-anvil's chunk-level validation.
pub fn validate_full(wd: &FsPath, deep: bool) -> Value {
    let mut v = crate::world::validate_world(wd);
    let mut deep_report = Value::Null;
    if deep {
        let r = mc_anvil::validate_world(wd);
        v.deep_validation = format!("mc-anvil read {} chunks in {} region files: {} issues", r.chunks, r.region_files, r.issues.len());
        if !r.issues.is_empty() && v.compatibility == "same" {
            v.warnings.push(format!("{} chunk-level issues (see deep.issues)", r.issues.len()));
        }
        deep_report = json!({"chunks": r.chunks, "region_files": r.region_files, "issues": r.issues.iter().take(200).collect::<Vec<_>>(), "issue_count": r.issues.len()});
    } else {
        v.deep_validation = "not run (pass deep=true to read every chunk with mc-anvil)".into();
    }
    let mut out = json!(v);
    out["deep"] = deep_report;
    out
}

#[derive(Deserialize)]
pub struct ImportQuery {
    name: String,
    activate: Option<bool>,
    deep: Option<bool>,
}

pub async fn import(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Query(q): Query<ImportQuery>, body: Body) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let target = world_dir(&inst, &q.name)?;
    if target.exists() {
        return Err(conflict("a world with that name already exists"));
    }
    let dir = inst.cfg.read().dir.clone();
    let staging = dir.join(format!(".panel-import-{}", crate::auth::random_token(6)));
    std::fs::create_dir_all(&staging).map_err(internal)?;
    let cleanup = |s: &FsPath| {
        let _ = std::fs::remove_dir_all(s);
    };
    let upload = staging.join("upload.bin");
    if let Err(e) = super::files::body_to_file(body, &upload, app.cfg.max_world_import_mb << 20).await {
        cleanup(&staging);
        return Err(e);
    }
    let limits = crate::archive::Limits { max_total: app.cfg.max_world_uncompressed_mb << 20, ..Default::default() };
    let (st2, up2, deep) = (staging.clone(), upload.clone(), q.deep.unwrap_or(true));
    let res = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Value), String> {
        let out = st2.join("x");
        std::fs::create_dir(&out).map_err(|e| e.to_string())?;
        let rep = crate::archive::extract(&up2, &out, limits).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&up2);
        let root = crate::world::find_world_root(&out).ok_or("the archive must contain level.dat at its root or inside a single top-level folder")?;
        let mut report = validate_full(&root, deep);
        report["extracted"] = json!(rep);
        Ok((root, report))
    })
    .await
    .map_err(internal)?;
    let (root, report) = match res {
        Ok(x) => x,
        Err(e) => {
            cleanup(&staging);
            actor.audit(&app, "world.import", Some(&id), &q.name, json!({"error": e}), false);
            return Err(bad(format!("import rejected: {e}")));
        }
    };
    if !report["ok"].as_bool().unwrap_or(false) {
        cleanup(&staging);
        actor.audit(&app, "world.import", Some(&id), &q.name, json!({"errors": report["errors"]}), false);
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_world", format!("import rejected: {}", report["errors"])));
    }
    // Drop a stale session.lock from the archive.
    let _ = std::fs::remove_file(root.join("session.lock"));
    std::fs::rename(&root, &target).map_err(|e| {
        cleanup(&staging);
        internal(e)
    })?;
    cleanup(&staging);
    let mut activated = false;
    if q.activate == Some(true) {
        let mut p = props(&inst);
        p.set("level-name", &q.name);
        save_props(&inst, &p)?;
        activated = true;
    }
    actor.audit(&app, "world.import", Some(&id), &q.name, json!({"activated": activated, "compatibility": report["compatibility"]}), true);
    Ok(Json(json!({"ok": true, "report": report, "activated": activated, "restart_required": activated && inst.is_alive()})))
}

/// `Write` adapter feeding a bounded channel (zip is produced on a blocking thread).
struct ChanWriter(tokio::sync::mpsc::Sender<Result<bytes::Bytes, std::io::Error>>);

impl std::io::Write for ChanWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.blocking_send(Ok(bytes::Bytes::copy_from_slice(buf))).map_err(|_| std::io::Error::other("client went away"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub async fn export(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let wd = world_dir(&inst, &world)?;
    if !wd.join("level.dat").is_file() {
        return Err(not_found("no such world"));
    }
    if inst.status() == Status::Running && world == active_name(&inst) {
        // Make the on-disk copy consistent before streaming it.
        let _ = inst.command_and_wait("save-all flush", &["Saved the game"], std::time::Duration::from_secs(120)).await;
    }
    let root = inst.cfg.read().dir.clone();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(16);
    let w2 = world.clone();
    tokio::task::spawn_blocking(move || {
        let files = match crate::archive::collect_files(&root, &[PathBuf::from(&w2)], &|p| p.file_name().is_some_and(|n| n == "session.lock")) {
            Ok(f) => f,
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        };
        if let Err(e) = crate::archive::write_zip_stream(&root, &files, "", ChanWriter(tx.clone())) {
            let _ = tx.blocking_send(Err(e));
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) });
    actor.audit(&app, "world.export", Some(&id), &world, json!({}), true);
    let mut r = Body::from_stream(stream).into_response();
    let safe: String = world.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    r.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"{safe}.zip\"")).map_err(internal)?);
    Ok(r)
}

#[derive(Deserialize)]
pub struct ResetBody {
    dimension: String,
    confirm: Option<bool>,
    backup_first: Option<bool>,
}

pub async fn reset_dimension(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Json(b): Json<ResetBody>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if b.confirm != Some(true) {
        return Err(bad("send confirm: true to delete this dimension's chunks"));
    }
    let wd = world_dir(&inst, &world)?;
    if world == active_name(&inst) {
        require_stopped(&inst)?;
    }
    let paths = crate::world::dimension_reset_paths(&wd, &b.dimension);
    if paths.is_empty() {
        return Err(not_found("no data for that dimension"));
    }
    let _g = inst.op.lock().await;
    let backup = if b.backup_first.unwrap_or(true) { Some(backup_world_copy(&app, &inst, &world).await?) } else { None };
    let removed: Vec<String> = paths.iter().map(|p| crate::fsutil::relative(&wd, p)).collect();
    tokio::task::spawn_blocking(move || {
        for p in paths {
            std::fs::remove_dir_all(p)?;
        }
        Ok::<_, std::io::Error>(())
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    actor.audit(&app, "world.reset_dimension", Some(&id), &world, json!({"dimension": b.dimension, "removed": removed, "backup": backup}), true);
    Ok(Json(json!({"ok": true, "removed": removed, "backup": backup})))
}

// ---------------------------------------------------------------------------------------------
// Data packs

pub async fn datapacks(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let wd = world_dir(&inst, &world)?;
    let level = crate::world::summarize_level(&wd).ok();
    let enabled = level.as_ref().map(|l| l.enabled_datapacks.clone()).unwrap_or_default();
    let disabled = level.as_ref().map(|l| l.disabled_datapacks.clone()).unwrap_or_default();
    let mut packs = Vec::new();
    if let Ok(rd) = std::fs::read_dir(wd.join("datapacks")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            let is_zip = ft.is_file() && name.ends_with(".zip");
            let is_dir = ft.is_dir() && e.path().join("pack.mcmeta").is_file();
            if !is_zip && !is_dir {
                continue;
            }
            let pid = format!("file/{name}");
            packs.push(json!({"name": name, "id": pid, "kind": if is_zip { "zip" } else { "folder" },
                "enabled": enabled.contains(&pid), "size": e.metadata().map(|m| m.len()).unwrap_or(0)}));
        }
    }
    packs.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!({"packs": packs, "enabled": enabled, "disabled": disabled, "level_exists": level.is_some(),
        "note": "new packs are picked up on /reload or restart; built-in and feature packs are listed in enabled/disabled"})))
}

fn pack_name(name: &str) -> ApiResult<()> {
    if crate::fsutil::normalize(name).map(|p| p.len()) != Ok(1) || name.starts_with('.') || name.len() > 128 {
        return Err(bad("invalid data pack name"));
    }
    Ok(())
}

pub async fn upload_datapack(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>, Query(q): Query<std::collections::HashMap<String, String>>, body: Body) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let name = q.get("name").ok_or_else(|| bad("name query parameter is required"))?.to_string();
    pack_name(&name)?;
    if !name.ends_with(".zip") {
        return Err(bad("data packs must be uploaded as .zip files"));
    }
    let wd = world_dir(&inst, &world)?;
    let dp = wd.join("datapacks");
    std::fs::create_dir_all(&dp).map_err(internal)?;
    let target = dp.join(&name);
    if target.exists() {
        return Err(conflict("a pack with that name exists"));
    }
    let tmp = dp.join(format!(".{name}.upload"));
    let _ = std::fs::remove_file(&tmp);
    super::files::body_to_file(body, &tmp, 256 << 20).await?;
    let t2 = tmp.clone();
    let check = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let f = std::fs::File::open(&t2).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| format!("not a valid zip: {e}"))?;
        if z.len() > 100_000 {
            return Err("too many entries".into());
        }
        for i in 0..z.len() {
            let e = z.by_index(i).map_err(|e| e.to_string())?;
            if e.enclosed_name().is_none() || e.is_symlink() {
                return Err(format!("unsafe entry {}", String::from_utf8_lossy(e.name_raw())));
            }
        }
        if z.by_name("pack.mcmeta").is_err() {
            return Err("pack.mcmeta not found at the zip root".into());
        }
        Ok(())
    })
    .await
    .map_err(internal)?;
    if let Err(e) = check {
        let _ = std::fs::remove_file(&tmp);
        return Err(bad(e));
    }
    std::fs::rename(&tmp, &target).map_err(internal)?;
    actor.audit(&app, "datapack.upload", Some(&id), &name, json!({"world": world}), true);
    Ok(Json(json!({"ok": true, "id": format!("file/{name}")})))
}

pub async fn toggle_datapack(State(app): State<Arc<App>>, actor: Actor, Path((id, world, pack)): Path<(String, String, String)>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let enable = b["enabled"].as_bool().ok_or_else(|| bad("enabled (boolean) is required"))?;
    // `pack` is the pack id with '/' URL-encoded, e.g. file%2Fmypack.zip
    if pack.len() > 200 || pack.contains(['"', '\n', '\\']) {
        return Err(bad("invalid pack id"));
    }
    let wd = world_dir(&inst, &world)?;
    let live = inst.status() == Status::Running && world == active_name(&inst);
    if live {
        let cmd = format!("datapack {} \"{pack}\"", if enable { "enable" } else { "disable" });
        let out = inst
            .command_and_wait(&cmd, &["Enabling data pack", "Disabling data pack", "is already enabled", "is not enabled", "Unknown data pack", "cannot be disabled"], std::time::Duration::from_secs(60))
            .await
            .map_err(unavailable)?;
        let ok = out.contains("Enabling data pack") || out.contains("Disabling data pack");
        actor.audit(&app, "datapack.toggle", Some(&id), &pack, json!({"enabled": enable, "live": true, "output": out}), ok);
        return Ok(Json(json!({"ok": ok, "live": true, "output": out})));
    }
    if inst.is_alive() && world == active_name(&inst) {
        return Err(conflict("the server is starting or stopping"));
    }
    crate::world::set_datapack_enabled(&wd, &pack, enable).map_err(|e| bad(e.to_string()))?;
    actor.audit(&app, "datapack.toggle", Some(&id), &pack, json!({"enabled": enable, "live": false}), true);
    Ok(Json(json!({"ok": true, "live": false})))
}

pub async fn delete_datapack(State(app): State<Arc<App>>, actor: Actor, Path((id, world, pack)): Path<(String, String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let name = pack.strip_prefix("file/").unwrap_or(&pack).to_string();
    pack_name(&name)?;
    let wd = world_dir(&inst, &world)?;
    let p = crate::fsutil::resolve(&wd.join("datapacks"), &name)?;
    let m = std::fs::symlink_metadata(&p).map_err(|_| not_found("no such pack"))?;
    if m.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(internal)?;
    actor.audit(&app, "datapack.delete", Some(&id), &name, json!({"world": world}), true);
    Ok(Json(json!({"ok": true, "note": "if the pack was enabled, run /reload or restart the server"})))
}

// ---------------------------------------------------------------------------------------------
// World border and spawn (console commands; needs a running server)

pub async fn border(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if inst.status() != Status::Running {
        return Err(unavailable("world border changes are applied with /worldborder and need a running server"));
    }
    let mut out = Vec::new();
    if let (Some(x), Some(z)) = (b["center_x"].as_f64(), b["center_z"].as_f64()) {
        if x.abs() > 3e7 || z.abs() > 3e7 {
            return Err(bad("center out of range"));
        }
        out.push(inst.command_and_wait(&format!("worldborder center {x} {z}"), &["Set the center of the world border", "Nothing changed", "World border"], std::time::Duration::from_secs(20)).await.map_err(unavailable)?);
    }
    if let Some(size) = b["size"].as_f64() {
        if !(1.0..=59_999_968.0).contains(&size) {
            return Err(bad("size must be 1-59999968"));
        }
        let secs = b["seconds"].as_u64().unwrap_or(0).min(10_000_000);
        let cmd = if secs > 0 { format!("worldborder set {size} {secs}") } else { format!("worldborder set {size}") };
        out.push(inst.command_and_wait(&cmd, &["world border", "World border", "Nothing changed"], std::time::Duration::from_secs(20)).await.map_err(unavailable)?);
    }
    if out.is_empty() {
        return Err(bad("give center_x/center_z and/or size"));
    }
    actor.audit(&app, "world.border", Some(&id), "", b.clone(), true);
    Ok(Json(json!({"ok": true, "output": out})))
}

pub async fn spawn(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if inst.status() != Status::Running {
        return Err(unavailable("the world spawn is set with /setworldspawn and needs a running server"));
    }
    let (x, y, z) = (b["x"].as_i64(), b["y"].as_i64(), b["z"].as_i64());
    let (Some(x), Some(y), Some(z)) = (x, y, z) else { return Err(bad("x, y and z are required")) };
    if x.abs() > 30_000_000 || z.abs() > 30_000_000 || !(-2048..=2048).contains(&y) {
        return Err(bad("coordinates out of range"));
    }
    let out = inst.command_and_wait(&format!("setworldspawn {x} {y} {z}"), &["Set the world spawn point"], std::time::Duration::from_secs(20)).await.map_err(unavailable)?;
    actor.audit(&app, "world.spawn", Some(&id), &format!("{x} {y} {z}"), json!({}), true);
    Ok(Json(json!({"ok": true, "output": out})))
}
