//! One TCP connection: framing, AES/CFB8, zlib, packet payload I/O (vanilla `Connection`
//! pipeline: splitter → decrypt → decompress → decoder, and the reverse for outbound).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mc_protocol::crypto::{Cfb8Decryptor, Cfb8Encryptor};
use mc_protocol::frame::{Compressor, FrameDecoder, encode_frame};
use mc_protocol::{Component, Packet, ProtoError, encode_packet};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;

use crate::metrics::Metrics;

/// Read side of a connection.
pub struct ConnReader {
    pub stream: OwnedReadHalf,
    frames: FrameDecoder,
    decrypt: Option<Cfb8Decryptor>,
    decompress: Option<Compressor>,
    buf: Box<[u8]>,
    metrics: Arc<Metrics>,
}

/// Write side of a connection.
pub struct ConnWriter {
    pub stream: OwnedWriteHalf,
    encrypt: Option<Cfb8Encryptor>,
    compress: Option<Compressor>,
    out: Vec<u8>,
    metrics: Arc<Metrics>,
}

/// A connection before the play phase (both halves owned by one task).
pub struct Conn {
    pub r: ConnReader,
    pub w: ConnWriter,
    pub addr: SocketAddr,
}

impl Conn {
    pub fn new(stream: TcpStream, addr: SocketAddr, metrics: Arc<Metrics>) -> Self {
        stream.set_nodelay(true).ok();
        let (rs, ws) = stream.into_split();
        Conn {
            r: ConnReader {
                stream: rs,
                frames: FrameDecoder::new(),
                decrypt: None,
                decompress: None,
                buf: vec![0u8; 64 * 1024].into_boxed_slice(),
                metrics: metrics.clone(),
            },
            w: ConnWriter { stream: ws, encrypt: None, compress: None, out: Vec::with_capacity(4096), metrics },
            addr,
        }
    }

    pub fn enable_encryption(&mut self, key: &[u8; 16]) {
        self.r.decrypt = Some(Cfb8Decryptor::new(key));
        self.w.encrypt = Some(Cfb8Encryptor::new(key));
    }

    pub fn enable_compression(&mut self, threshold: i32, level: u32) {
        self.r.decompress = Some(Compressor::new(threshold));
        self.w.compress = Some(Compressor::with_level(threshold, level));
    }

    pub async fn send<P: Packet>(&mut self, p: &P) -> Result<(), ProtoError> {
        self.w.send(p).await
    }

    pub async fn read_payload(&mut self) -> Result<Vec<u8>, ProtoError> {
        self.r.read_payload().await
    }
}

impl ConnReader {
    /// Next packet payload (id + body), decrypted and decompressed.
    pub async fn read_payload(&mut self) -> Result<Vec<u8>, ProtoError> {
        loop {
            if let Some(frame) = self.frames.next_frame()? {
                return match &mut self.decompress {
                    Some(c) => c.decompress(&frame, true),
                    None => Ok(frame),
                };
            }
            let n = self.stream.read(&mut self.buf).await.map_err(|e| ProtoError::Other(format!("io: {e}")))?;
            if n == 0 {
                return Err(ProtoError::Other("connection closed".into()));
            }
            self.metrics.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
            let data = &mut self.buf[..n];
            if let Some(d) = &mut self.decrypt {
                d.decrypt(data);
            }
            self.frames.feed(data);
        }
    }

    /// Raw bytes already read but not yet framed (used by legacy ping detection).
    pub fn feed_raw(&mut self, data: &[u8]) {
        self.frames.feed(data);
    }
}

impl ConnWriter {
    /// Queue one payload into the output buffer (framed, compressed). Call `flush` to send.
    pub fn queue_payload(&mut self, payload: &[u8]) -> Result<(), ProtoError> {
        encode_frame(payload, self.compress.as_mut(), &mut self.out)
    }

