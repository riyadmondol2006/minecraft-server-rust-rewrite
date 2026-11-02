//! Headless protocol bots (offline mode, tokio). A bot logs in, finishes configuration, answers
//! keep-alives, pings, teleports and chunk batches, tracks which chunks it holds against the
//! vanilla view geometry, and optionally moves along a deterministic plan. It records wire
//! bytes, packet counts and latencies. The same code drives the official server and mcrs.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use mc_data::packets::play::clientbound as cb;
use mc_protocol::codec::Reader;
use mc_protocol::frame::{Compressor, FrameDecoder, encode_frame};
use mc_protocol::packets::config::{self, ClientInformation};
use mc_protocol::packets::{Packet, decode_body, encode_packet, handshake, login, play};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::watch;

/// vanilla: ChunkTrackingView.isWithinDistance. `neighbors = true` is the tracked set the server
/// sends (`Positioned.forEach` → `contains(x, z, true)`); `false` is `isInViewDistance`.
pub fn in_view(cx: i32, cz: i32, radius: i32, x: i32, z: i32, neighbors: bool) -> bool {
    let buffer = if neighbors { 2 } else { 1 };
    let dx = ((x as i64 - cx as i64).abs() - buffer).max(0);
    let dz = ((z as i64 - cz as i64).abs() - buffer).max(0);
    dx * dx + dz * dz < (radius as i64) * (radius as i64)
}

/// Chunks of a positioned view (vanilla ChunkTrackingView.Positioned bounds are centre ± (r+1);
/// with `neighbors` the buffer reaches one further, so iterate ± (r+2)).
pub fn view_chunks(cx: i32, cz: i32, radius: i32, neighbors: bool) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    for x in cx - radius - 2..=cx + radius + 2 {
        for z in cz - radius - 2..=cz + radius + 2 {
            if in_view(cx, cz, radius, x, z, neighbors) {
                v.push((x, z));
            }
        }
    }
    v
}

#[derive(Clone, Debug)]
pub enum Plan {
    /// Only answer the server.
    Idle,
    /// Move in a straight line at `speed` blocks per tick, sending one position every
    /// `every_ticks` ticks, once the bot is at height `y` (the driver teleports it there; with
    /// `climb` the bot climbs by itself at ≤ 9 blocks per packet).
    Walk { heading_deg: f64, speed: f64, y: f64, every_ticks: u32, climb: bool },
    /// Visit chunk centres in order at height `y` (≤ `step` blocks per position packet, one packet
    /// every `every_ticks` ticks); at each, wait until the server's view centre is that chunk and
    /// every chunk of the view has arrived. A server correction (teleport) resumes the approach.
    /// With `teleport`, the bot never moves itself: the driver teleports it (console `tp`) and the
    /// bot only waits for each view.
    Waypoints { pts: Vec<(i32, i32)>, y: f64, step: f64, every_ticks: u32, timeout: Duration, teleport: bool },
}

#[derive(Clone, Debug)]
pub struct BotConfig {
    pub host: String,
    pub port: u16,
    pub name: String,
    /// Requested (client render) view distance sent in ClientInformation.
    pub view_distance: u8,
    pub plan: Plan,
    /// `desired_chunks_per_tick` reported in chunk_batch_received.
    pub desired_chunks_per_tick: f32,
}

pub const STATE_CONNECTING: u8 = 0;
pub const STATE_PLAYING: u8 = 1;
pub const STATE_VIEW_COMPLETE: u8 = 2;
pub const STATE_PLAN_DONE: u8 = 3;
pub const STATE_FAILED: u8 = 4;
pub const STATE_CLOSED: u8 = 5;

