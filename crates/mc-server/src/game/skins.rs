//! Built-in skin restoring: the mc-server side of `mc-skins` (docs/skins.md, integration contract
//! in crates/mc-skins/README.md). Native port of the SkinRestorer mod's server hooks:
//! login wait (`ServerLoginPacketListenerImplMixin`), join apply (`PlayerListMixin`), `/skin`
//! (`SkinCommand`), live refresh (`PlayerUtils.refreshPlayer`) and the `mcrs:skins/*` RPC methods.

// Command errors are chat components (as in vanilla), which are large; that is fine here.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_protocol::packets::play::{self, info_action};
use mc_protocol::types::Vec3;
use mc_protocol::{Component, GameProfile, ProtoError};
use mc_skins::{ApplyPlan, ReloadError, ServiceDirs, SkinCommand, SkinContext, SkinService, SkinValue, SkinVariant, SkinsConfig};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tracing::{info, warn};
use uuid::Uuid;

use super::Game;
use super::commands::{self, Source};
use crate::net::conn::Conn;
use crate::shared::{RpcError, Shared};

/// The skins integration (held in `admin::Ext`).
pub struct Skins {
    pub svc: SkinService,
    /// `mcrs.toml` (the `[skins]` section is read from and persisted to it).
    toml_path: PathBuf,
    /// Delayed join applies (`join.apply_delay`): (due tick, player).
    pending: Mutex<Vec<(u64, Uuid)>>,
    /// Serialises config changes (file write + live apply).
    config_lock: tokio::sync::Mutex<()>,
    /// The server's `online-mode` was handed to the service (resolves `enabled = "auto"`).
    mode_synced: std::sync::OnceLock<()>,
}

impl Skins {
    /// Read `[skins]` from `<server>/mcrs.toml` (absent → defaults, `enabled = true`).
    pub fn load(server_dir: &Path, world_dir: &Path) -> anyhow::Result<Skins> {
        let toml_path = server_dir.join("mcrs.toml");
        let cfg = read_config(&toml_path)?;
        let dirs = ServiceDirs { server_dir: server_dir.to_path_buf(), world_dir: world_dir.to_path_buf() };
        let svc = SkinService::new(cfg, dirs).map_err(|e| match e {
            ReloadError::Invalid(errs) => {
                anyhow::anyhow!("mcrs.toml [skins]: {}", errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("; "))
            }
            ReloadError::Build(e) => anyhow::anyhow!("mcrs.toml [skins]: {e}"),
        })?;
        let c = svc.config();
        info!("Built-in skin restoring: enabled = {} (storage: {})", c.enabled.as_str(), svc.store().dir().display());
        Ok(Skins {
            svc,
            toml_path,
            pending: Mutex::new(Vec::new()),
            config_lock: tokio::sync::Mutex::new(()),
            mode_synced: std::sync::OnceLock::new(),
        })
    }
}

/// `[skins]` of an `mcrs.toml` file, sanitised like the mod does for files.
fn read_config(path: &Path) -> anyhow::Result<SkinsConfig> {
    let doc = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())),
    };
    let cfg = SkinsConfig::from_toml_document(&doc).map_err(|e| anyhow::anyhow!("{} [skins]: {e}", path.display()))?;
    Ok(cfg.sanitized())
}

fn skins(shared: &Shared) -> Option<&Arc<Skins>> {
    let sk = &shared.ext.get()?.skins;
    // `online-mode` is fixed for the process: hand it to the service before first use
    sk.mode_synced.get_or_init(|| {
        sk.svc.set_online_mode(shared.props.read().online_mode);
        let e = sk.svc.effective();
        info!("Built-in skin restoring is {}: {}", if e.active { "active" } else { "inactive" }, e.reason);
    });
    Some(sk)
}

// ---- profile property helpers -------------------------------------------------------------------

fn to_skin(p: &mc_protocol::profile::Property) -> mc_skins::Property {
    mc_skins::Property { name: p.name.clone(), value: p.value.clone(), signature: p.signature.clone() }
}

fn from_skin(p: mc_skins::Property) -> mc_protocol::profile::Property {
    mc_protocol::profile::Property { name: p.name, value: p.value, signature: p.signature }
}

/// First `textures` property of a profile (`PlayerUtils.getPlayerSkin`).
pub fn current_textures(profile: &GameProfile) -> Option<mc_skins::Property> {
    profile.properties.iter().find(|p| p.name == mc_skins::property::TEXTURES_KEY).map(to_skin)
}

/// Replace every `textures` property (`PlayerUtils.applyRestoredSkin`).
pub fn set_textures(profile: &mut GameProfile, skin: Option<mc_skins::Property>) {
    profile.properties.retain(|p| p.name != mc_skins::property::TEXTURES_KEY);
    if let Some(s) = skin {
        profile.properties.push(from_skin(s));
    }
}

// ---- login / join / disconnect -------------------------------------------------------------------

