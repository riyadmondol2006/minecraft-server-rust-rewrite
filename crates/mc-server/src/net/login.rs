//! Login phase. vanilla: ServerLoginPacketListenerImpl, PlayerList.canPlayerLogin.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_protocol::packets::{login as lp, split_id};
use mc_protocol::profile::is_valid_player_name;
use mc_protocol::{Component, GameProfile, ProtoError};
use tracing::{error, info};
use uuid::Uuid;

use super::conn::Conn;
use crate::shared::{GameMsg, Shared};

/// vanilla: MAX_TICKS_BEFORE_LOGIN = 600 ticks
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn login_phase(shared: Arc<Shared>, mut conn: Conn, transferred: bool) -> Result<(), ProtoError> {
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let hello = match read_login(&mut conn, deadline).await? {
        lp::Serverbound::LoginStart(h) => h,
        other => return Err(ProtoError::Other(format!("unexpected {} before hello", other.name()))),
    };
    if !is_valid_player_name(&hello.name) {
        // vanilla: Validate.validState → exception → generic disconnect
        return disconnect(&mut conn, &hello.name, Component::translatable("multiplayer.disconnect.invalid_player_data", vec![])).await;
    }
    let name = hello.name.clone();
    let (online_mode, prevent_proxy) = {
        let p = shared.props.read();
        (p.online_mode, p.prevent_proxy_connections)
    };
    let profile = if online_mode {
        match authenticate(&shared, &mut conn, &name, deadline, prevent_proxy).await? {
            Some(p) => p,
            None => return Ok(()),
        }
    } else {
        GameProfile::offline(&name)
    };

    // SkinRestorer: wait for the skin fetch before canPlayerLogin (bounded, off the tick thread)
    crate::game::skins::login(&shared, &mut conn, &profile, deadline).await?;

    // vanilla: verifyLoginAndFinishConnectionSetup
    if let Some(reason) = can_player_login(&shared, conn.addr, &profile) {
        return disconnect(&mut conn, &name, reason).await;
    }
    let threshold = shared.props.read().compression_threshold();
    if threshold >= 0 {
        conn.send(&lp::LoginCompression { threshold }).await?;
        conn.enable_compression(threshold, shared.engine.storage.network_compression_level);
    }
    // Duplicate login: kick the existing player first (vanilla waits for its disconnect).
    if shared.online.read().iter().any(|p| p.id == profile.id) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = shared.to_game.send(GameMsg::KickDuplicate { id: profile.id, done: tx });
        let _ = tokio::time::timeout(Duration::from_secs(10), rx).await;
    }
    conn.send(&lp::LoginFinished { profile: profile.clone(), session_id: shared.session_id }).await?;
    match read_login(&mut conn, deadline).await? {
        lp::Serverbound::LoginAcknowledged(_) => {}
        other => return Err(ProtoError::Other(format!("expected login_acknowledged, got {}", other.name()))),
    }
    super::configuration::configuration_phase(shared, conn, profile, transferred).await
}

async fn read_login(conn: &mut Conn, deadline: Instant) -> Result<lp::Serverbound, ProtoError> {
    let left = deadline.saturating_duration_since(Instant::now());
    let payload = tokio::time::timeout(left, conn.read_payload())
        .await
        .map_err(|_| ProtoError::Other("multiplayer.disconnect.slow_login".into()))??;
    let (id, body) = split_id(&payload)?;
    match lp::Serverbound::decode(id, body)? {
        // vanilla disconnects on unexpected query/cookie answers
        lp::Serverbound::CustomQueryAnswer(_) | lp::Serverbound::LoginCookieResponse(_) => {
            Err(ProtoError::Other("multiplayer.disconnect.unexpected_query_response".into()))
        }
        p => Ok(p),
    }
}

async fn disconnect(conn: &mut Conn, who: &str, reason: Component) -> Result<(), ProtoError> {
    info!("Disconnecting {who} ({}): {}", conn.addr, reason.to_plain());
    conn.send(&lp::LoginDisconnect { reason }).await
}

