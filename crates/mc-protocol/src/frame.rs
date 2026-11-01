//! Framing (vanilla `Varint21FrameDecoder` / `Varint21LengthFieldPrepender`) and compression
//! (vanilla `CompressionDecoder` / `CompressionEncoder`).

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

use crate::codec::{ProtoError, Reader, Result, WriteExt, varint_len};

/// Largest frame body representable by a 3-byte varint (vanilla `MAX_VARINT21_BYTES`).
pub const MAX_FRAME_LEN: usize = (1 << 21) - 1;
/// vanilla: CompressionDecoder.MAXIMUM_COMPRESSED_LENGTH
pub const MAX_COMPRESSED_LEN: usize = 2_097_152;
/// vanilla: CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH
pub const MAX_UNCOMPRESSED_LEN: usize = 8_388_608;

/// Incremental frame splitter. Feed raw (already decrypted) bytes, pull complete frames.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    start: usize,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn feed(&mut self, data: &[u8]) {
        if self.start > 0 && self.start == self.buf.len() {
            self.buf.clear();
            self.start = 0;
        }
        self.buf.extend_from_slice(data);
    }
    /// Bytes buffered but not yet returned as frames.
    pub fn buffered(&self) -> usize {
        self.buf.len() - self.start
    }
    /// Take the raw unconsumed bytes (used when handing a socket over).
    pub fn take_buffered(&mut self) -> Vec<u8> {
        let v = self.buf[self.start..].to_vec();
        self.buf.clear();
        self.start = 0;
        v
    }
    /// vanilla: Varint21FrameDecoder.decode
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>> {
        let data = &self.buf[self.start..];
        let mut len: u32 = 0;
        let mut header = 0;
        let mut complete = false;
        for (i, &b) in data.iter().take(3).enumerate() {
            len |= ((b & 0x7F) as u32) << (7 * i);
            header = i + 1;
            if b & 0x80 == 0 {
                complete = true;
                break;
            }
        }
        if !complete {
            if data.len() >= 3 {
                return Err(ProtoError::Frame("length wider than 21-bit".into()));
            }
            return Ok(None);
        }
        let len = len as usize;
        if len == 0 {
            return Err(ProtoError::Frame("Frame length cannot be zero".into()));
        }
        if data.len() - header < len {
            return Ok(None);
        }
        let frame = data[header..header + len].to_vec();
        self.start += header + len;
        // Compact occasionally so the buffer does not grow without bound.
        if self.start > 1 << 16 && self.start * 2 > self.buf.len() {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        Ok(Some(frame))
    }
}

/// Prepend the varint21 length (vanilla `Varint21LengthFieldPrepender`).
pub fn write_frame(out: &mut Vec<u8>, body: &[u8]) -> Result<()> {
    if varint_len(body.len() as i32) > 3 || body.len() > MAX_FRAME_LEN {
        return Err(ProtoError::Frame(format!("Packet too large: size {} is over 8", body.len())));
    }
    out.put_varint(body.len() as i32);
    out.extend_from_slice(body);
    Ok(())
}

/// Stateful zlib compressor/decompressor for one connection.
pub struct Compressor {
    pub threshold: i32,
    deflate: Compress,
    inflate: Decompress,
}

impl Compressor {
    pub fn new(threshold: i32) -> Self {
        // java.util.zip.Deflater() uses the zlib default level (6).
        Self::with_level(threshold, 6)
    }
    pub fn with_level(threshold: i32, level: u32) -> Self {
        Compressor {
            threshold,
            deflate: Compress::new(Compression::new(level.clamp(1, 9)), true),
            inflate: Decompress::new(true),
        }
    }

    /// vanilla: CompressionEncoder.encode — returns the frame body (data-length varint + payload).
    pub fn compress(&mut self, packet: &[u8], out: &mut Vec<u8>) -> Result<()> {
        if packet.len() > MAX_UNCOMPRESSED_LEN {
            return Err(ProtoError::Compression(format!(
                "Packet too big (is {}, should be less than 8388608)",
                packet.len()
            )));
        }
        if (packet.len() as i64) < self.threshold as i64 {
            out.put_varint(0);
            out.extend_from_slice(packet);
            return Ok(());
        }
        out.put_varint(packet.len() as i32);
        self.deflate.reset();
        let start = out.len();
        out.reserve(packet.len() / 2 + 64);
        loop {
            let before_in = self.deflate.total_in() as usize;
            if out.capacity() - out.len() < 64 {
                out.reserve(out.capacity().max(4096));
            }
            let status = self
                .deflate
                .compress_vec(&packet[before_in..], out, FlushCompress::Finish)
                .map_err(|e| ProtoError::Compression(e.to_string()))?;
            if status == Status::StreamEnd {
                break;
            }
        }
        debug_assert!(out.len() > start);
        Ok(())
    }