/// How long a login waits for the skin step when nothing is saved for the player yet. mcrs
/// deviation: SkinRestorer holds the login until the fetch is done (up to `request.timeout`),
/// i.e. a full round trip to Mojang (1-10 s measured) on every join. Here a step that is still
/// running after this budget (or at once, when a saved skin exists) finishes in the background
/// and is applied live with the refresh sequence if the player is online by then; cache, store
/// and local-provider hits complete well within it.
const LOGIN_WAIT: Duration = Duration::from_millis(250);

/// Login hook (after authentication, before `canPlayerLogin`): fetch/refresh the saved skin.
/// The login task waits at most [`LOGIN_WAIT`] (nothing at all for players with a saved skin,
/// which join with it); the tick thread is never blocked. A connection that closes while waiting
/// cancels the step and drops the cached entry.
pub async fn login(shared: &Arc<Shared>, conn: &mut Conn, profile: &GameProfile, deadline: Instant) -> Result<(), ProtoError> {
    let Some(sk) = skins(shared).cloned() else { return Ok(()) };
    if !sk.svc.is_enabled() {
        return Ok(());
    }
    let id = profile.id;
    let wait = if sk.svc.store().has_saved(id) { Duration::ZERO } else { LOGIN_WAIT };
    let mut task = {
        let (sk, name, current) = (sk.clone(), profile.name.clone(), current_textures(profile));
        tokio::spawn(async move {
            sk.svc.on_login(id, &name, current.as_ref()).await;
        })
    };
    let left = deadline.saturating_duration_since(Instant::now()).min(wait);
    let mut watch_close = true;
    let sleep = tokio::time::sleep(left);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            biased;
            _ = &mut task => return Ok(()),
            _ = &mut sleep => {
                finish_in_background(shared.clone(), sk, task, id);
                return Ok(());
            }
            r = conn.r.stream.readable(), if watch_close => {
                // The client sends nothing while it waits for login_finished: readable means EOF
                // (or unexpected data, which stays buffered for the next read).
                let mut b = [0u8; 1];
                let closed = match r {
                    Ok(()) => matches!(conn.r.stream.peek(&mut b).await, Ok(0) | Err(_)),
                    Err(_) => true,
                };
                if closed {
                    task.abort();
                    sk.svc.on_disconnect(id);
                    return Err(ProtoError::Other("connection closed while fetching the skin".into()));
                }
                watch_close = false;
            }
        }
    }
}

/// The login went on without the skin step: when it finishes, give an online player the saved
/// skin (`on_join` + refresh sequence; nothing is sent if it did not change). A player who has
/// not joined yet gets it from the join hook, a pending `join.apply_delay` apply reads it itself.
fn finish_in_background(shared: Arc<Shared>, sk: Arc<Skins>, task: tokio::task::JoinHandle<()>, id: Uuid) {
    tokio::spawn(async move {
        if task.await.is_err() {
            return;
        }
        super::admin::post(&shared, move |g| {
            let Some(i) = g.players.iter().position(|p| p.profile.id == id) else { return };
            if !sk.svc.is_enabled() || sk.pending.lock().iter().any(|(_, u)| *u == id) {
                return;
            }
            if let Some(plan) = sk.svc.on_join(id, current_textures(&g.players[i].profile).as_ref()) {
                apply_plan(g, i, plan);
            }
        });
    });
}

/// Join hook (`PlayerList.placeNewPlayer` head, before the player info is broadcast).
pub fn on_join(g: &Game, p: &mut super::player::Player) {
    let Some(sk) = skins(&g.shared) else { return };
    if !sk.svc.is_enabled() {
        return;
    }
    let delay = sk.svc.config().join.apply_delay;
    if delay > 0 {
        sk.pending.lock().push((g.tick + delay as u64, p.profile.id));
        return;
    }
    if let Some(ApplyPlan::Change { new_textures, .. }) = sk.svc.on_join(p.profile.id, current_textures(&p.profile).as_ref()) {
        set_textures(&mut p.profile, new_textures);
    }
}

/// Disconnect hook (`PlayerList.remove`): evict the in-memory entry; the file stays.
pub fn on_disconnect(g: &Game, id: Uuid) {
    if let Some(sk) = skins(&g.shared) {
        sk.svc.on_disconnect(id);
        sk.pending.lock().retain(|(_, u)| *u != id);
    }
}

/// Delayed join applies whose time has come (vanilla: the mod's ticked scheduler).
pub fn tick(g: &mut Game) {
    let Some(sk) = skins(&g.shared).cloned() else { return };
    let due: Vec<Uuid> = {
        let mut pending = sk.pending.lock();
        if pending.is_empty() {
            return;
        }
        let tick = g.tick;
        let (due, keep): (Vec<_>, Vec<_>) = pending.drain(..).partition(|(t, _)| *t <= tick);
        *pending = keep;
        due.into_iter().map(|(_, u)| u).collect()
    };
    for id in due {
        let Some(i) = g.players.iter().position(|p| p.profile.id == id) else { continue };
        if let Some(plan) = sk.svc.on_join(id, current_textures(&g.players[i].profile).as_ref()) {
            apply_plan(g, i, plan);
        }
    }
}

