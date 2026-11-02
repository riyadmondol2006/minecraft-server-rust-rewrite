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

pub async fn configuration_phase(shared: Arc<Shared>, conn: Conn, profile: GameProfile, transferred: bool) -> Result<(), ProtoError> {
    let (name, id) = (profile.name.clone(), profile.id);
    let r = configure(shared, conn, profile, transferred).await;
    if let Err(e) = &r {
        // vanilla: ServerConfigurationPacketListenerImpl.onDisconnect
        info!("{name} ({id}) lost connection: {}", disconnect_reason(e));
    }
    r
}

/// The reason vanilla logs for a connection that ended with `e`: a connection closed by the
/// client has no disconnection details → `multiplayer.disconnect.generic` ("Disconnected").
fn disconnect_reason(e: &ProtoError) -> String {
    match e {
        ProtoError::Other(m) if m == "connection closed" => "Disconnected".into(),
        e => e.to_string(),
    }
}

async fn configure(shared: Arc<Shared>, mut conn: Conn, profile: GameProfile, transferred: bool) -> Result<(), ProtoError> {
    let mut info = ClientInformation::default();
    // vanilla: startConfiguration
    conn.send(&cp::CustomPayload { channel: "minecraft:brand".into(), data: cp::brand_payload("mcrs") }).await?;
    let links = server_links(&shared.props.read().bug_report_link);
    if !links.is_empty() {
        conn.send(&cp::ServerLinks { links }).await?;
    }
    conn.send(&cp::UpdateEnabledFeatures { features: vec!["minecraft:vanilla".into()] }).await?;
    let mut requested = shared.data.known_packs.clone();
    requested.extend(test_extra_known_pack());

    let mut tasks = vec![Task::KnownPacks];
    let (coc_enabled, pack) = {
        let p = shared.props.read();
        let pack = (!p.resource_pack.is_empty()).then(|| {
            (
                p.resource_pack.clone(),
                p.resource_pack_sha1.clone(),
                p.require_resource_pack,
                p.resource_pack_prompt.clone(),
                p.resource_pack_id.clone(),
            )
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
                // vanilla: handleCustomPayload ignores every payload (DiscardedPayload), incl. the
                // `minecraft:register` / `c:*` / `fabric:*` channels of modded clients
                if p.channel == "minecraft:brand" {
                    let brand = mc_protocol::Reader::new(&p.data).string(32767).unwrap_or_default();
                    debug!("{} client brand: {brand}", profile.name);
                } else {
                    debug!("{} custom payload {} ({} bytes) ignored", profile.name, p.channel, p.data.len());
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
                // vanilla: SynchronizeRegistriesTask.handleResponse — entries of known packs may be
                // sent without data only if the client accepted exactly the requested packs;
                // otherwise every entry carries its network NBT.
                let packets = if sel.packs == requested {
                    &shared.data.registry_packets[..]
                } else {
                    debug!("{} accepted known packs {:?} of {:?}: sending full registry data", profile.name, sel.packs, requested);
                    match shared.data.full_registry_packets() {
                        Ok(p) => p,
                        Err(e) => {
                            warn!("cannot send full registry data to {}: {e}", profile.name);
                            let reason = Component::text(format!(
                                "mcrs cannot encode the registry data your client needs ({e}); join with a Minecraft 26.3 client that has the vanilla data pack"
                            ));
                            conn.send(&cp::Disconnect { reason }).await?;
                            return Ok(());
                        }
                    }
                };
                for r in packets {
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
                // vanilla: ServerCommonPacketListenerImpl.handleCookieResponse (mcrs sends no requests)
                let reason = Component::translatable("multiplayer.disconnect.unexpected_query_response", vec![]);
                conn.send(&cp::Disconnect { reason }).await?;
                return Ok(());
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
            conn.send(&cp::ResourcePackPush { id, url: url.clone(), hash: sha1.clone(), required: *required, prompt }).await
        }
        Some(Task::JoinWorld) => conn.send(&cp::FinishConfiguration {}).await,
        None => Ok(()),
    }
}

/// vanilla: DedicatedServer.createServerLinks — `bug-report-link` as a BUG_REPORT link when it
/// parses as an http(s) URI (`Util.parseAndValidateUntrustedUri`), else no links (logged).
fn server_links(bug_report_link: &str) -> Vec<cp::ServerLink> {
    if bug_report_link.is_empty() {
        return Vec::new();
    }
    if !is_untrusted_link_allowed(bug_report_link) {
        warn!("Failed to parse bug link {bug_report_link}");
        return Vec::new();
    }
    // ServerLinks.KnownLinkType.BUG_REPORT = id 0; the link string is `URI.toString()`, i.e. the input
    vec![cp::ServerLink { kind: Ok(0), link: bug_report_link.to_owned() }]
}

/// `new URI(s)` (approximation: a scheme and no characters java.net.URI rejects) with an
/// `http`/`https` scheme (vanilla `Util.ALLOWED_UNTRUSTED_LINK_PROTOCOLS`).
fn is_untrusted_link_allowed(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else { return false };
    let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let illegal = |c: char| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`');
    scheme_ok && !rest.is_empty() && !s.chars().any(illegal) && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
}

/// Test hook (`MCRS_TEST_EXTRA_KNOWN_PACK=namespace:id:version`): also offer this known pack, so
/// a real client that lacks it answers with fewer packs and receives full registry NBT — the path
/// a client without the vanilla core pack takes. Never set it in production.
fn test_extra_known_pack() -> Option<KnownPack> {
    static PACK: std::sync::OnceLock<Option<KnownPack>> = std::sync::OnceLock::new();
    PACK.get_or_init(|| {
        let v = std::env::var("MCRS_TEST_EXTRA_KNOWN_PACK").ok()?;
        let mut it = v.splitn(3, ':');
        let (namespace, id, version) = (it.next()?.to_owned(), it.next()?.to_owned(), it.next()?.to_owned());
        warn!("test hook MCRS_TEST_EXTRA_KNOWN_PACK: also offering known pack {namespace}:{id}:{version}");
        Some(KnownPack { namespace, id, version })
    })
    .clone()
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
            Err(e) => break disconnect_reason(&e),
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
                // logging: phase, id and size only (never the body: chat must not be dumped)
                warn!("{} ({addr}): decode error in play phase, packet id 0x{id:02x} ({name}), {} bytes: {e}", profile.name, body.len());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_report_link_validation() {
        // vanilla: Util.parseAndValidateUntrustedUri — http(s) only, a valid URI
        assert_eq!(server_links("https://example.com/bugs?a=1#x").len(), 1);
        assert_eq!(server_links("HTTP://Example.com").len(), 1);
        assert_eq!(server_links("https://example.com/bugs")[0], cp::ServerLink { kind: Ok(0), link: "https://example.com/bugs".into() });
        for bad in [
            "",
            "example.com",
            "ftp://example.com",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://exa mple.com",
            "https://a.b/<x>",
            "1http://a",
        ] {
            assert!(server_links(bad).is_empty(), "{bad:?}");
        }
    }
}
