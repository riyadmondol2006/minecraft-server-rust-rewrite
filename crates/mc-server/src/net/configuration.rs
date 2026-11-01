//! Configuration phase. vanilla: ServerConfigurationPacketListenerImpl and its tasks
//! (SynchronizeRegistriesTask, ServerCodeOfConductConfigurationTask,
//! ServerResourcePackConfigurationTask, JoinWorldTask).

use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_protocol::packets::config::{self as cp, ClientInformation, KnownPack};
use mc_protocol::packets::{play, split_id};
use mc_protocol::{Component, GameProfile, ProtoError, encode_packet};
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::conn::{Conn, Outbound, run_writer};
use crate::shared::{GameMsg, JoinRequest, Shared};

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Configuration must complete within this time (vanilla relies on keep-alive timeouts).
const CONFIG_TIMEOUT: Duration = Duration::from_secs(120);

enum Task {
    KnownPacks,
    CodeOfConduct,
    ResourcePack,
    JoinWorld,
}

pub async fn configuration_phase(
    shared: Arc<Shared>,
    mut conn: Conn,
    profile: GameProfile,
    transferred: bool,
) -> Result<(), ProtoError> {
    let mut info = ClientInformation::default();
    // vanilla: startConfiguration
    conn.send(&cp::CustomPayload { channel: "minecraft:brand".into(), data: cp::brand_payload("mcrs") }).await?;
    conn.send(&cp::UpdateEnabledFeatures { features: vec!["minecraft:vanilla".into()] }).await?;
    let requested = vec![KnownPack::vanilla_core()];

    let mut tasks = vec![Task::KnownPacks];
    let (coc_enabled, pack) = {
        let p = shared.props.read();
        let pack = (!p.resource_pack.is_empty()).then(|| {
            (p.resource_pack.clone(), p.resource_pack_sha1.clone(), p.require_resource_pack, p.resource_pack_prompt.clone(), p.resource_pack_id.clone())
        });
        (p.enable_code_of_conduct, pack)
    };
    let coc = if coc_enabled { read_codes_of_conduct(&shared.dir) } else { Vec::new() };
    if !coc.is_empty() {
        tasks.push(Task::CodeOfConduct);
    }
    if pack.is_some() {
        tasks.push(Task::ResourcePack);
    }
    tasks.push(Task::JoinWorld);
    let mut tasks = tasks.into_iter();
    let mut current = tasks.next();
    start_task(&mut conn, current.as_ref(), &requested, &coc, &info, pack.as_ref()).await?;

    let deadline = Instant::now() + CONFIG_TIMEOUT;
    let mut last_keepalive = Instant::now();
    let mut pending_keepalive: Option<i64> = None;
    loop {
        if Instant::now() > deadline {
            return Err(ProtoError::Other("configuration timed out".into()));
        }
        let read = tokio::time::timeout(Duration::from_secs(1), conn.read_payload()).await;
        if last_keepalive.elapsed() >= KEEPALIVE_INTERVAL {
            if pending_keepalive.is_some() {
                conn.send(&cp::Disconnect { reason: Component::translatable("disconnect.timeout", vec![]) }).await?;
                return Ok(());
            }
            let id = chrono::Utc::now().timestamp_millis();
            pending_keepalive = Some(id);
            last_keepalive = Instant::now();
            conn.send(&cp::KeepAlive { id }).await?;
        }
        let payload = match read {
            Ok(r) => r?,
            Err(_) => continue,
        };
        let (id, body) = split_id(&payload)?;
        let packet = cp::Serverbound::decode(id, body)?;
        match packet {
            cp::Serverbound::ClientInformationS(c) => info = c.info,
            cp::Serverbound::CustomPayloadS(p) => {
                if p.channel == "minecraft:brand" {
                    let brand = mc_protocol::Reader::new(&p.data).string(32767).unwrap_or_default();
                    debug!("{} client brand: {brand}", profile.name);
                }
            }
            cp::Serverbound::KeepAliveS(k) => {
                if pending_keepalive == Some(k.id) {
                    pending_keepalive = None;
                } else {
                    conn.send(&cp::Disconnect { reason: Component::translatable("disconnect.timeout", vec![]) }).await?;
                    return Ok(());
                }
            }
            cp::Serverbound::SelectKnownPacksS(sel) => {
                if !matches!(current, Some(Task::KnownPacks)) {
                    return Err(ProtoError::Other("Unexpected response from client: received pack selection".into()));
                }
                // vanilla: SynchronizeRegistriesTask.handleResponse — contents may be omitted only
                // if the client knows exactly the requested packs.
                if sel.packs != requested {
                    warn!(
                        "{} does not have the vanilla core pack {:?}; full registry data is unimplemented",
                        profile.name, sel.packs
                    );
                    let reason = Component::text(
                        "mcrs: this server requires an unmodified Minecraft 26.3 client (vanilla core data pack)",
                    );
                    conn.send(&cp::Disconnect { reason }).await?;
                    return Ok(());
                }
                for r in &shared.data.registry_packets {
                    conn.w.queue_payload(&encode_packet(r))?;
                }
                conn.w.queue_payload(&encode_packet(&shared.data.tags_packet))?;
                conn.w.flush().await?;
                current = tasks.next();
                start_task(&mut conn, current.as_ref(), &requested, &coc, &info, pack.as_ref()).await?;
            }
            cp::Serverbound::AcceptCodeOfConduct(_) => {
                if !matches!(current, Some(Task::CodeOfConduct)) {
                    return Err(ProtoError::Other("unexpected code of conduct acceptance".into()));
                }
                current = tasks.next();
                start_task(&mut conn, current.as_ref(), &requested, &coc, &info, pack.as_ref()).await?;
            }
            cp::Serverbound::ResourcePackResponse(r) => {
                // vanilla: DECLINED with a required pack disconnects
                if r.action == 1 && pack.as_ref().is_some_and(|p| p.2) {
                    info!("Disconnecting {} due to resource pack {} rejection", profile.name, r.id);
                    let reason = Component::translatable("multiplayer.requiredTexturePrompt.disconnect", vec![]);
                    conn.send(&cp::Disconnect { reason }).await?;
                    return Ok(());
                }
                let terminal = !matches!(r.action, 3 | 4);
                if terminal && matches!(current, Some(Task::ResourcePack)) {
                    current = tasks.next();
                    start_task(&mut conn, current.as_ref(), &requested, &coc, &info, pack.as_ref()).await?;
                }
            }
            cp::Serverbound::FinishConfigurationS(_) => {
                if !matches!(current, Some(Task::JoinWorld)) {
                    return Err(ProtoError::Other("Unexpected request for task finish".into()));
                }
                break;
            }
            cp::Serverbound::CookieResponse(_) => {
                return Err(ProtoError::Other("multiplayer.disconnect.unexpected_query_response".into()));
            }
            cp::Serverbound::Pong(_) | cp::Serverbound::Unhandled(_) => {}
        }
    }

    // vanilla: handleConfigurationFinished — re-check duplicates and login permission.
    if shared.online.read().iter().any(|p| p.id == profile.id) {
        let reason = Component::translatable("multiplayer.disconnect.duplicate_login", vec![]);
        conn.w.queue_payload(&encode_packet(&play::Disconnect { reason }))?;
        conn.w.flush().await?;
        return Ok(());
    }
    if let Some(reason) = super::login::can_player_login(&shared, conn.addr, &profile) {
        conn.w.queue_payload(&encode_packet(&play::Disconnect { reason }))?;
        conn.w.flush().await?;
        return Ok(());
    }
    enter_play(shared, conn, profile, info, transferred).await
}

