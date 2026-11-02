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

use super::{Actor, ApiError, ApiResult, access, bad, conflict, internal, not_found, unavailable, unsupported};
use crate::app::App;
use crate::instance::{self, Instance, Status};
use crate::properties::PropertiesFile;
use crate::props_schema;
use crate::rbac::Perm;
use crate::world::ServerKind;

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
    /// vanilla `WorldOptions.generateBonusChest` (no server.properties key; stored in
    /// `world_gen_settings.dat`).
    bonus_chest: Option<bool>,
    /// Fixed world spawn `{x, y, z}` (the server then skips its spawn search).
    spawn: Option<SpawnBody>,
    /// Overworld border `{center_x, center_z, size}` written to `world_border.dat`.
    border: Option<BorderBody>,
    /// Write the world files now (default). `false` = only set server.properties and let the
    /// server create the world on its next start (vanilla behaviour, no bonus chest/spawn/border).
    create_now: Option<bool>,
}

#[derive(Deserialize, Clone, Copy)]
pub struct SpawnBody {
    x: i32,
    y: i32,
    z: i32,
}

#[derive(Deserialize, Clone, Copy)]
pub struct BorderBody {
    center_x: Option<f64>,
    center_z: Option<f64>,
    size: f64,
}

/// vanilla `WorldBorder` limits (`/worldborder`): diameter 1..=59,999,968, |center| <= 29,999,984.
fn check_border(cx: f64, cz: f64, size: f64) -> ApiResult<()> {
    if !cx.is_finite() || !cz.is_finite() || cx.abs() > 29_999_984.0 || cz.abs() > 29_999_984.0 {
        return Err(bad("border center must be within ±29999984"));
    }
    if !size.is_finite() || !(1.0..=59_999_968.0).contains(&size) {
        return Err(bad("border size must be 1-59999968"));
    }
    Ok(())
}

fn check_spawn(s: SpawnBody) -> ApiResult<()> {
    if s.x.abs() > 29_999_984 || s.z.abs() > 29_999_984 || !(-2048..=2047).contains(&s.y) {
        return Err(bad("spawn coordinates out of range"));
    }
    Ok(())
}

pub fn server_kind(inst: &Instance) -> ServerKind {
    if inst.cfg.read().kind == instance::Kind::Rust { ServerKind::Mcrs } else { ServerKind::Java }
}

/// How a seed text is interpreted (vanilla `WorldOptions.parseSeed`, via `mc_anvil::seed`).
pub fn seed_info(text: &str) -> Value {
    let parsed = mc_anvil::parse_seed(text);
    let trimmed = text.trim_matches(|c: char| c <= ' ');
    json!({
        "seed": parsed.map(|s| s.to_string()),
        "kind": match parsed {
            None => "random",
            Some(_) if crate::world::java_parse_long(trimmed).is_some() => "numeric",
            Some(_) => "text",
        },
        "note": match parsed {
            None => "empty seed: a random seed is chosen",
            Some(_) if crate::world::java_parse_long(trimmed).is_some() => "numeric seed used as-is (Long.parseLong)",
            Some(_) => "text seed: converted with Java String.hashCode() like vanilla",
        },
    })
}

pub async fn seed_preview(actor: Actor, Query(q): Query<std::collections::HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let _ = actor;
    let text = q.get("text").map(String::as_str).unwrap_or("");
    if text.len() > 32767 {
        return Err(bad("seed too long"));
    }
    Ok(Json(seed_info(text)))
}