/// Put a plan into effect for online player `i` (`SkinService.applySkin` tail): replace the
/// profile textures and run the refresh sequence. `true` if something changed.
pub fn apply_plan(g: &mut Game, i: usize, plan: ApplyPlan) -> bool {
    match plan {
        ApplyPlan::Unchanged => false,
        ApplyPlan::Change { new_textures, .. } => {
            set_textures(&mut g.players[i].profile, new_textures);
            if let Some(sk) = skins(&g.shared) {
                let id = g.players[i].profile.id;
                sk.pending.lock().retain(|(_, u)| *u != id);
            }
            refresh_player(g, i);
            true
        }
    }
}

/// vanilla `ClientboundPlayerInfoUpdatePacket.createPlayerInitializing` actions.
const INIT_ACTIONS: u8 = info_action::ADD_PLAYER
    | info_action::INITIALIZE_CHAT
    | info_action::UPDATE_GAME_MODE
    | info_action::UPDATE_LISTED
    | info_action::UPDATE_LATENCY
    | info_action::UPDATE_DISPLAY_NAME
    | info_action::UPDATE_LIST_ORDER
    | info_action::UPDATE_HAT;

/// `PlayerUtils.refreshPlayer`: make every client re-read the changed profile of player `i`.
pub fn refresh_player(g: &mut Game, i: usize) {
    let id = g.players[i].profile.id;
    let eid = g.players[i].entity_id;
    // 1. tab list entry: remove + re-add with the new profile, to everyone
    g.broadcast(&play::PlayerInfoRemove { ids: vec![id] });
    let entry = g.players[i].info_entry(true);
    g.broadcast(&play::PlayerInfoUpdate { actions: INIT_ACTIONS, entries: vec![entry] });
    // 2. re-track the entity both ways: removed now, re-spawned by the entity tracker this tick
    //    (ChunkMap.TrackedEntity.removePlayer / updatePlayer).
    for o in 0..g.players.len() {
        if o == i || !g.players[o].tracking.remove(&eid) {
            continue;
        }
        g.players[o].send(&play::RemoveEntities { ids: vec![eid] });
        let oid = g.players[o].entity_id;
        if g.players[i].tracking.remove(&oid) {
            g.players[i].send(&play::RemoveEntities { ids: vec![oid] });
        }
    }
    // 3. resync the player itself unless dead
    if g.players[i].health <= 0.0 {
        return;
    }
    let spawn = g.spawn_info(&g.players[i]);
    let tick = g.tick;
    let p = &mut g.players[i];
    p.send(&play::BundleDelimiter {});
    // dataToKeep = KEEP_ATTRIBUTES | KEEP_ENTITY_DATA
    p.send(&play::Respawn { spawn, data_to_keep: 3 });
    p.send(&play::GameEvent { event: play::game_event::LEVEL_CHUNKS_LOAD_START, param: 0.0 });
    p.send(&play::BundleDelimiter {});
    let (pos, yr, xr) = (p.pos, p.y_rot, p.x_rot);
    p.teleport(tick, pos, yr, xr);
    // mcrs does not simulate player velocity: the server-side motion of a player is zero.
    p.send(&play::SetEntityMotion { id: eid, movement: Vec3::ZERO });
    // (no vehicles/passengers in mcrs yet)
    p.send(&p.abilities.packet());
    // giveExperiencePoints(0) resends experience; mcrs does not track experience (always 0).
    p.send(&play::SetExperience { progress: 0.0, level: 0, total: 0 });
    let level = p.op_level;
    commands::refresh_permissions(g, i, level);
    super::admin::send_level_info(g, i);
    let p = &mut g.players[i];
    // sendAllPlayerInfo: inventory, (resetSentInfo → health/food), selected slot
    super::inventory::send_all(p);
    p.send(&play::SetHealth { health: p.health, food: p.food, saturation: p.saturation });
    p.send(&play::SetHeldSlot { slot: p.selected as i32 });
    // (no mob effects in mcrs yet)
}

// ---- /skin -----------------------------------------------------------------------------------

/// SkinRestorer messages (`Translation`): translatable key + the mod's English fallback.
mod msg {
    pub const AFFECTED: (&str, &str) = ("skinrestorer.command.skin.affected_players", "Applied skin changes for %s");
    pub const RESTORED: (&str, &str) = ("skinrestorer.command.skin.restored_players", "Restored original skin for %s");
    pub const SAVED_OFFLINE: (&str, &str) = ("skinrestorer.command.skin.saved_for_offline", "Saved skin for %s, applies on next join");
    pub const CLEARED_OFFLINE: (&str, &str) = ("skinrestorer.command.skin.cleared_for_offline", "Removed saved skin for %s");
    pub const NO_CHANGES: (&str, &str) = ("skinrestorer.command.skin.no_changes", "No skin changes");
    pub const FAILED: (&str, &str) = ("skinrestorer.command.skin.failed", "Failed to change skin: %s");
    pub const OK: (&str, &str) = ("skinrestorer.command.skin.ok", "Skin changed");
    pub const LOADING: (&str, &str) = ("skinrestorer.command.skin.loading", "Loading skin...");
    pub const RELOADED: (&str, &str) = ("skinrestorer.command.skin.config_reloaded", "Config has been reloaded");
}

