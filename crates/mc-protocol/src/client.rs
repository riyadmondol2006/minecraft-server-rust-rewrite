//! Minimal blocking client (offline mode) used for differential testing against the official
//! server and for integration tests of mcrs. Not a game client: it only speaks the protocol.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::codec::{ProtoError, Reader, Result};
use crate::frame::{Compressor, FrameDecoder, encode_frame};
use crate::packets::config::{self, ClientInformation};
use crate::packets::play::{self, Clientbound as PlayCb};
use crate::packets::{Packet, decode_body, encode_packet, handshake, login, status};
use crate::profile::GameProfile;

pub struct Client {
    stream: TcpStream,
    frames: FrameDecoder,
    compressor: Option<Compressor>,
    enc: Option<crate::crypto::Cfb8Encryptor>,
    dec: Option<crate::crypto::Cfb8Decryptor>,
    buf: Vec<u8>,
    pub host: String,
    pub port: u16,
}

/// Summary of what the server sent during a session.
#[derive(Default, Debug)]
pub struct SessionLog {
    /// (phase, packet name) → count
    pub counts: BTreeMap<(String, String), usize>,
    /// Packets that failed to decode with our typed decoders: (phase, name, error).
    pub decode_errors: Vec<(String, String, String)>,
    pub registries: Vec<(String, usize)>,
    pub tag_registries: usize,
    pub chunks: Vec<(i32, i32)>,
    pub keep_alives: usize,
    pub login: Option<play::Login>,
    pub system_messages: Vec<String>,
    pub teleports: usize,
    pub chunk_batches: usize,
    pub profile: Option<GameProfile>,
    pub disconnect: Option<String>,
    /// Keep full chunk packets (for differential tests).
    pub keep_chunks: bool,
    pub chunk_packets: std::collections::HashMap<(i32, i32), play::LevelChunkWithLight>,
    /// Keep every decoded play packet except chunks (for integration tests).
    pub keep_packets: bool,
    pub packets: Vec<play::Clientbound>,
    /// Raw configuration-phase packets (id, body) in arrival order.
    pub raw_config: Vec<(i32, Vec<u8>)>,
}

/// Behaviour switches for [`Client::join_opts`]: compatibility tests that mimic other clients.
#[derive(Clone, Debug, Default)]
pub struct JoinOptions {
    /// Answer `select_known_packs` with this list instead of echoing the request (`Some(vec![])`
    /// = a client without the vanilla core pack, e.g. another version through a proxy).
    pub known_packs: Option<Vec<config::KnownPack>>,
    /// Serverbound custom payloads sent right after `client_information` (a Fabric client sends
    /// `minecraft:brand` "fabric", `minecraft:register`, `c:version`, ...).
    pub config_payloads: Vec<(String, Vec<u8>)>,
    /// Raw serverbound configuration packets `(id, body)` sent after the payloads.
    pub config_raw: Vec<(i32, Vec<u8>)>,
}

impl Client {
    pub fn connect(host: &str, port: u16) -> Result<Client> {
        let stream = TcpStream::connect((host, port)).map_err(io)?;
        stream.set_nodelay(true).ok();
        Ok(Client {
            stream,
            frames: FrameDecoder::new(),
            compressor: None,
            enc: None,
            dec: None,
            buf: vec![0; 1 << 16],
            host: host.to_owned(),
            port,
        })
    }

    pub fn set_timeout(&self, d: Option<Duration>) {
        self.stream.set_read_timeout(d).ok();
    }

    pub fn send<P: Packet>(&mut self, p: &P) -> Result<()> {
        let payload = encode_packet(p);
        self.send_raw(&payload)
    }

    pub fn send_raw(&mut self, payload: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(payload.len() + 8);
        encode_frame(payload, self.compressor.as_mut(), &mut out)?;
        if let Some(e) = &mut self.enc {
            e.encrypt(&mut out);
        }
        self.stream.write_all(&out).map_err(io)
    }