async fn start_task(
    conn: &mut Conn,
    task: Option<&Task>,
    requested: &[KnownPack],
    coc: &[(String, String)],
    info: &ClientInformation,
    pack: Option<&(String, String, bool, String, String)>,
) -> Result<(), ProtoError> {
    match task {
        Some(Task::KnownPacks) => conn.send(&cp::SelectKnownPacksC { packs: requested.to_vec() }).await,
        Some(Task::CodeOfConduct) => {
            // vanilla: pick the client's language, then en_us, then any
            let lang = info.language.to_lowercase();
            let text = coc
                .iter()
                .find(|(l, _)| *l == lang)
                .or_else(|| coc.iter().find(|(l, _)| l == "en_us"))
                .or_else(|| coc.first())
                .map(|(_, t)| t.clone())
                .unwrap_or_default();
            conn.send(&cp::CodeOfConduct { text }).await
        }
        Some(Task::ResourcePack) => {
            let (url, sha1, required, prompt, id) = pack.expect("resource pack task without pack");
            let id = Uuid::parse_str(id).unwrap_or_else(|_| uuid_from_url(url));
            let prompt = (!prompt.is_empty())
                .then(|| serde_json::from_str::<serde_json::Value>(prompt).ok())
                .flatten()
                .and_then(|v| Component::from_json(&v).ok());
            conn.send(&cp::ResourcePackPush { id, url: url.clone(), hash: sha1.clone(), required: *required, prompt })
                .await
        }
        Some(Task::JoinWorld) => conn.send(&cp::FinishConfiguration {}).await,
        None => Ok(()),
    }
}