/// `Component.translatableWithFallback`.
fn tr_fb((key, fallback): (&str, &str), with: Vec<Component>) -> Component {
    Component {
        content: mc_protocol::text::Content::Translatable { key: key.into(), fallback: Some(fallback.into()), with },
        ..Default::default()
    }
}

/// A `/skin` target (`SkinTarget`): profile id + display name.
#[derive(Clone, Debug)]
struct Target {
    id: Uuid,
    name: String,
}

/// Who ran the command, stable across the async fetch (player indices are not).
#[derive(Clone, Debug)]
enum Sender {
    Console,
    Player(Uuid),
}

impl Sender {
    fn of(g: &Game, src: Source) -> Sender {
        match src {
            Source::Console => Sender::Console,
            Source::Player(i) => Sender::Player(g.players[i].profile.id),
        }
    }
    /// The live source, `None` when the player left meanwhile.
    fn source(&self, g: &Game) -> Option<Source> {
        match self {
            Sender::Console => Some(Source::Console),
            Sender::Player(id) => g.players.iter().position(|p| p.profile.id == *id).map(Source::Player),
        }
    }
}

/// Whether `/skin` is shown to a sender with `level` (`requires(canUseSkinCommand || canUseConfigCommand)`).
pub fn command_visible(shared: &Shared, level: i32) -> Option<Arc<SkinsConfig>> {
    let sk = skins(shared)?;
    let cfg = sk.svc.config();
    mc_skins::command::command_visible(&cfg.command, level).then_some(cfg)
}

/// Provider names offered by `/skin set` (for the command tree).
pub fn command_syntax(shared: &Shared) -> Option<mc_skins::CommandSyntax> {
    skins(shared).map(|s| s.svc.command_syntax())
}

/// `/skin ...` (everything after `skin`).
pub fn execute(g: &mut Game, src: Source, level: i32, rest: &str) -> Result<(), Component> {
    let Some(sk) = skins(&g.shared).cloned() else {
        return Err(Component::text("built-in skin restoring is not available"));
    };
    let cmd = sk.svc.parse_command(rest).map_err(|e| Component::text(e.to_string()))?;
    let cfg = sk.svc.config();
    if let Err(e) = cmd.authorize(&cfg.command, level) {
        // vanilla Brigadier hides nodes whose `requires` fails
        return Err(match e {
            mc_skins::CommandError::TargetsPermission { .. } => Component::translatable("command.unknown.argument", vec![]),
            _ => Component::translatable("command.unknown.command", vec![]),
        });
    }
    if !sk.svc.is_enabled() && cmd != SkinCommand::ConfigReload {
        let e = sk.svc.effective();
        return Err(Component::text(format!("built-in skin restoring is inactive: {} (mcrs.toml [skins] enabled)", e.reason)));
    }
    let sender = Sender::of(g, src);
    let self_target = || match src {
        Source::Player(i) => Ok(Target { id: g.players[i].profile.id, name: g.players[i].profile.name.clone() }),
        Source::Console => Err(Component::translatable("permissions.requires.player", vec![])),
    };
    match &cmd {
        SkinCommand::Set { .. } | SkinCommand::Clear { .. } => {
            let by_op = cmd.targets().is_some();
            let targets = match cmd.targets() {
                Some(t) => resolve_targets(g, src, t)?,
                None => vec![self_target()?],
            };
            let ctx = cmd.context().expect("set/clear have a context");
            start_set(g, src, sender, targets, ctx, true, by_op);
            Ok(())
        }
        SkinCommand::Reset { targets } => {
            let by_op = targets.is_some();
            let targets = match targets {
                Some(t) => resolve_targets(g, src, t)?,
                None => vec![self_target()?],
            };
            let mut updated = Vec::new();
            for t in targets {
                let online = g.players.iter().position(|p| p.profile.id == t.id);
                let current = online.and_then(|i| current_textures(&g.players[i].profile));
                match sk.svc.reset(t.id, current.as_ref()) {
                    Ok(None) => {}
                    Ok(Some(plan)) => {
                        if let Some(i) = online {
                            apply_plan(g, i, plan);
                        }
                        updated.push(t);
                    }
                    Err(e) => warn!("failed to reset the skin of {}: {e}", t.name),
                }
            }
            respond(g, src, &updated, by_op, msg::RESTORED, msg::CLEARED_OFFLINE);
            Ok(())
        }
        SkinCommand::Refresh => {
            let me = self_target()?;
            let i = g.players.iter().position(|p| p.profile.id == me.id).expect("sender is online");
            let has = current_textures(&g.players[i].profile).is_some();
            if let Some((ctx, save)) = sk.svc.refresh_context(me.id, &me.name, has) {
                start_set(g, src, sender, vec![me], ctx, save, false);
            }
            Ok(())
        }
        SkinCommand::ConfigReload => {
            let cfg = read_config(&sk.toml_path).map_err(|e| Component::text(format!("{e:#}")))?;
            reconfigure(g, &sk, cfg).map_err(|e| Component::text(e.message))?;
            commands::feedback(g, src, tr_fb(msg::RELOADED, vec![]), true);
            Ok(())
        }
    }
}