/// Counters readable while the bot runs.
#[derive(Default)]
pub struct BotLive {
    pub state: AtomicU8,
    pub wire_in: AtomicU64,
    pub wire_out: AtomicU64,
    pub packets_in: AtomicU64,
    pub chunks: AtomicU64,
    pub waypoint: AtomicU64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WaypointRecord {
    pub index: usize,
    pub chunk: (i32, i32),
    /// Seconds since the bot started.
    pub reached_s: f64,
    pub complete_s: f64,
    pub unique_chunks_total: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct BotReport {
    pub name: String,
    pub error: Option<String>,
    pub disconnect: Option<String>,
    pub connect_ms: Option<f64>,
    pub login_finished_ms: Option<f64>,
    pub config_done_ms: Option<f64>,
    pub play_login_ms: Option<f64>,
    pub first_chunk_ms: Option<f64>,
    /// Half of the initial tracked view received (ms since start).
    pub half_view_ms: Option<f64>,
    /// Inner view (`isInViewDistance`, what vanilla treats as in view distance) received.
    pub inner_view_ms: Option<f64>,
    /// Whole initial tracked view (`ChunkTrackingView.forEach`, what the server sends) received.
    pub view_complete_ms: Option<f64>,
    pub requested_view_distance: u8,
    /// `chunk_radius` of the play Login packet (server view distance).
    pub server_view_distance: Option<i32>,
    /// Last `set_chunk_cache_radius` received.
    pub cache_radius: Option<i32>,
    /// clamp(requested, 2, server) — what vanilla sends this player.
    pub effective_radius: Option<i32>,
    /// Size of the initial tracked view (vanilla geometry at the effective radius).
    pub initial_view_chunks: Option<usize>,
    /// Chunks received when the initial view completed.
    pub chunks_at_view_complete: Option<u64>,
    pub chunks_received: u64,
    pub unique_chunks: usize,
    pub chunk_payload_bytes: u64,
    pub wire_bytes_in: u64,
    pub wire_bytes_out: u64,
    pub packets_in: u64,
    pub keep_alives: u64,
    pub teleports: u64,
    /// Teleports received after spawning (server movement corrections).
    pub corrections: u64,
    pub waypoints: Vec<WaypointRecord>,
    pub elapsed_s: f64,
}

struct Rd {
    rd: OwnedReadHalf,
    frames: FrameDecoder,
    comp: Option<Compressor>,
    buf: Vec<u8>,
    live: Arc<BotLive>,
}

impl Rd {
    /// Next packet (id, body). Cancel-safe: all state lives in `self`.
    async fn next(&mut self) -> Result<(i32, Vec<u8>)> {
        loop {
            if let Some(frame) = self.frames.next_frame()? {
                let payload = match &mut self.comp {
                    Some(c) => c.decompress(&frame, false)?,
                    None => frame,
                };
                let mut r = Reader::new(&payload);
                let id = r.varint()?;
                self.live.packets_in.fetch_add(1, Ordering::Relaxed);
                return Ok((id, r.rest().to_vec()));
            }
            let n = self.rd.read(&mut self.buf).await?;
            if n == 0 {
                bail!("connection closed by server");
            }
            self.live.wire_in.fetch_add(n as u64, Ordering::Relaxed);
            self.frames.feed(&self.buf[..n]);
        }
    }
}

struct Wr {
    wr: OwnedWriteHalf,
    comp: Option<Compressor>,
    out: Vec<u8>,
    live: Arc<BotLive>,
}

impl Wr {
    async fn send<P: Packet>(&mut self, p: &P) -> Result<()> {
        let payload = encode_packet(p);
        self.out.clear();
        encode_frame(&payload, self.comp.as_mut(), &mut self.out)?;
        self.wr.write_all(&self.out).await?;
        self.live.wire_out.fetch_add(self.out.len() as u64, Ordering::Relaxed);
        Ok(())
    }
}

struct ViewTracker {
    center: Option<(i32, i32)>,
    radius: Option<i32>,
    loaded: HashSet<(i32, i32)>,
    ever: HashSet<(i32, i32)>,
    missing: HashSet<(i32, i32)>,
    inner_missing: HashSet<(i32, i32)>,
    expected: usize,
}

impl ViewTracker {
    fn retarget(&mut self) {
        self.missing.clear();
        self.inner_missing.clear();
        self.expected = 0;
        if let (Some((cx, cz)), Some(r)) = (self.center, self.radius) {
            for p in view_chunks(cx, cz, r, true) {
                self.expected += 1;
                if !self.loaded.contains(&p) {
                    self.missing.insert(p);
                    if in_view(cx, cz, r, p.0, p.1, false) {
                        self.inner_missing.insert(p);
                    }
                }
            }
        }
    }
    fn ready(&self) -> bool {
        self.center.is_some() && self.radius.is_some() && self.missing.is_empty()
    }
}

fn ms(t0: Instant) -> Option<f64> {
    Some(t0.elapsed().as_secs_f64() * 1000.0)
}

/// Run one bot until `stop` flips to true, the plan finishes (`exit_when_done`) or an error.
pub async fn run_bot(cfg: BotConfig, live: Arc<BotLive>, mut stop: watch::Receiver<bool>, exit_when_done: bool) -> BotReport {
    let t0 = Instant::now();
    let mut rep = BotReport { name: cfg.name.clone(), requested_view_distance: cfg.view_distance, ..Default::default() };
    let res = session(&cfg, &live, &mut stop, exit_when_done, t0, &mut rep).await;
    rep.elapsed_s = t0.elapsed().as_secs_f64();
    rep.wire_bytes_in = live.wire_in.load(Ordering::Relaxed);
    rep.wire_bytes_out = live.wire_out.load(Ordering::Relaxed);
    rep.packets_in = live.packets_in.load(Ordering::Relaxed);
    match res {
        Ok(()) => {
            if live.state.load(Ordering::Relaxed) != STATE_PLAN_DONE {
                live.state.store(STATE_CLOSED, Ordering::Relaxed);
            }
        }
        Err(e) => {
            rep.error = Some(format!("{e:#}"));
            live.state.store(STATE_FAILED, Ordering::Relaxed);
        }
    }
    rep
}

async fn session(
    cfg: &BotConfig,
    live: &Arc<BotLive>,
    stop: &mut watch::Receiver<bool>,
    exit_when_done: bool,
    t0: Instant,
    rep: &mut BotReport,
) -> Result<()> {
    let stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect((cfg.host.as_str(), cfg.port)))
        .await
        .map_err(|_| anyhow!("connect timeout"))??;
    stream.set_nodelay(true)?;
    rep.connect_ms = ms(t0);
    let (rd, wr) = stream.into_split();
    let mut rd = Rd { rd, frames: FrameDecoder::new(), comp: None, buf: vec![0; 1 << 16], live: live.clone() };
    let mut wr = Wr { wr, comp: None, out: Vec::with_capacity(256), live: live.clone() };

    // ---- handshake + login
    wr.send(&handshake::Intention {
        protocol_version: mc_protocol::PROTOCOL_VERSION,
        host: cfg.host.clone(),
        port: cfg.port,
        intent: handshake::INTENT_LOGIN,
    })
    .await?;
    wr.send(&login::LoginStart { name: cfg.name.clone(), profile_id: mc_protocol::profile::offline_uuid(&cfg.name) }).await?;
    let login_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (id, body) = tokio::time::timeout_at(login_deadline, rd.next()).await.map_err(|_| anyhow!("login timeout"))??;
        match login::Clientbound::decode(id, &body)? {
            login::Clientbound::LoginCompression(c) => {
                rd.comp = Some(Compressor::new(c.threshold));
                wr.comp = Some(Compressor::new(c.threshold));
            }
            login::Clientbound::LoginFinished(_) => {
                rep.login_finished_ms = ms(t0);
                wr.send(&login::LoginAcknowledged {}).await?;
                break;
            }
            login::Clientbound::LoginDisconnect(d) => {
                rep.disconnect = Some(d.reason.to_plain());
                bail!("login disconnect: {}", d.reason.to_plain());
            }
            login::Clientbound::Hello(_) => bail!("server requires online-mode authentication"),
            login::Clientbound::CustomQuery(q) => {
                wr.send(&login::CustomQueryAnswer { transaction_id: q.transaction_id, data: vec![0] }).await?;
            }
            _ => {}
        }
    }