    /// Next packet `(id, body)`; `Ok(None)` on read timeout.
    pub fn recv(&mut self) -> Result<Option<(i32, Vec<u8>)>> {
        loop {
            if let Some(frame) = self.frames.next_frame()? {
                let payload = match &mut self.compressor {
                    Some(c) => c.decompress(&frame, false)?,
                    None => frame,
                };
                let mut r = Reader::new(&payload);
                let id = r.varint()?;
                return Ok(Some((id, r.rest().to_vec())));
            }
            match self.stream.read(&mut self.buf) {
                Ok(0) => return Err(ProtoError::Other("connection closed".into())),
                Ok(n) => {
                    let mut data = self.buf[..n].to_vec();
                    if let Some(d) = &mut self.dec {
                        d.decrypt(&mut data);
                    }
                    self.frames.feed(&data);
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(e) => return Err(io(e)),
            }
        }
    }

    fn handshake(&mut self, intent: i32) -> Result<()> {
        let h = handshake::Intention {
            protocol_version: crate::PROTOCOL_VERSION,
            host: self.host.clone(),
            port: self.port,
            intent,
        };
        self.send(&h)
    }

    /// Status request + ping. Returns (status JSON, round trip).
    pub fn status(host: &str, port: u16) -> Result<(serde_json::Value, Duration)> {
        let mut c = Client::connect(host, port)?;
        c.set_timeout(Some(Duration::from_secs(10)));
        c.handshake(handshake::INTENT_STATUS)?;
        c.send(&status::StatusRequest {})?;
        let (id, body) = c.recv()?.ok_or_else(|| ProtoError::Other("timeout".into()))?;
        let st = match status::Clientbound::decode(id, &body)? {
            status::Clientbound::StatusResponse(s) => s,
            other => return Err(ProtoError::Other(format!("unexpected {}", other.name()))),
        };
        let json = serde_json::from_str(&st.json).map_err(|e| ProtoError::Json(e.to_string()))?;
        let t0 = Instant::now();
        c.send(&status::PingRequest { time: 0x1234_5678 })?;
        let (id, body) = c.recv()?.ok_or_else(|| ProtoError::Other("timeout".into()))?;
        match status::Clientbound::decode(id, &body)? {
            status::Clientbound::PongResponse(p) if p.time == 0x1234_5678 => {}
            other => return Err(ProtoError::Other(format!("bad pong {}", other.name()))),
        }
        Ok((json, t0.elapsed()))
    }

    /// Offline-mode login through configuration into play. Fills `log` along the way.
    pub fn join(host: &str, port: u16, name: &str, log: &mut SessionLog) -> Result<Client> {
        Self::join_with(host, port, name, log, None, &JoinOptions::default())
    }

    /// [`join`](Self::join) with [`JoinOptions`].
    pub fn join_opts(host: &str, port: u16, name: &str, log: &mut SessionLog, opts: &JoinOptions) -> Result<Client> {
        Self::join_with(host, port, name, log, None, opts)
    }

    /// Like [`join`](Self::join) but completes an online-mode key exchange; `on_hash` receives the
    /// server-id hash (a real client would POST it to the session server's `join` endpoint).
    pub fn join_online(
        host: &str,
        port: u16,
        name: &str,
        log: &mut SessionLog,
        on_hash: &mut dyn FnMut(&str),
    ) -> Result<Client> {
        Self::join_with(host, port, name, log, Some(on_hash), &JoinOptions::default())
    }

    fn join_with(
        host: &str,
        port: u16,
        name: &str,
        log: &mut SessionLog,
        mut on_hash: Option<&mut dyn FnMut(&str)>,
        opts: &JoinOptions,
    ) -> Result<Client> {
        let mut c = Client::connect(host, port)?;
        c.set_timeout(Some(Duration::from_secs(30)));
        c.handshake(handshake::INTENT_LOGIN)?;
        c.send(&login::LoginStart { name: name.to_owned(), profile_id: crate::profile::offline_uuid(name) })?;
        loop {
            let (id, body) = c.recv()?.ok_or_else(|| ProtoError::Other("login timeout".into()))?;
            let p = login::Clientbound::decode(id, &body)?;
            log.bump("login", p.name());
            match p {
                login::Clientbound::LoginCompression(t) => c.compressor = Some(Compressor::new(t.threshold)),
                login::Clientbound::LoginFinished(f) => {
                    log.profile = Some(f.profile);
                    c.send(&login::LoginAcknowledged {})?;
                    break;
                }
                login::Clientbound::LoginDisconnect(d) => {
                    log.disconnect = Some(d.reason.to_plain());
                    return Err(ProtoError::Other(format!("login disconnect: {}", d.reason.to_plain())));
                }
                login::Clientbound::Hello(h) => {
                    let Some(cb) = on_hash.as_mut() else {
                        return Err(ProtoError::Other("server requires online-mode authentication".into()));
                    };
                    let secret: [u8; 16] = rand::random();
                    let enc = |d: &[u8]| {
                        crate::crypto::encrypt_with_public_key(&h.public_key, d).map_err(|e| ProtoError::Other(e.to_string()))
                    };
                    let key = login::Key { secret: enc(&secret)?, challenge: enc(&h.challenge)? };
                    cb(&crate::crypto::server_hash(&h.server_id, &secret, &h.public_key));
                    c.send(&key)?;
                    c.enc = Some(crate::crypto::Cfb8Encryptor::new(&secret));
                    c.dec = Some(crate::crypto::Cfb8Decryptor::new(&secret));
                }
                login::Clientbound::CustomQuery(q) => {
                    c.send(&login::CustomQueryAnswer { transaction_id: q.transaction_id, data: vec![0] })?;
                }
                _ => {}
            }
        }
        c.send(&config::ClientInformationS {
            info: ClientInformation { view_distance: 8, allows_listing: true, ..Default::default() },
        })?;
        for (channel, data) in &opts.config_payloads {
            c.send(&config::CustomPayloadS { channel: channel.clone(), data: data.clone() })?;
        }
        for (id, body) in &opts.config_raw {
            let mut payload = Vec::new();
            crate::codec::WriteExt::put_varint(&mut payload, *id);
            payload.extend_from_slice(body);
            c.send_raw(&payload)?;
        }
        loop {
            let (id, body) = c.recv()?.ok_or_else(|| ProtoError::Other("configuration timeout".into()))?;
            log.raw_config.push((id, body.clone()));
            let p = match config::Clientbound::decode(id, &body) {
                Ok(p) => p,
                Err(e) => {
                    let n = mc_data::packets::configuration::clientbound::NAMES.get(id as usize).copied().unwrap_or("?");
                    log.decode_errors.push(("configuration".into(), n.into(), e.to_string()));
                    continue;
                }
            };
            log.bump("configuration", p.name());
            match p {
                config::Clientbound::SelectKnownPacksC(k) => {
                    let packs = opts.known_packs.clone().unwrap_or(k.packs);
                    c.send(&config::SelectKnownPacksS { packs })?;
                }
                config::Clientbound::KeepAlive(k) => c.send(&config::KeepAliveS { id: k.id })?,
                config::Clientbound::Ping(p) => c.send(&config::Pong { id: p.id })?,
                config::Clientbound::RegistryData(r) => log.registries.push((r.registry, r.entries.len())),
                config::Clientbound::UpdateTags(t) => log.tag_registries = t.registries.len(),
                config::Clientbound::FinishConfiguration(_) => {
                    c.send(&config::FinishConfigurationS {})?;
                    break;
                }
                config::Clientbound::Disconnect(d) => {
                    return Err(ProtoError::Other(format!("config disconnect: {}", d.reason.to_plain())));
                }
                _ => {}
            }
        }
        Ok(c)
    }

    /// Run the play loop for `dur`, answering keep-alives, teleports and chunk batches.
    pub fn play_for(&mut self, dur: Duration, log: &mut SessionLog) -> Result<()> {
        self.set_timeout(Some(Duration::from_millis(200)));
        let end = Instant::now() + dur;
        let mut loaded = false;
        while Instant::now() < end {
            let Some((id, body)) = self.recv()? else { continue };
            let p = match PlayCb::decode(id, &body) {
                Ok(p) => p,
                Err(e) => {
                    let n = play_cb_name(id);
                    log.bump("play", n);
                    log.decode_errors.push(("play".into(), n.into(), e.to_string()));
                    continue;
                }
            };
            log.bump("play", p.name());
            if log.keep_packets && !matches!(p, PlayCb::LevelChunkWithLight(_)) {
                log.packets.push(p.clone());
            }
            match p {
                PlayCb::KeepAlive(k) => {
                    log.keep_alives += 1;
                    self.send(&play::KeepAlivePlay { id: k.id })?;
                }
                PlayCb::PlayerPosition(t) => {
                    log.teleports += 1;
                    self.send(&play::AcceptTeleportation {
                        id: t.teleport_id,
                        x: t.change.pos.x,
                        y: t.change.pos.y,
                        z: t.change.pos.z,
                        y_rot: t.change.y_rot,
                        x_rot: t.change.x_rot,
                    })?;
                    if !loaded {
                        self.send(&play::PlayerLoaded {})?;
                        loaded = true;
                    }
                }
                PlayCb::ChunkBatchFinished(_) => {
                    log.chunk_batches += 1;
                    self.send(&play::ChunkBatchReceived { desired_chunks_per_tick: 64.0 })?;
                }
                PlayCb::LevelChunkWithLight(ch) => {
                    log.chunks.push((ch.x, ch.z));
                    if log.keep_chunks {
                        log.chunk_packets.insert((ch.x, ch.z), ch);
                    }
                }
                PlayCb::Login(l) => log.login = Some(l),
                PlayCb::SystemChat(s) => log.system_messages.push(s.content.to_plain()),
                PlayCb::DisguisedChat(s) => log.system_messages.push(s.message.to_plain()),
                PlayCb::PingPlay(p) => self.send(&play::PongPlay { id: p.id })?,
                PlayCb::Disconnect(d) => {
                    log.disconnect = Some(d.reason.to_plain());
                    return Ok(());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Our entity id (from the login packet).
    pub fn entity_id(log: &SessionLog) -> Option<i32> {
        log.login.as_ref().map(|l| l.player_id)
    }

    /// Send a chat command (without the leading slash).
    pub fn command(&mut self, cmd: &str) -> Result<()> {
        self.send(&play::ChatCommand { command: cmd.to_owned() })
    }

    pub fn chat(&mut self, msg: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        self.send(&play::Chat {
            message: msg.to_owned(),
            timestamp: now,
            salt: 0,
            signature: None,
            last_seen: play::LastSeenUpdate { offset: 0, acknowledged: 0, checksum: 0 },
        })
    }
}

impl SessionLog {
    fn bump(&mut self, phase: &str, name: &str) {
        *self.counts.entry((phase.to_owned(), name.to_owned())).or_default() += 1;
    }
    pub fn count(&self, phase: &str, name: &str) -> usize {
        self.counts.get(&(phase.to_owned(), name.to_owned())).copied().unwrap_or(0)
    }
}

fn play_cb_name(id: i32) -> &'static str {
    mc_data::packets::play::clientbound::NAMES.get(id as usize).copied().unwrap_or("?")
}

fn io(e: std::io::Error) -> ProtoError {
    ProtoError::Other(format!("io: {e}"))
}

/// Decode a typed packet from a body, for tests.
pub fn decode<P: Packet>(body: &[u8]) -> Result<P> {
    decode_body(body)
}