/// `SkinCommand.resolveTargets`: exact UUID; in offline mode a valid name (online player or
/// offline UUID); otherwise selectors / online names / the profile cache.
fn resolve_targets(g: &Game, src: Source, arg: &str) -> Result<Vec<Target>, Component> {
    let name_of = |id: Uuid| -> String {
        g.players
            .iter()
            .find(|p| p.profile.id == id)
            .map(|p| p.profile.name.clone())
            .or_else(|| g.shared.lists.lock().usercache.entries.iter().find(|e| e.uuid == id.to_string()).map(|e| e.name.clone()))
            .unwrap_or_else(|| id.to_string())
    };
    if arg.len() == 36
        && let Ok(id) = Uuid::parse_str(arg)
        && id.to_string().eq_ignore_ascii_case(arg)
    {
        return Ok(vec![Target { id, name: name_of(id) }]);
    }
    let online = |i: usize| Target { id: g.players[i].profile.id, name: g.players[i].profile.name.clone() };
    if let Some(sel) = arg.strip_prefix('@') {
        let all: Vec<usize> = (0..g.players.len()).collect();
        let picked: Vec<usize> = match sel {
            "a" | "e" => all,
            "s" | "p" => match src {
                Source::Player(i) => vec![i],
                Source::Console if sel == "p" => all.into_iter().take(1).collect(),
                Source::Console => vec![],
            },
            "r" => {
                use rand::seq::SliceRandom;
                all.choose(&mut rand::thread_rng()).copied().into_iter().collect()
            }
            _ => return Err(Component::translatable("argument.entity.selector.unknown", vec![Component::text(arg.to_owned())])),
        };
        if picked.is_empty() {
            return Err(Component::translatable("argument.entity.notfound.player", vec![]));
        }
        return Ok(picked.into_iter().map(online).collect());
    }
    if let Some(i) = g.find_player(arg) {
        return Ok(vec![online(i)]);
    }
    if !g.shared.props.read().online_mode {
        if mc_protocol::profile::is_valid_player_name(arg) {
            // SkinTarget.byOfflineName
            return Ok(vec![Target { id: mc_protocol::profile::offline_uuid(arg), name: arg.to_owned() }]);
        }
        return Err(Component::translatable("argument.player.unknown", vec![]));
    }
    if let Some((id, name)) = g.shared.lists.lock().usercache.by_name(arg) {
        return Ok(vec![Target { id, name }]);
    }
    Err(Component::translatable("argument.player.unknown", vec![]))
}

/// `SkinCommand.setSubcommand` → `SkinService.setSkinAsync`: "loading", fetch off the tick
/// thread, then apply on the tick thread and answer the sender.
fn start_set(g: &Game, src: Source, sender: Sender, targets: Vec<Target>, ctx: SkinContext, save: bool, by_op: bool) {
    let Some(ext) = g.shared.ext.get() else { return };
    commands::reply(g, src, tr_fb(msg::LOADING, vec![]));
    let shared = g.shared.clone();
    let sk = ext.skins.clone();
    ext.rt.spawn(async move {
        let r = sk.svc.fetch(&ctx).await;
        super::admin::post(&shared, move |g| {
            let src = sender.source(g);
            match r {
                Err(e) => {
                    warn!("Failed to set skin '{}:{}': {e}", ctx.provider, ctx.argument.as_deref().unwrap_or(""));
                    if let Some(src) = src {
                        commands::reply(g, src, tr_fb(msg::FAILED, vec![Component::text(e.to_string())]).color("red"));
                    }
                }
                Ok(value) => {
                    let accepted = apply_value(g, &sk, &targets, value, save);
                    if let Some(src) = src {
                        respond(g, src, &accepted, by_op, msg::AFFECTED, msg::SAVED_OFFLINE);
                    }
                }
            }
        });
    });
}

