//! Network front-end: TCP listener, handshake, status/ping, legacy ping, then login and
//! configuration (one tokio task per connection; play-phase packets go to the tick thread).

pub mod configuration;
pub mod conn;
pub mod login;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use mc_protocol::packets::{handshake, login as lp, split_id, status};
use mc_protocol::{Component, ProtoError};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tracing::{debug, info, warn};

use crate::shared::Shared;
use conn::Conn;

pub async fn run_listener(shared: Arc<Shared>, listener: TcpListener) {
    loop {
        let (stream, addr) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                warn!("accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        if !shared.is_running() {
            break;
        }
        let shared = shared.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(shared, stream, addr).await {
                debug!("{addr}: connection ended before play (handshake/status/login/configuration): {e}");
            }
        });
    }
}

async fn handle_connection(shared: Arc<Shared>, stream: TcpStream, addr: SocketAddr) -> Result<(), ProtoError> {
    // Legacy (pre-1.7) server list ping starts with 0xFE.
    let mut first = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(30), stream.peek(&mut first))
        .await
        .map_err(|_| ProtoError::Other("handshake timeout".into()))?
        .map_err(|e| ProtoError::Other(format!("io: {e}")))?;
    if n == 1 && first[0] == 0xFE {
        return legacy_ping(&shared, stream).await;
    }
    let mut conn = Conn::new(stream, addr, shared.metrics.clone());
    let payload = tokio::time::timeout(Duration::from_secs(30), conn.read_payload())
        .await
        .map_err(|_| ProtoError::Other("handshake timeout".into()))??;
    let (id, body) = split_id(&payload)?;
    let handshake::Serverbound::Intention(intent) = handshake::Serverbound::decode(id, body)? else {
        return Err(ProtoError::Other("expected intention".into()));
    };
    match intent.intent {
        handshake::INTENT_STATUS => status_phase(&shared, conn).await,
        handshake::INTENT_LOGIN | handshake::INTENT_TRANSFER => {
            let transfer = intent.intent == handshake::INTENT_TRANSFER;
            if transfer && !shared.props.read().accepts_transfers {
                let reason = Component::translatable("multiplayer.disconnect.transfers_disabled", vec![]);
                conn.send(&lp::LoginDisconnect { reason }).await?;
                return Ok(());
            }
            // vanilla: ServerHandshakePacketListenerImpl.beginLogin
            if intent.protocol_version != mc_protocol::PROTOCOL_VERSION {
                let key = if intent.protocol_version < 754 {
                    "multiplayer.disconnect.outdated_client"
                } else {
                    "multiplayer.disconnect.incompatible"
                };
                let reason = Component::translatable(key, vec![Component::text(mc_data::GAME_VERSION)]);
                info!("{addr} tried to join with protocol {} (we speak {})", intent.protocol_version, mc_protocol::PROTOCOL_VERSION);
                conn.send(&lp::LoginDisconnect { reason }).await?;
                return Ok(());
            }
            login::login_phase(shared, conn, transfer).await
        }
        other => Err(ProtoError::Other(format!("invalid intention {other}"))),
    }
}

/// vanilla: ServerStatusPacketListenerImpl — one status request, then pings, then close.
async fn status_phase(shared: &Arc<Shared>, mut conn: Conn) -> Result<(), ProtoError> {
    if !shared.props.read().enable_status {
        return Ok(()); // vanilla disconnects with "disconnect.ignoring_status_request"
    }
    let mut answered = false;
    loop {
        let payload = tokio::time::timeout(Duration::from_secs(30), conn.read_payload())
            .await
            .map_err(|_| ProtoError::Other("status timeout".into()))??;
        let (id, body) = split_id(&payload)?;
        match status::Serverbound::decode(id, body)? {
            status::Serverbound::StatusRequest(_) => {
                if answered {
                    return Err(ProtoError::Other("multiplayer.status.request_handled".into()));
                }
                answered = true;
                let json = status_json(shared).to_string();
                conn.send(&status::StatusResponse { json }).await?;
            }
            status::Serverbound::PingRequest(p) => {
                conn.send(&status::PongResponse { time: p.time }).await?;
                return Ok(());
            }
            status::Serverbound::Unhandled(_) => {}
        }
    }
}

/// vanilla: MinecraftServer.buildServerStatus / buildPlayerStatus
pub fn status_json(shared: &Shared) -> Value {
    let props = shared.props.read();
    let online = shared.online.read();
    let mut players = json!({ "max": props.max_players, "online": online.len() });
    if !props.hide_online_players {
        // vanilla: up to 12 random players that allow listing; anonymous entries otherwise
        use rand::seq::SliceRandom;
        let mut sample: Vec<&crate::shared::OnlinePlayer> = online.iter().collect();
        sample.shuffle(&mut rand::thread_rng());
        let sample: Vec<Value> = sample
            .into_iter()
            .take(12)
            .map(|p| {
                if p.allows_listing {
                    json!({ "id": p.id.to_string(), "name": p.name })
                } else {
                    json!({ "id": "00000000-0000-0000-0000-000000000000", "name": "Anonymous Player" })
                }
            })
            .collect();
        if !sample.is_empty() {
            players["sample"] = Value::Array(sample);
        }
    }
    let mut v = json!({
        "description": Component::text(props.motd.clone()).to_json(),
        "players": players,
        "version": { "name": mc_data::GAME_VERSION, "protocol": mc_protocol::PROTOCOL_VERSION },
    });
    if let Some(f) = &shared.favicon {
        v["favicon"] = Value::String(f.clone());
    }
    // Secure chat is not implemented: never claim to enforce it.
    v["enforcesSecureChat"] = Value::Bool(false);
    v
}

/// vanilla: LegacyQueryHandler (pre-1.7 clients' server list ping).
async fn legacy_ping(shared: &Arc<Shared>, mut stream: TcpStream) -> Result<(), ProtoError> {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
        .await
        .map_err(|_| ProtoError::Other("legacy ping timeout".into()))?
        .map_err(|e| ProtoError::Other(format!("io: {e}")))?;
    let (motd, online, max) = {
        let p = shared.props.read();
        (p.motd.clone(), shared.online.read().len(), p.max_players)
    };
    let body = if n <= 1 {
        format!("{motd}§{online}§{max}")
    } else {
        format!("§1\0{}\0{}\0{motd}\0{online}\0{max}", 127, mc_data::GAME_VERSION)
    };
    let utf16: Vec<u16> = body.encode_utf16().collect();
    let mut out = vec![0xFF];
    out.extend_from_slice(&(utf16.len() as u16).to_be_bytes());
    for c in utf16 {
        out.extend_from_slice(&c.to_be_bytes());
    }
    stream.write_all(&out).await.map_err(|e| ProtoError::Other(format!("io: {e}")))?;
    let _ = stream.shutdown().await;
    Ok(())
}