    // ---- configuration
    wr.send(&config::ClientInformationS {
        info: ClientInformation { view_distance: cfg.view_distance as i8, allows_listing: true, ..Default::default() },
    })
    .await?;
    use mc_data::packets::configuration::clientbound as ccb;
    loop {
        let (id, body) = tokio::time::timeout_at(login_deadline, rd.next()).await.map_err(|_| anyhow!("configuration timeout"))??;
        match id {
            ccb::SELECT_KNOWN_PACKS => {
                let k: config::SelectKnownPacksC = decode_body(&body)?;
                wr.send(&config::SelectKnownPacksS { packs: k.packs }).await?;
            }
            ccb::KEEP_ALIVE => {
                let k: config::KeepAlive = decode_body(&body)?;
                wr.send(&config::KeepAliveS { id: k.id }).await?;
            }
            ccb::PING => {
                let p: config::Ping = decode_body(&body)?;
                wr.send(&config::Pong { id: p.id }).await?;
            }
            ccb::FINISH_CONFIGURATION => {
                wr.send(&config::FinishConfigurationS {}).await?;
                rep.config_done_ms = ms(t0);
                break;
            }
            ccb::DISCONNECT => {
                let d: config::Disconnect = decode_body(&body)?;
                rep.disconnect = Some(d.reason.to_plain());
                bail!("configuration disconnect: {}", d.reason.to_plain());
            }
            _ => {}
        }
    }