/// `SkinService.applySkin(server, targets, value, save)`: the targets that changed.
fn apply_value(g: &mut Game, sk: &Skins, targets: &[Target], value: SkinValue, save: bool) -> Vec<Target> {
    let mut accepted = Vec::new();
    for t in targets {
        match g.players.iter().position(|p| p.profile.id == t.id) {
            Some(i) => {
                let current = current_textures(&g.players[i].profile);
                match sk.svc.apply_online(t.id, current.as_ref(), value.clone(), save) {
                    Ok(plan) => {
                        if apply_plan(g, i, plan) {
                            accepted.push(t.clone());
                        }
                    }
                    Err(e) => warn!("failed to save the skin of {}: {e}", t.name),
                }
            }
            None if save => match sk.svc.save_offline(t.id, value.clone()) {
                Ok(true) => accepted.push(t.clone()),
                Ok(false) => {}
                Err(e) => warn!("failed to save the skin of {}: {e}", t.name),
            },
            None => {}
        }
    }
    accepted
}

/// `SkinCommand.sendResponse`.
fn respond(g: &Game, src: Source, updated: &[Target], by_op: bool, online_key: (&str, &str), offline_key: (&str, &str)) {
    let c = if updated.is_empty() {
        tr_fb(msg::NO_CHANGES, vec![])
    } else if !by_op {
        tr_fb(msg::OK, vec![])
    } else {
        let any_online = updated.iter().any(|t| g.players.iter().any(|p| p.profile.id == t.id));
        let names = updated.iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(", ");
        tr_fb(if any_online { online_key } else { offline_key }, vec![Component::text(names)])
    };
    commands::feedback(g, src, c, true);
}

// ---- configuration ----------------------------------------------------------------------------

/// Apply a new config live (tick thread): `enabled` transitions restore/apply skins of online
/// players (README §6) and every player gets a fresh command tree.
fn reconfigure(g: &mut Game, sk: &Skins, cfg: SkinsConfig) -> Result<Vec<mc_skins::FieldError>, RpcError> {
    let was = sk.svc.is_enabled();
    let warnings = sk.svc.reload(cfg).map_err(reload_error)?;
    let now = sk.svc.is_enabled();
    if was && !now {
        sk.pending.lock().clear();
        for i in 0..g.players.len() {
            let id = g.players[i].profile.id;
            if let Some(plan) = sk.svc.on_disable(id, current_textures(&g.players[i].profile).as_ref()) {
                apply_plan(g, i, plan);
            }
        }
    } else if !was && now {
        for i in 0..g.players.len() {
            let id = g.players[i].profile.id;
            if let Some(plan) = sk.svc.on_join(id, current_textures(&g.players[i].profile).as_ref()) {
                apply_plan(g, i, plan);
            }
        }
    }
    for i in 0..g.players.len() {
        let lvl = g.players[i].op_level;
        let pkt = commands::commands_packet_for(&g.shared, lvl);
        g.players[i].send(&pkt);
    }
    Ok(warnings)
}

fn reload_error(e: ReloadError) -> RpcError {
    match e {
        ReloadError::Invalid(errs) => RpcError {
            code: -32602,
            message: errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("; "),
            data: Some(serde_json::to_value(&errs).unwrap_or(Value::Null)),
        },
        ReloadError::Build(e) => RpcError::internal(e.to_string()),
    }
}

/// Replace the `[skins]` tables of an `mcrs.toml` document with `section`, keeping everything
/// else byte for byte. Refuses documents that define `skins` with root dotted keys / inline tables.
pub fn replace_skins_section(doc: &str, section: &str) -> Result<String, String> {
    let mut out = String::with_capacity(doc.len() + section.len());
    let mut in_skins = false;
    let mut in_root = true;
    for line in doc.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') {
            in_root = false;
            let name = t.trim_start_matches('[').split(']').next().unwrap_or("").trim().trim_matches('"');
            in_skins = name == "skins" || name.starts_with("skins.");
            if in_skins {
                continue;
            }
        } else if in_root {
            let key = t.split(['=', '.']).next().unwrap_or("").trim().trim_matches('"');
            if key == "skins" {
                return Err("mcrs.toml defines `skins` as a root key; move it into a [skins] table".into());
            }
        }
        if !in_skins {
            out.push_str(line);
        }
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(section.trim_end());
    out.push('\n');
    // The result must still be a valid document whose [skins] reads back as written.
    toml::from_str::<toml::Table>(&out).map_err(|e| format!("rewriting mcrs.toml would produce invalid TOML: {e}"))?;
    Ok(out)
}

fn persist_config(path: &Path, cfg: &SkinsConfig) -> Result<(), RpcError> {
    let doc = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(RpcError::internal(format!("reading {}: {e}", path.display()))),
    };
    let section = cfg.to_toml_section().map_err(|e| RpcError::internal(e.to_string()))?;
    let new = replace_skins_section(&doc, &section).map_err(RpcError::internal)?;
    let back = SkinsConfig::from_toml_document(&new).map_err(|e| RpcError::internal(e.to_string()))?;
    if back.sanitized() != cfg.clone().sanitized() {
        return Err(RpcError::internal("mcrs.toml [skins] did not read back identically; not written"));
    }
    let tmp = path.with_extension("toml.tmp");
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| RpcError::internal(format!("writing {}: {e}", path.display())))
}