/// Online-mode key exchange + session server check. `Ok(None)` = disconnected.
async fn authenticate(
    shared: &Arc<Shared>,
    conn: &mut Conn,
    name: &str,
    deadline: Instant,
    prevent_proxy: bool,
) -> Result<Option<GameProfile>, ProtoError> {
    let challenge: [u8; 4] = rand::random();
    conn.send(&lp::Hello {
        server_id: String::new(),
        public_key: shared.keypair.public_der.clone(),
        challenge: challenge.to_vec(),
        should_authenticate: true,
    })
    .await?;
    let key = match read_login(conn, deadline).await? {
        lp::Serverbound::Key(k) => k,
        other => return Err(ProtoError::Other(format!("expected key, got {}", other.name()))),
    };
    // vanilla: ServerboundKeyPacket.isChallengeValid / getSecretKey
    let ok = shared.keypair.decrypt(&key.challenge).map(|c| c == challenge).unwrap_or(false);
    if !ok {
        return Err(ProtoError::Other("Protocol error (bad challenge)".into()));
    }
    let secret = shared.keypair.decrypt_secret(&key.secret).map_err(|e| ProtoError::Other(e.to_string()))?;
    let hash = mc_protocol::crypto::server_hash("", &secret, &shared.keypair.public_der);
    conn.enable_encryption(&secret);
    let Some(sessions) = &shared.sessions else {
        return Err(ProtoError::Other("online mode without session service".into()));
    };
    let ip = prevent_proxy.then(|| conn.addr.ip());
    match sessions.has_joined(name, &hash, ip).await {
        Ok(Some(profile)) => {
            info!("UUID of player {} is {}", profile.name, profile.id);
            Ok(Some(profile))
        }
        Ok(None) => {
            error!("Username '{name}' tried to join with an invalid session");
            disconnect(conn, name, Component::translatable("multiplayer.disconnect.unverified_username", vec![])).await?;
            Ok(None)
        }
        Err(e) => {
            error!("Couldn't verify username because servers are unavailable ({e})");
            disconnect(conn, name, Component::translatable("multiplayer.disconnect.authservers_down", vec![])).await?;
            Ok(None)
        }
    }
}

/// vanilla: PlayerList.canPlayerLogin (bans → whitelist → IP bans → player limit)
pub fn can_player_login(shared: &Shared, addr: SocketAddr, profile: &GameProfile) -> Option<Component> {
    let props = shared.props.read();
    let mut lists = shared.lists.lock();
    if let Some(ban) = lists.banned_players.get(&profile.id) {
        let mut c = Component::translatable("multiplayer.disconnect.banned.reason", vec![Component::text(ban.reason.clone())]);
        if ban.expires != crate::config::lists::EXPIRES_NEVER {
            c = c.append(Component::translatable(
                "multiplayer.disconnect.banned.expiration",
                vec![Component::text(ban.expires.clone())],
            ));
        }
        return Some(c);
    }
    if !is_whitelisted(&props, &lists, &profile.id) {
        return Some(Component::translatable("multiplayer.disconnect.not_whitelisted", vec![]));
    }
    let ip = addr.ip().to_string();
    if let Some(ban) = lists.banned_ips.get(&ip) {
        let mut c =
            Component::translatable("multiplayer.disconnect.banned_ip.reason", vec![Component::text(ban.reason.clone())]);
        if ban.expires != crate::config::lists::EXPIRES_NEVER {
            c = c.append(Component::translatable(
                "multiplayer.disconnect.banned_ip.expiration",
                vec![Component::text(ban.expires.clone())],
            ));
        }
        return Some(c);
    }
    let online = shared.online.read().len() as i32;
    let bypass = lists.ops.get(&profile.id).is_some_and(|o| o.bypasses_player_limit);
    if online >= props.max_players && !bypass {
        return Some(Component::translatable("multiplayer.disconnect.server_full", vec![]));
    }
    None
}

/// vanilla: PlayerList.isWhiteListed — whitelist off, or op, or listed.
pub fn is_whitelisted(
    props: &crate::config::properties::ServerProperties,
    lists: &crate::config::lists::UserLists,
    id: &Uuid,
) -> bool {
    !props.white_list || lists.ops.get(id).is_some() || lists.whitelist.contains(id)
}