/// The pack selection of a new world from `initial-enabled-packs`/`initial-disabled-packs`
/// (vanilla init-mode `configurePackRepository` for the built-in packs).
fn initial_packs(p: &PropertiesFile) -> mc_anvil::DataPackConfig {
    const FEATURE_PACKS: [&str; 3] = ["minecart_improvements", "redstone_experiments", "trade_rebalance"];
    let list = |k: &str, d: &str| -> Vec<String> {
        p.get(k)
            .unwrap_or(d)
            .split(',')
            .map(|s| s.trim().strip_prefix("minecraft:").unwrap_or(s.trim()).to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let requested = list("initial-enabled-packs", "vanilla");
    let refused = list("initial-disabled-packs", "");
    let mut enabled = vec!["vanilla".to_string()];
    for f in FEATURE_PACKS {
        if requested.iter().any(|r| r == f) && !refused.iter().any(|r| r == f) {
            enabled.push(f.to_string());
        }
    }
    let disabled = FEATURE_PACKS.iter().filter(|f| !enabled.iter().any(|e| e == *f)).map(|f| f.to_string()).collect();
    mc_anvil::DataPackConfig { enabled, disabled }
}

/// Create a world. By default the world files are written now with `mc_anvil::create_new_world`
/// (what vanilla's `Main.createNewWorldData` would write: level.dat + world_gen_settings.dat +
/// game_rules.dat, `initialized: false` so the server picks the spawn on first start), and
/// `level-name` plus the world-creation keys are set in server.properties.
pub async fn create(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Json(b): Json<CreateWorld>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let wd = world_dir(&inst, &b.name)?;
    if wd.exists() {
        return Err(conflict("a world with that name already exists"));
    }
    if b.seed.len() > 32767 || b.seed.contains(['\n', '\r']) {
        return Err(bad("invalid seed"));
    }
    let create_now = b.create_now.unwrap_or(true);
    if !create_now && (b.bonus_chest == Some(true) || b.spawn.is_some() || b.border.is_some()) {
        return Err(bad("bonus chest, spawn and border need create_now (server.properties has no keys for them)"));
    }
    if b.bonus_chest == Some(true) && b.spawn.is_some() {
        return Err(bad(
            "a bonus chest is placed next to the spawn the server picks for a new world; with a fixed spawn vanilla never places it",
        ));
    }
    if let Some(s) = b.spawn {
        check_spawn(s)?;
    }
    if let Some(bd) = b.border {
        check_border(bd.center_x.unwrap_or(0.0), bd.center_z.unwrap_or(0.0), bd.size)?;
        if server_kind(&inst) == ServerKind::Mcrs {
            return Err(unsupported(
                "mcrs does not implement world borders yet (its border is fixed at ±29999984); world_border.dat would be ignored",
            ));
        }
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
    let mut created = Value::Null;
    if create_now {
        // The effective creation settings are the server.properties values after the changes,
        // exactly what the server would read (vanilla DedicatedServerProperties).
        let level_type = p.get("level-type").unwrap_or("minecraft:normal").to_string();
        let preset = mc_anvil::WorldPreset::from_level_type(&level_type);
        if let mc_anvil::WorldPreset::Custom(c) = &preset {
            return Err(bad(format!("level-type {c} is not a built-in preset; leave create_now off to let the server resolve it")));
        }
        let gen_json = p.get("generator-settings").unwrap_or("{}").to_string();
        let enum_id = |k: &str, names: &[&str], d: i32| -> i32 {
            let v = p.get(k).unwrap_or("").trim().to_lowercase();
            names.iter().position(|n| *n == v).map(|i| i as i32).or_else(|| v.parse::<i32>().ok()).unwrap_or(d)
        };
        let opts = mc_anvil::NewWorldOptions {
            level_name: b.name.clone(),
            seed: mc_anvil::SeedInput::Text(b.seed.clone()),
            preset: preset.clone(),
            generator_settings_json: (preset == mc_anvil::WorldPreset::Flat && gen_json.trim() != "{}").then_some(gen_json),
            generate_structures: p.get("generate-structures").map(|v| v.trim() != "false").unwrap_or(true),
            bonus_chest: b.bonus_chest.unwrap_or(false),
            hardcore: p.get("hardcore").map(|v| v.trim() == "true").unwrap_or(false),
            difficulty: mc_anvil::Difficulty::by_id(enum_id("difficulty", props_schema::DIFFICULTIES, 1)),
            game_mode: mc_anvil::GameType::by_id(enum_id("gamemode", props_schema::GAMEMODES, 0)),
            data_packs: Some(initial_packs(&p)),
            spawn: b.spawn.map(|s| mc_anvil::RespawnData { pos: [s.x, s.y, s.z], ..Default::default() }),
            world_borders: b
                .border
                .map(|bd| {
                    vec![(
                        "minecraft:overworld".to_string(),
                        mc_anvil::WorldBorderSettings {
                            center_x: bd.center_x.unwrap_or(0.0),
                            center_z: bd.center_z.unwrap_or(0.0),
                            size: bd.size,
                            ..Default::default()
                        },
                    )]
                })
                .unwrap_or_default(),
            ..Default::default()
        };
        let wd2 = wd.clone();
        let res = tokio::task::spawn_blocking(move || mc_anvil::create_new_world(&wd2, &opts, None)).await.map_err(internal)?;
        match res {
            Ok(c) => {
                created = json!({"seed": c.seed.to_string(), "preset": preset.id(), "bonus_chest": c.settings.world_gen.options.bonus_chest,
                    "spawn": b.spawn.map(|s| [s.x, s.y, s.z]), "border": b.border.map(|bd| bd.size)});
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&wd);
                return Err(bad(format!("cannot create the world: {e}")));
            }
        }
    }
    if let Err(e) = save_props(&inst, &p) {
        if create_now {
            let _ = std::fs::remove_dir_all(&wd);
        }
        return Err(e);
    }
    let info = seed_info(&b.seed);
    actor.audit(&app, "world.create", Some(&id), &b.name, json!({"seed": b.seed, "level_type": b.level_type, "created": created}), true);
    Ok(Json(json!({
        "ok": true,
        "seed_value": created.get("seed").cloned().unwrap_or(info["seed"].clone()),
        "seed_kind": info["kind"],
        "seed_note": info["note"],
        "created": created,
        "restart_required": inst.is_alive(),
        "message": if inst.is_alive() { "the new world becomes active on the next restart" } else if create_now { "world files written; the server generates the terrain when it starts" } else { "the world is generated when the server starts" },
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
    let (kind, wd2) = (server_kind(&inst), wd.clone());
    let v = tokio::task::spawn_blocking(move || crate::world::validate_world(&wd2, kind, false)).await.map_err(internal)?;
    if !v.ok {
        return Err(conflict(format!("this world cannot be activated: {}", v.errors.join("; "))));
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

pub async fn clone(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Json(b): Json<NameBody>,
) -> ApiResult<Json<Value>> {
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
    Ok(Json(
        json!({"ok": true, "bytes": bytes, "note": if running_active { "copied from a running server after save-all flush" } else { "" }}),
    ))
}

pub async fn rename(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Json(b): Json<NameBody>,
) -> ApiResult<Json<Value>> {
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

pub async fn delete(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<Json<Value>> {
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

pub async fn validate(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let wd = world_dir(&inst, &world)?;
    if !wd.is_dir() {
        return Err(not_found("no such world"));
    }
    let deep = q.get("deep").map(String::as_str) == Some("true");
    let running = inst.is_alive() && world == active_name(&inst);
    let kind = server_kind(&inst);
    let v = tokio::task::spawn_blocking(move || validate_full(&wd, kind, deep)).await.map_err(internal)?;
    Ok(Json(
        json!({"report": v, "note": if running { "the world is in use by the running server; results may include chunks being written" } else { "" }}),
    ))
}

/// Structural checks plus, if `deep`, a read-only scan of every region record.
pub fn validate_full(wd: &FsPath, kind: ServerKind, deep: bool) -> Value {
    json!(crate::world::validate_world(wd, kind, deep))
}

#[derive(Deserialize)]
pub struct ImportQuery {
    name: String,
    activate: Option<bool>,
    deep: Option<bool>,
}

pub async fn import(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<ImportQuery>,
    body: Body,
) -> ApiResult<Json<Value>> {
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
    let (st2, up2, deep, kind) = (staging.clone(), upload.clone(), q.deep.unwrap_or(true), server_kind(&inst));
    let res = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Value), String> {
        let out = st2.join("x");
        std::fs::create_dir(&out).map_err(|e| e.to_string())?;
        let rep = crate::archive::extract(&up2, &out, limits).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&up2);
        let root = crate::world::find_world_root(&out)
            .ok_or("the archive must contain level.dat at its root or inside a single top-level folder")?;
        let mut report = validate_full(&root, kind, deep);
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
        let errs: Vec<&str> = report["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_world",
            format!("import rejected, nothing was installed: {}", errs.join("; ")),
        ));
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
        let files =
            match crate::archive::collect_files(&root, &[PathBuf::from(&w2)], &|p| p.file_name().is_some_and(|n| n == "session.lock")) {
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
    r.headers_mut()
        .insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"{safe}.zip\"")).map_err(internal)?);
    Ok(r)
}

#[derive(Deserialize)]
pub struct ResetBody {
    dimension: String,
    confirm: Option<bool>,
    backup_first: Option<bool>,
}

pub async fn reset_dimension(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Json(b): Json<ResetBody>,
) -> ApiResult<Json<Value>> {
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
    actor.audit(
        &app,
        "world.reset_dimension",
        Some(&id),
        &world,
        json!({"dimension": b.dimension, "removed": removed, "backup": backup}),
        true,
    );
    Ok(Json(json!({"ok": true, "removed": removed, "backup": backup})))
}

// ---------------------------------------------------------------------------------------------
// Data packs

pub async fn datapacks(State(app): State<Arc<App>>, actor: Actor, Path((id, world)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::View)?;
    let wd = world_dir(&inst, &world)?;
    let mcrs = server_kind(&inst) == ServerKind::Mcrs;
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
            // vanilla configurePackRepository: a pack in neither list is new and is enabled
            // automatically on the next start (both servers)
            let on = enabled.contains(&pid) || !disabled.contains(&pid);
            packs.push(json!({"name": name, "id": pid, "kind": if is_zip { "zip" } else { "folder" },
                "enabled": on, "size": e.metadata().map(|m| m.len()).unwrap_or(0)}));
        }
    }
    packs.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(
        json!({"packs": packs, "enabled": enabled, "disabled": disabled, "level_exists": level.is_some(), "live_toggle_supported": !mcrs,
        "note": if mcrs {
            "mcrs selects packs from level.dat's enabled/disabled lists like vanilla (new packs are enabled automatically) on start and /reload. It has no /datapack command yet, so switch packs while the server is stopped. mcrs applies recipes, loot tables, functions and advancements from packs; registries and tags still come from the vanilla pack"
        } else {
            "the official server enables new packs found in datapacks/ on the next start; while it runs, enabling a pack rescans the folder first. Built-in and feature packs are listed in enabled/disabled"
        }}),
    ))
}

fn pack_name(name: &str) -> ApiResult<()> {
    if crate::fsutil::normalize(name).map(|p| p.len()) != Ok(1) || name.starts_with('.') || name.len() > 128 {
        return Err(bad("invalid data pack name"));
    }
    Ok(())
}

pub async fn upload_datapack(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world)): Path<(String, String)>,
    Query(q): Query<std::collections::HashMap<String, String>>,
    body: Body,
) -> ApiResult<Json<Value>> {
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

pub async fn toggle_datapack(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world, pack)): Path<(String, String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let enable = b["enabled"].as_bool().ok_or_else(|| bad("enabled (boolean) is required"))?;
    // `pack` is the pack id with '/' URL-encoded, e.g. file%2Fmypack.zip
    if pack.is_empty() || pack.len() > 200 || pack.chars().any(|c| c.is_control() || c == '"' || c == '\\' || c == '\u{a7}') {
        return Err(bad("invalid pack id"));
    }
    let wd = world_dir(&inst, &world)?;
    let live = inst.status() == Status::Running && world == active_name(&inst);
    if live && server_kind(&inst) == ServerKind::Mcrs {
        return Err(conflict("mcrs has no /datapack command yet: stop the server to switch packs (it reads level.dat's lists on start)"));
    }
    if live {
        // vanilla DataPackCommand.getPack does not rescan the folder; `datapack list` does
        // (PackRepository.reload), so a freshly uploaded pack becomes known first.
        let _ = inst
            .command_and_wait(
                "datapack list available",
                &["data pack(s) available", "There are no more data packs available"],
                std::time::Duration::from_secs(30),
            )
            .await;
        let cmd = format!("datapack {} \"{pack}\"", if enable { "enable" } else { "disable" });
        let out = inst
            .command_and_wait(
                &cmd,
                &[
                    "Enabling data pack",
                    "Disabling data pack",
                    "is already enabled",
                    "is not enabled",
                    "Unknown data pack",
                    "cannot be disabled",
                    "Unknown or incomplete command",
                    "Incorrect argument",
                ],
                std::time::Duration::from_secs(60),
            )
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

pub async fn delete_datapack(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path((id, world, pack)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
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

const MCRS_NOT_IMPLEMENTED: &str = "not implemented yet in mcrs";

/// Edit the active world's files while the server is stopped (`mc_anvil::WorldSettings`;
/// level.dat keeps its `level.dat_old` backup).
async fn edit_offline(inst: &Instance, f: impl FnOnce(&mut mc_anvil::WorldSettings) + Send + 'static) -> ApiResult<()> {
    let wd = world_dir(inst, &active_name(inst))?;
    if !wd.join("level.dat").is_file() {
        return Err(conflict("the active world does not exist yet (start the server once or create it on the Worlds page)"));
    }
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut ws = mc_anvil::WorldSettings::load(&wd).map_err(|e| format!("cannot read the world settings: {e}"))?;
        f(&mut ws);
        ws.save(&wd, true).map_err(|e| format!("cannot write the world settings: {e}"))
    })
    .await
    .map_err(internal)?
    .map_err(bad)
}

pub async fn border(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    if server_kind(&inst) == ServerKind::Mcrs {
        return Err(unsupported(
            "mcrs does not implement world borders yet (no /worldborder; its border is fixed at ±29999984 and world_border.dat is not read)",
        ));
    }
    let center = match (b["center_x"].as_f64(), b["center_z"].as_f64()) {
        (Some(x), Some(z)) => Some((x, z)),
        (None, None) => None,
        _ => return Err(bad("give both center_x and center_z")),
    };
    let size = b["size"].as_f64();
    if let Some((x, z)) = center {
        check_border(x, z, size.unwrap_or(1.0))?;
    }
    if let Some(sz) = size {
        check_border(0.0, 0.0, sz)?;
    }
    if center.is_none() && size.is_none() {
        return Err(bad("give center_x/center_z and/or size"));
    }
    let secs = b["seconds"].as_u64().unwrap_or(0).min(10_000_000);
    let status = inst.status();
    if status == Status::Running {
        let mut out = Vec::new();
        if let Some((x, z)) = center {
            out.push(
                inst.command_and_wait(
                    &format!("worldborder center {x} {z}"),
                    &["Set the center of the world border", "Nothing changed", "World border"],
                    std::time::Duration::from_secs(20),
                )
                .await
                .map_err(unavailable)?,
            );
        }
        if let Some(size) = size {
            let cmd = if secs > 0 { format!("worldborder set {size} {secs}") } else { format!("worldborder set {size}") };
            out.push(
                inst.command_and_wait(&cmd, &["world border", "World border", "Nothing changed"], std::time::Duration::from_secs(20))
                    .await
                    .map_err(unavailable)?,
            );
        }
        actor.audit(&app, "world.border", Some(&id), "", b.clone(), true);
        return Ok(Json(json!({"ok": true, "live": true, "output": out})));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping"));
    }
    if secs > 0 {
        return Err(bad("a gradual change (seconds > 0) needs a running server"));
    }
    edit_offline(&inst, move |ws| {
        let dim = "minecraft:overworld".to_string();
        let i = ws.borders.iter().position(|(d, _)| *d == dim).unwrap_or_else(|| {
            ws.borders.push((dim, mc_anvil::WorldBorderSettings::default()));
            ws.borders.len() - 1
        });
        let bs = &mut ws.borders[i].1;
        if let Some((x, z)) = center {
            bs.center_x = x;
            bs.center_z = z;
        }
        if let Some(sz) = size {
            bs.size = sz;
            bs.lerp_time = 0;
            bs.lerp_target = sz;
        }
    })
    .await?;
    actor.audit(&app, "world.border", Some(&id), "", json!({"offline": true, "body": b}), true);
    Ok(Json(json!({"ok": true, "live": false, "output": ["written to the overworld's world_border.dat (server stopped)"]})))
}

pub async fn spawn(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let (x, y, z) = (b["x"].as_i64(), b["y"].as_i64(), b["z"].as_i64());
    let (Some(x), Some(y), Some(z)) = (x, y, z) else { return Err(bad("x, y and z are required")) };
    let (Ok(x), Ok(y), Ok(z)) = (i32::try_from(x), i32::try_from(y), i32::try_from(z)) else { return Err(bad("coordinates out of range")) };
    check_spawn(SpawnBody { x, y, z })?;
    if inst.status() == Status::Running {
        let out = inst
            .command_and_wait(
                &format!("setworldspawn {x} {y} {z}"),
                &["Set the world spawn point", MCRS_NOT_IMPLEMENTED, "Unknown or incomplete command"],
                std::time::Duration::from_secs(20),
            )
            .await
            .map_err(unavailable)?;
        if out.contains(MCRS_NOT_IMPLEMENTED) {
            return Err(unsupported("mcrs does not implement /setworldspawn yet; stop the server to set the spawn in level.dat"));
        }
        let ok = out.contains("Set the world spawn point");
        actor.audit(&app, "world.spawn", Some(&id), &format!("{x} {y} {z}"), json!({"output": out}), ok);
        return Ok(Json(json!({"ok": ok, "live": true, "output": out})));
    }
    if inst.is_alive() {
        return Err(conflict("the server is starting or stopping"));
    }
    edit_offline(&inst, move |ws| {
        ws.level.spawn.pos = [x, y, z];
        ws.level.spawn.dimension = "minecraft:overworld".into();
        // an explicit spawn is final (no spawn search / bonus chest on the next start)
        ws.level.initialized = true;
    })
    .await?;
    actor.audit(&app, "world.spawn", Some(&id), &format!("{x} {y} {z}"), json!({"offline": true}), true);
    Ok(Json(json!({"ok": true, "live": false, "output": format!("spawn set to {x} {y} {z} in level.dat (server stopped)")})))
}