// ---- mcrs:skins/* (async, off the tick thread) ---------------------------------------------------

fn config_json(sk: &Skins) -> Value {
    let cfg = sk.svc.config();
    json!({ "config": cfg.redacted().to_json(), "warnings": cfg.warnings(), "effective": sk.svc.effective() })
}

/// A `player` param resolved to (uuid, name, online).
async fn resolve_player(shared: &Arc<Shared>, params: &Value) -> Result<(Uuid, String, bool), RpcError> {
    let who = params
        .get("player")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("missing parameter 'player' (name or uuid)"))?
        .to_owned();
    super::admin::on_tick(shared, move |g| {
        if let Some(i) = super::admin::find_online(g, &who) {
            return Ok((g.players[i].profile.id, g.players[i].profile.name.clone(), true));
        }
        if let Ok(id) = Uuid::parse_str(&who) {
            let name = g.shared.lists.lock().usercache.entries.iter().find(|e| e.uuid == id.to_string()).map(|e| e.name.clone());
            return Ok((id, name.unwrap_or_else(|| id.to_string()), false));
        }
        if let Some((id, name)) = g.shared.lists.lock().usercache.by_name(&who) {
            return Ok((id, name, false));
        }
        if !g.shared.props.read().online_mode && mc_protocol::profile::is_valid_player_name(&who) {
            return Ok((mc_protocol::profile::offline_uuid(&who), who.clone(), false));
        }
        Err(RpcError::invalid_params(format!("unknown player {who}")))
    })
    .await?
}

fn details(sk: &Skins, id: Uuid) -> Value {
    sk.svc.describe(id).map(|d| serde_json::to_value(d).unwrap_or(Value::Null)).unwrap_or(Value::Null)
}

/// Apply a fetched/signed value to a player (online: live; offline: saved). `changed`.
async fn set_value(shared: &Arc<Shared>, sk: &Arc<Skins>, id: Uuid, name: String, value: SkinValue) -> Result<bool, RpcError> {
    let sk2 = sk.clone();
    super::admin::on_tick(shared, move |g| {
        let t = Target { id, name };
        !apply_value(g, &sk2, &[t], value, true).is_empty()
    })
    .await
}

fn fetch_error(e: mc_skins::SkinError) -> RpcError {
    match e {
        mc_skins::SkinError::InvalidArgument(m) => RpcError::invalid_params(m),
        mc_skins::SkinError::UnknownProvider(p) => RpcError::invalid_params(format!("unknown skin provider {p}")),
        e => RpcError::internal(format!("failed to fetch the skin: {e}")),
    }
}

/// Largest accepted base64 PNG upload (the PNG itself is capped at 1 MiB by mc-skins).
const MAX_UPLOAD_B64: usize = 1_400_000;