    /// vanilla: CompressionDecoder.decode (with validateDecompressed = true on the server).
    pub fn decompress(&mut self, frame: &[u8], validate: bool) -> Result<Vec<u8>> {
        let mut r = Reader::new(frame);
        let declared = r.varint()?;
        if declared == 0 {
            return Ok(r.rest().to_vec());
        }
        if declared < 0 {
            return Err(ProtoError::Compression(format!("negative uncompressed length {declared}")));
        }
        let declared = declared as usize;
        if validate {
            if (declared as i64) < self.threshold as i64 {
                return Err(ProtoError::Compression(format!(
                    "Badly compressed packet - size of {declared} is below server threshold of {}",
                    self.threshold
                )));
            }
            if declared > MAX_UNCOMPRESSED_LEN {
                return Err(ProtoError::Compression(format!(
                    "Badly compressed packet - size of {declared} is larger than protocol maximum of 8388608"
                )));
            }
        } else if declared > MAX_UNCOMPRESSED_LEN {
            // Never allocate more than the protocol maximum, even when not validating.
            return Err(ProtoError::Compression(format!("declared size {declared} too large")));
        }
        let input = r.rest();
        let mut out = Vec::with_capacity(declared);
        self.inflate.reset(true);
        loop {
            let consumed = self.inflate.total_in() as usize;
            let status = self
                .inflate
                .decompress_vec(&input[consumed..], &mut out, FlushDecompress::Finish)
                .map_err(|e| ProtoError::Compression(e.to_string()))?;
            match status {
                Status::StreamEnd => break,
                _ if out.len() == declared => break,
                _ if self.inflate.total_in() as usize == input.len() => break,
                Status::BufError => break,
                Status::Ok => {}
            }
        }
        if out.len() != declared {
            return Err(ProtoError::Compression(format!(
                "Badly compressed packet - actual length of uncompressed payload {} is does not match declared size {declared}",
                out.len()
            )));
        }
        Ok(out)
    }
}

/// Encode one packet (id + body already serialized in `packet`) into a complete frame,
/// optionally compressed. Encryption is applied by the caller over the returned bytes.
pub fn encode_frame(packet: &[u8], compressor: Option<&mut Compressor>, out: &mut Vec<u8>) -> Result<()> {
    match compressor {
        None => write_frame(out, packet),
        Some(c) => {
            let mut body = Vec::with_capacity(packet.len() + 5);
            c.compress(packet, &mut body)?;
            write_frame(out, &body)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_and_join() {
        let mut out = Vec::new();
        write_frame(&mut out, b"hello").unwrap();
        write_frame(&mut out, &[7u8; 300]).unwrap();
        let mut d = FrameDecoder::new();
        // Feed one byte at a time.
        let mut frames = Vec::new();
        for b in &out {
            d.feed(&[*b]);
            while let Some(f) = d.next_frame().unwrap() {
                frames.push(f);
            }
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0], b"hello");
        assert_eq!(frames[1], vec![7u8; 300]);
    }

    #[test]
    fn frame_errors() {
        let mut d = FrameDecoder::new();
        d.feed(&[0]);
        assert!(d.next_frame().is_err());
        let mut d = FrameDecoder::new();
        d.feed(&[0x80, 0x80, 0x80, 0x01]);
        assert!(d.next_frame().is_err());
        let mut v = Vec::new();
        assert!(write_frame(&mut v, &vec![0u8; MAX_FRAME_LEN + 1]).is_err());
    }

    #[test]
    fn compression_round_trip() {
        let mut c = Compressor::new(256);
        let small = b"tiny".to_vec();
        let big: Vec<u8> = (0..10_000u32).map(|i| (i % 7) as u8).collect();
        for p in [&small, &big] {
            let mut body = Vec::new();
            c.compress(p, &mut body).unwrap();
            assert_eq!(&c.decompress(&body, true).unwrap(), p);
        }
        // Compressed below threshold is rejected (vanilla validateDecompressed).
        let mut lax = Compressor::new(0);
        let mut body = Vec::new();
        lax.compress(&small, &mut body).unwrap();
        assert!(c.decompress(&body, true).is_err());
        // Declared size mismatch is rejected.
        let mut body = Vec::new();
        c.compress(&big, &mut body).unwrap();
        let mut tampered = Vec::new();
        tampered.put_varint(big.len() as i32 + 1);
        tampered.extend_from_slice(&body[varint_len(big.len() as i32)..]);
        assert!(c.decompress(&tampered, true).is_err());
        // Over the protocol maximum is rejected before allocating.
        let mut huge = Vec::new();
        huge.put_varint(MAX_UNCOMPRESSED_LEN as i32 + 1);
        huge.extend_from_slice(&[0x78, 0x9c]);
        assert!(c.decompress(&huge, true).is_err());
        assert!(c.decompress(&huge, false).is_err());
        // Garbage zlib data errors instead of panicking.
        let mut junk = Vec::new();
        junk.put_varint(1000);
        junk.extend_from_slice(&[1, 2, 3, 4, 5]);
        assert!(c.decompress(&junk, true).is_err());
    }
}