    pub async fn flush(&mut self) -> Result<(), ProtoError> {
        if self.out.is_empty() {
            return Ok(());
        }
        if let Some(e) = &mut self.encrypt {
            e.encrypt(&mut self.out);
        }
        self.stream.write_all(&self.out).await.map_err(|e| ProtoError::Other(format!("io: {e}")))?;
        self.metrics.bytes_out.fetch_add(self.out.len() as u64, Ordering::Relaxed);
        self.out.clear();
        Ok(())
    }

    pub async fn send<P: Packet>(&mut self, p: &P) -> Result<(), ProtoError> {
        self.queue_payload(&encode_packet(p))?;
        self.flush().await
    }

    pub fn pending(&self) -> usize {
        self.out.len()
    }
}

/// Messages from the game thread to a connection's writer task.
pub enum OutMsg {
    Payload(Vec<u8>),
    Shared(Arc<Vec<u8>>),
    /// Send a disconnect packet (play phase), flush, and close (boxed: rare and large).
    Disconnect(Box<Component>),
}

/// Handle used by the game thread to send packets to one client. Cheap to clone.
#[derive(Clone)]
pub struct Outbound {
    tx: mpsc::UnboundedSender<OutMsg>,
    queued: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
}

/// Kick clients whose unsent backlog exceeds this many bytes (slow or stuck readers).
pub const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;

impl Outbound {
    pub fn new() -> (Outbound, mpsc::UnboundedReceiver<OutMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Outbound { tx, queued: Arc::new(AtomicUsize::new(0)), closed: Arc::new(AtomicBool::new(false)) }, rx)
    }
    pub fn send<P: Packet>(&self, p: &P) {
        self.send_payload(encode_packet(p));
    }
    pub fn send_payload(&self, payload: Vec<u8>) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let n = self.queued.fetch_add(payload.len(), Ordering::Relaxed) + payload.len();
        if n > MAX_QUEUED_BYTES {
            self.disconnect(Component::translatable("disconnect.timeout", vec![]));
            return;
        }
        let _ = self.tx.send(OutMsg::Payload(payload));
    }
    pub fn send_shared(&self, payload: Arc<Vec<u8>>) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        self.queued.fetch_add(payload.len(), Ordering::Relaxed);
        let _ = self.tx.send(OutMsg::Shared(payload));
    }
    pub fn disconnect(&self, reason: Component) {
        if !self.closed.swap(true, Ordering::Relaxed) {
            let _ = self.tx.send(OutMsg::Disconnect(Box::new(reason)));
        }
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed) || self.tx.is_closed()
    }
    pub fn queued_bytes(&self) -> usize {
        self.queued.load(Ordering::Relaxed)
    }
}

/// Writer task for the play phase: batches queued payloads into one encrypted write.
pub async fn run_writer(mut w: ConnWriter, mut rx: mpsc::UnboundedReceiver<OutMsg>, out: Outbound) {
    use mc_protocol::packets::play;
    // Keep only the counters: a sender clone here would keep `rx` open after the game and the
    // reader dropped theirs, so a client that left while nothing was queued for it parked this
    // task (socket write half, buffers, fd) forever (QA-5, docs/qa-findings.md; qa agent).
    let Outbound { tx, queued, closed } = out;
    drop(tx);
    'outer: while let Some(first) = rx.recv().await {
        let mut msg = Some(first);
        while let Some(m) = msg.take() {
            let r = match m {
                OutMsg::Payload(p) => {
                    queued.fetch_sub(p.len(), Ordering::Relaxed);
                    w.queue_payload(&p)
                }
                OutMsg::Shared(p) => {
                    queued.fetch_sub(p.len(), Ordering::Relaxed);
                    w.queue_payload(&p)
                }
                OutMsg::Disconnect(reason) => {
                    let _ = w.queue_payload(&encode_packet(&play::Disconnect { reason: *reason }));
                    let _ = w.flush().await;
                    let _ = w.stream.shutdown().await;
                    break 'outer;
                }
            };
            if r.is_err() {
                break 'outer;
            }
            if w.pending() < 512 * 1024 {
                msg = rx.try_recv().ok();
            }
        }
        if w.flush().await.is_err() {
            break;
        }
    }
    closed.store(true, Ordering::Relaxed);
}