pub async fn rpc(shared: Arc<Shared>, method: &str, params: Value) -> Result<Value, RpcError> {
    let sk = skins(&shared).cloned().ok_or_else(|| RpcError::internal("built-in skin restoring is not available"))?;
    match method {
        "mcrs:skins/config" => Ok(config_json(&sk)),
        "mcrs:skins/config/set" => {
            let raw = match &params {
                Value::Array(a) if a.len() == 1 => a[0].clone(),
                Value::Object(o) => o.get("config").cloned().ok_or_else(|| RpcError::invalid_params("missing parameter 'config'"))?,
                _ => return Err(RpcError::invalid_params("expected {\"config\": {...}}")),
            };
            let mut cfg = SkinsConfig::from_json(raw).map_err(|e| RpcError::invalid_params(e.to_string()))?;
            let _guard = sk.config_lock.lock().await;
            cfg.keep_secrets_from(&sk.svc.config());
            let errs = cfg.validate();
            if !errs.is_empty() {
                return Err(reload_error(ReloadError::Invalid(errs)));
            }
            let path = sk.toml_path.clone();
            let to_write = cfg.clone();
            tokio::task::spawn_blocking(move || persist_config(&path, &to_write))
                .await
                .map_err(|e| RpcError::internal(e.to_string()))??;
            let sk2 = sk.clone();
            super::admin::on_tick(&shared, move |g| reconfigure(g, &sk2, cfg)).await??;
            info!("Skins configuration updated over the management protocol");
            Ok(config_json(&sk))
        }
        "mcrs:skins/get" => {
            let (id, _, _) = resolve_player(&shared, &params).await?;
            let sk2 = sk.clone();
            tokio::task::spawn_blocking(move || details(&sk2, id)).await.map_err(|e| RpcError::internal(e.to_string()))
        }
        "mcrs:skins/set" | "mcrs:skins/upload" => {
            let (id, name, _) = resolve_player(&shared, &params).await?;
            let variant = match params.get("variant") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    Some(SkinVariant::parse(s).ok_or_else(|| RpcError::invalid_params("variant must be classic or slim"))?)
                }
                Some(_) => return Err(RpcError::invalid_params("variant must be classic or slim")),
            };
            let value = if method == "mcrs:skins/upload" {
                use base64::Engine;
                let b64 = params
                    .get("png")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("missing parameter 'png' (base64)"))?;
                if b64.len() > MAX_UPLOAD_B64 {
                    return Err(RpcError::invalid_params("png is larger than 1 MiB"));
                }
                let png = base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .map_err(|e| RpcError::invalid_params(format!("png is not valid base64: {e}")))?;
                sk.svc.sign_png(png, variant).await.map_err(fetch_error)?
            } else {
                let provider = params
                    .get("provider")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid_params("missing parameter 'provider'"))?;
                if sk.svc.providers().get(provider).is_none() {
                    return Err(RpcError::invalid_params(format!("unknown skin provider {provider}")));
                }
                let argument = params.get("argument").and_then(Value::as_str).map(str::to_owned);
                if argument.as_deref().is_none_or(str::is_empty) && provider != mc_skins::config::names::EMPTY {
                    return Err(RpcError::invalid_params("missing parameter 'argument'"));
                }
                sk.svc.fetch(&SkinContext::new(provider, argument, variant)).await.map_err(fetch_error)?
            };
            let changed = set_value(&shared, &sk, id, name, value).await?;
            let sk2 = sk.clone();
            let skin = tokio::task::spawn_blocking(move || details(&sk2, id)).await.map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({ "changed": changed, "skin": skin }))
        }
        "mcrs:skins/reset" => {
            let (id, _, _) = resolve_player(&shared, &params).await?;
            let sk2 = sk.clone();
            let changed = super::admin::on_tick(&shared, move |g| {
                let online = g.players.iter().position(|p| p.profile.id == id);
                let current = online.and_then(|i| current_textures(&g.players[i].profile));
                match sk2.svc.reset(id, current.as_ref()) {
                    Ok(None) => Ok(false),
                    Ok(Some(plan)) => {
                        if let Some(i) = online {
                            apply_plan(g, i, plan);
                        }
                        Ok(true)
                    }
                    Err(e) => Err(RpcError::internal(e.to_string())),
                }
            })
            .await??;
            Ok(json!({ "changed": changed }))
        }
        "mcrs:skins/list" => {
            let sk2 = sk.clone();
            let list = tokio::task::spawn_blocking(move || sk2.svc.list()).await.map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({ "skins": list }))
        }
        _ => Err(RpcError::not_found(format!("Method not found: {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_only_the_skins_tables() {
        let doc = "# engine\n[threads]\nio-threads = 3\n\n[skins]\nenabled = true\n\n[skins.command]\nenabled = false\n\n\
                   [[skins.providers.collection.sources]]\npath = \"a.png\"\n\n[limits]\nview-distance-cap = 16\n";
        let cfg = SkinsConfig { enabled: mc_skins::config::Enabled::Off, ..SkinsConfig::default() };
        let out = replace_skins_section(doc, &cfg.to_toml_section().unwrap()).unwrap();
        assert!(out.starts_with("# engine\n[threads]\nio-threads = 3\n"));
        assert!(out.contains("[limits]\nview-distance-cap = 16\n"));
        assert!(!out.contains("a.png"));
        assert_eq!(out.matches("[skins]").count(), 1);
        let back = SkinsConfig::from_toml_document(&out).unwrap();
        assert_eq!(back.enabled, mc_skins::config::Enabled::Off);
        assert!(back.command.enabled, "old [skins.command] dropped");
        // engine settings are untouched
        let t: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(t["limits"]["view-distance-cap"].as_integer(), Some(16));
    }

    #[test]
    fn creates_a_document_and_refuses_root_keys() {
        let cfg = SkinsConfig::default();
        let s = cfg.to_toml_section().unwrap();
        let out = replace_skins_section("", &s).unwrap();
        assert_eq!(SkinsConfig::from_toml_document(&out).unwrap().enabled, mc_skins::config::Enabled::Auto);
        assert!(out.contains("enabled = \"auto\""), "{out}");
        assert!(replace_skins_section("skins.enabled = false\n", &s).is_err());
        assert!(replace_skins_section("skins = { enabled = false }\n", &s).is_err());
    }

    #[test]
    fn textures_replacement_keeps_other_properties() {
        let mut p = GameProfile::offline("Steve");
        p.properties.push(mc_protocol::profile::Property { name: "other".into(), value: "x".into(), signature: None });
        assert!(current_textures(&p).is_none());
        set_textures(&mut p, Some(mc_skins::Property::textures("abc", Some("sig".into()))));
        assert_eq!(current_textures(&p).unwrap().value, "abc");
        assert_eq!(p.properties.len(), 2);
        set_textures(&mut p, None);
        assert_eq!(p.properties.len(), 1);
        assert_eq!(p.properties[0].name, "other");
    }
}