    // ---- play
    live.state.store(STATE_PLAYING, Ordering::Relaxed);
    let mut view = ViewTracker {
        center: None,
        radius: None,
        loaded: HashSet::new(),
        ever: HashSet::new(),
        missing: HashSet::new(),
        inner_missing: HashSet::new(),
        expected: 0,
    };
    let mut inner_done = false;
    let mut server_vd: Option<i32> = None;
    let mut pos: Option<(f64, f64, f64)> = None;
    let mut spawned = false;
    let mut initial_done = false;
    let mut half_done = false;
    let mut wp_idx = 0usize;
    let mut wp_reached: Option<Instant> = None;
    let mut wp_started = Instant::now();
    let mut plan_done = matches!(cfg.plan, Plan::Idle);
    let mut tick_no: u64 = 0;
    let mut ticker = tokio::time::interval(Duration::from_millis(50));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let eff = |server: i32| (cfg.view_distance as i32).clamp(2, server.max(2));

    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => {
                if *stop.borrow() { return Ok(()); }
            }
            pkt = rd.next() => {
                let (id, body) = pkt?;
                match id {
                    cb::KEEP_ALIVE => {
                        let k: play::KeepAlive = decode_body(&body)?;
                        rep.keep_alives += 1;
                        wr.send(&play::KeepAlivePlay { id: k.id }).await?;
                    }
                    cb::PING => {
                        let p: play::PingPlay = decode_body(&body)?;
                        wr.send(&play::PongPlay { id: p.id }).await?;
                    }
                    cb::LOGIN => {
                        let l: play::Login = decode_body(&body)?;
                        rep.play_login_ms = ms(t0);
                        server_vd = Some(l.chunk_radius);
                        rep.server_view_distance = Some(l.chunk_radius);
                        view.radius = Some(eff(l.chunk_radius));
                        rep.effective_radius = view.radius;
                        view.retarget();
                    }
                    cb::SET_CHUNK_CACHE_RADIUS => {
                        let r: play::SetChunkCacheRadius = decode_body(&body)?;
                        rep.cache_radius = Some(r.radius);
                        server_vd = Some(r.radius);
                        view.radius = Some(eff(r.radius));
                        rep.effective_radius = view.radius;
                        view.retarget();
                    }
                    cb::SET_CHUNK_CACHE_CENTER => {
                        let c: play::SetChunkCacheCenter = decode_body(&body)?;
                        view.center = Some((c.x, c.z));
                        view.retarget();
                    }
                    cb::PLAYER_POSITION => {
                        let t: play::PlayerPosition = decode_body(&body)?;
                        rep.teleports += 1;
                        let (ox, oy, oz) = pos.unwrap_or((0.0, 0.0, 0.0));
                        let rel = t.relatives;
                        let p = &t.change.pos;
                        let nx = if rel & 1 != 0 { ox + p.x } else { p.x };
                        let ny = if rel & 2 != 0 { oy + p.y } else { p.y };
                        let nz = if rel & 4 != 0 { oz + p.z } else { p.z };
                        pos = Some((nx, ny, nz));
                        wr.send(&play::AcceptTeleportation {
                            id: t.teleport_id, x: nx, y: ny, z: nz, y_rot: t.change.y_rot, x_rot: t.change.x_rot,
                        }).await?;
                        if spawned {
                            rep.corrections += 1;
                            if !matches!(cfg.plan, Plan::Waypoints { teleport: true, .. }) {
                                wp_reached = None; // a correction means we are not where we thought
                            }
                        }
                        if !spawned {
                            wr.send(&play::PlayerLoaded {}).await?;
                            spawned = true;
                        }
                    }
                    cb::CHUNK_BATCH_FINISHED => {
                        wr.send(&play::ChunkBatchReceived { desired_chunks_per_tick: cfg.desired_chunks_per_tick }).await?;
                    }
                    cb::LEVEL_CHUNK_WITH_LIGHT => {
                        if body.len() < 8 { bail!("short chunk packet"); }
                        let x = i32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                        let z = i32::from_be_bytes([body[4], body[5], body[6], body[7]]);
                        rep.chunks_received += 1;
                        rep.chunk_payload_bytes += body.len() as u64;
                        live.chunks.fetch_add(1, Ordering::Relaxed);
                        if rep.first_chunk_ms.is_none() { rep.first_chunk_ms = ms(t0); }
                        view.loaded.insert((x, z));
                        view.ever.insert((x, z));
                        view.missing.remove(&(x, z));
                        view.inner_missing.remove(&(x, z));
                    }
                    cb::FORGET_LEVEL_CHUNK => {
                        let f: play::ForgetLevelChunk = decode_body(&body)?;
                        let x = f.pos as i32;
                        let z = (f.pos >> 32) as i32;
                        view.loaded.remove(&(x, z));
                        if let (Some((cx, cz)), Some(r)) = (view.center, view.radius) {
                            if in_view(cx, cz, r, x, z, true) {
                                view.missing.insert((x, z));
                            }
                            if in_view(cx, cz, r, x, z, false) {
                                view.inner_missing.insert((x, z));
                            }
                        }
                    }
                    cb::DISCONNECT => {
                        let d: play::Disconnect = decode_body(&body)?;
                        rep.disconnect = Some(d.reason.to_plain());
                        bail!("disconnected: {}", d.reason.to_plain());
                    }
                    cb::START_CONFIGURATION => bail!("server requested reconfiguration (unsupported by the bench bot)"),
                    _ => {}
                }
                // initial view progress
                if !initial_done && view.center.is_some() && view.radius.is_some() && view.expected > 0 {
                    if rep.initial_view_chunks.is_none() { rep.initial_view_chunks = Some(view.expected); }
                    if !half_done && view.missing.len() * 2 <= view.expected {
                        half_done = true;
                        rep.half_view_ms = ms(t0);
                    }
                    if !inner_done && view.inner_missing.is_empty() {
                        inner_done = true;
                        rep.inner_view_ms = ms(t0);
                    }
                    if view.ready() {
                        initial_done = true;
                        rep.view_complete_ms = ms(t0);
                        rep.chunks_at_view_complete = Some(rep.chunks_received);
                        live.state.store(STATE_VIEW_COMPLETE, Ordering::Relaxed);
                    }
                }
                let _ = server_vd;
            }
            _ = ticker.tick() => {
                let Some((x, y, z)) = pos else { continue };
                if !spawned { continue; }
                // Like the vanilla client's loading screen: no movement until the initial view has
                // arrived (fallback after 60 s so a server that never completes still gets load).
                if !initial_done && !matches!(cfg.plan, Plan::Idle) && t0.elapsed() < Duration::from_secs(60) {
                    continue;
                }
                tick_no += 1;
                match &cfg.plan {
                    Plan::Idle => {}
                    Plan::Walk { heading_deg, speed, y: ty, every_ticks, climb } => {
                        let every = (*every_ticks).max(1);
                        if !tick_no.is_multiple_of(every as u64) || (!climb && (ty - y).abs() > 0.5) {
                            wr.send(&play::ClientTickEnd {}).await?;
                            continue;
                        }
                        let (mut nx, mut ny, mut nz) = (x, y, z);
                        if (ty - y).abs() > 0.5 {
                            ny = if *ty > y { (y + 9.0).min(*ty) } else { (y - 9.0).max(*ty) };
                        } else {
                            let a = heading_deg.to_radians();
                            nx += speed * every as f64 * a.cos();
                            nz += speed * every as f64 * a.sin();
                        }
                        pos = Some((nx, ny, nz));
                        wr.send(&play::MovePlayerPos { x: nx, y: ny, z: nz, flags: 0 }).await?;
                        wr.send(&play::ClientTickEnd {}).await?;
                    }
                    Plan::Waypoints { pts, y: ty, step, every_ticks, timeout, teleport } => {
                        if plan_done { continue; }
                        let Some(&(wx, wz)) = pts.get(wp_idx) else { continue };
                        let move_tick = tick_no.is_multiple_of((*every_ticks).max(1) as u64);
                        if *teleport && wp_reached.is_none() {
                            // the driver teleports us; "reached" once the server put us in that chunk
                            let here = ((x.floor() as i64).div_euclid(16) as i32, (z.floor() as i64).div_euclid(16) as i32);
                            if here == (wx, wz) {
                                wp_reached = Some(Instant::now());
                            }
                            wr.send(&play::ClientTickEnd {}).await?;
                        } else if wp_reached.is_none() && !move_tick {
                            wr.send(&play::ClientTickEnd {}).await?;
                        } else if wp_reached.is_none() {
                            let (tx, tz) = (wx as f64 * 16.0 + 8.0, wz as f64 * 16.0 + 8.0);
                            let (dx, dy, dz) = (tx - x, ty - y, tz - z);
                            let d = (dx * dx + dy * dy + dz * dz).sqrt();
                            let np = if d <= *step { (tx, *ty, tz) } else { (x + dx / d * step, y + dy / d * step, z + dz / d * step) };
                            pos = Some(np);
                            wr.send(&play::MovePlayerPos { x: np.0, y: np.1, z: np.2, flags: 0 }).await?;
                            wr.send(&play::ClientTickEnd {}).await?;
                            if d <= *step { wp_reached = Some(Instant::now()); }
                        } else if view.center == Some((wx, wz)) && view.ready() {
                            rep.waypoints.push(WaypointRecord {
                                index: wp_idx,
                                chunk: (wx, wz),
                                reached_s: wp_reached.map(|t| t.duration_since(t0).as_secs_f64()).unwrap_or(f64::NAN),
                                complete_s: t0.elapsed().as_secs_f64(),
                                unique_chunks_total: view.ever.len(),
                            });
                            wp_idx += 1;
                            wp_reached = None;
                            wp_started = Instant::now();
                            live.waypoint.store(wp_idx as u64, Ordering::Relaxed);
                            if wp_idx >= pts.len() {
                                plan_done = true;
                                live.state.store(STATE_PLAN_DONE, Ordering::Relaxed);
                                if exit_when_done { rep.unique_chunks = view.ever.len(); return Ok(()); }
                            }
                        } else {
                            wr.send(&play::ClientTickEnd {}).await?;
                        }
                        if !plan_done && wp_started.elapsed() > *timeout {
                            bail!("waypoint {wp_idx} {:?} not complete within {timeout:?} (missing {} of {} chunks, center {:?})",
                                (wx, wz), view.missing.len(), view.expected, view.center);
                        }
                    }
                }
            }
        }
        rep.unique_chunks = view.ever.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_geometry_matches_vanilla_counts() {
        // Counts of ChunkTrackingView.Positioned (computed independently from the vanilla formula).
        assert_eq!(view_chunks(0, 0, 4, false).len(), 77);
        assert_eq!(view_chunks(0, 0, 8, false).len(), 257);
        assert_eq!(view_chunks(5, -3, 32, false).len(), 3461);
        // tracked set: 117 at view 4 (also what the official server sent mc-protocol's probe)
        assert_eq!(view_chunks(0, 0, 4, true).len(), 117);
        assert_eq!(view_chunks(0, 0, 8, true).len(), 329);
        assert!(in_view(0, 0, 2, 2, 2, false));
        assert!(!in_view(0, 0, 2, 3, 3, false));
        assert!(in_view(0, 0, 2, 3, 3, true));
    }
}