/// vanilla: UUID.nameUUIDFromBytes(url) when resource-pack-id is missing.
fn uuid_from_url(url: &str) -> Uuid {
    use md5::{Digest, Md5};
    let mut b: [u8; 16] = Md5::digest(url.as_bytes()).into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b)
}

/// vanilla: DedicatedServer.readCodeOfConducts — `codeofconduct/<lang>.txt`
fn read_codes_of_conduct(dir: &std::path::Path) -> Vec<(String, String)> {
    let path = dir.join("codeofconduct");
    let Ok(rd) = std::fs::read_dir(&path) else {
        warn!("enable-code-of-conduct is true but {} does not exist", path.display());
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(lang) = name.strip_suffix(".txt") {
            // Refuse symlinks pointing outside the folder, like vanilla.
            match std::fs::canonicalize(e.path()) {
                Ok(real) if real.parent() == std::fs::canonicalize(&path).ok().as_deref() => {}
                _ => continue,
            }
            if let Ok(text) = std::fs::read_to_string(e.path()) {
                let joined = text.lines().collect::<Vec<_>>().join("\n");
                out.push((lang.to_lowercase(), strip_color(&joined)));
            }
        }
    }
    out
}

/// vanilla: StringUtil.stripColor (removes `§x` codes)
fn strip_color(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '§' {
            it.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Hand the connection to the tick thread: spawn the writer task and run the reader loop.
async fn enter_play(
    shared: Arc<Shared>,
    conn: Conn,
    profile: GameProfile,
    info: ClientInformation,
    transferred: bool,
) -> Result<(), ProtoError> {
    let Conn { mut r, w, addr } = conn;
    let (out, rx) = Outbound::new();
    tokio::spawn(run_writer(w, rx, out.clone()));
    let conn_id = shared.next_conn_id();
    let _ = shared.to_game.send(GameMsg::Join(Box::new(JoinRequest {
        conn: conn_id,
        profile: profile.clone(),
        info,
        out: out.clone(),
        addr,
        transferred,
    })));
    // vanilla: RateKickingConnection (rate-limit packets/second, 0 = off)
    let rate_limit = shared.props.read().rate_limit;
    let mut window_start = Instant::now();
    let mut window_count = 0i32;
    let reason = loop {
        let payload = match r.read_payload().await {
            Ok(p) => p,
            Err(e) => break e.to_string(),
        };
        if rate_limit > 0 {
            if window_start.elapsed() >= Duration::from_secs(1) {
                window_start = Instant::now();
                window_count = 0;
            }
            window_count += 1;
            if window_count > rate_limit {
                warn!("Player exceeded rate-limit (sent {window_count} packets per second)");
                out.disconnect(Component::translatable("disconnect.exceeded_packet_rate", vec![]));
                break "exceeded packet rate".into();
            }
        }
        let (id, body) = match split_id(&payload) {
            Ok(v) => v,
            Err(e) => break e.to_string(),
        };
        match play::Serverbound::decode(id, body) {
            Ok(packet) => {
                if shared.to_game.send(GameMsg::Packet { conn: conn_id, packet: Box::new(packet) }).is_err() {
                    break "server stopped".into();
                }
            }
            Err(e) => {
                let name = mc_data::packets::play::serverbound::NAMES.get(id as usize).copied().unwrap_or("?");
                // vanilla: "Internal Exception: DecoderException: Failed to decode packet ..."
                let msg = format!("Failed to decode packet 'serverbound/{name}': {e}");
                out.disconnect(Component::translatable("disconnect.genericReason", vec![Component::text(msg.clone())]));
                break msg;
            }
        }
        if out.is_closed() {
            break "disconnected".into();
        }
    };
    let _ = shared.to_game.send(GameMsg::Disconnected { conn: conn_id, reason });
    Ok(())
}
