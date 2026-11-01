//! Cheap structural PNG validation for skin uploads.
//!
//! A skin must be a PNG of exactly 64×64 or 64×32 pixels. We check the signature, the
//! mandatory `IHDR` chunk (with its CRC), the colour-type/bit-depth combination, walk the
//! chunk list for CRC/length sanity, require an `IDAT` and a terminating `IEND`. Pixel data is
//! not decoded: MineSkin (and the client) do that; bounding the size to 1 MiB bounds the
//! work here.

use crate::error::SkinError;

/// PNG file signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
/// Largest skin file accepted anywhere (download or local file).
pub const MAX_SKIN_BYTES: usize = 1024 * 1024;

fn crc32(data: &[u8]) -> u32 {
    // Bitwise CRC-32/ISO-HDLC; chunk payloads are <= 1 MiB so a table is not needed.
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn invalid(msg: &str) -> SkinError {
    SkinError::InvalidArgument(format!("not a valid skin image: {msg}"))
}

/// Validate a skin PNG; returns `(width, height)`.
pub fn validate_skin_png(data: &[u8]) -> Result<(u32, u32), SkinError> {
    if data.len() > MAX_SKIN_BYTES {
        return Err(invalid("file is larger than 1 MiB"));
    }
    if data.len() < PNG_SIGNATURE.len() || data[..8] != PNG_SIGNATURE {
        return Err(invalid("missing PNG signature"));
    }
    let mut pos = 8;
    let mut dims = None;
    let mut saw_idat = false;
    let mut saw_iend = false;
    let mut first = true;
    while pos < data.len() {
        let header = data.get(pos..pos + 8).ok_or_else(|| invalid("truncated chunk header"))?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let ty = [header[4], header[5], header[6], header[7]];
        let body_start = pos + 8;
        let body_end = body_start.checked_add(len).ok_or_else(|| invalid("chunk too large"))?;
        let crc_end = body_end.checked_add(4).ok_or_else(|| invalid("chunk too large"))?;
        if crc_end > data.len() {
            return Err(invalid("truncated chunk"));
        }
        let stored = u32::from_be_bytes([data[body_end], data[body_end + 1], data[body_end + 2], data[body_end + 3]]);
        if crc32(&data[pos + 4..body_end]) != stored {
            return Err(invalid("chunk CRC mismatch"));
        }
        if first {
            if &ty != b"IHDR" || len != 13 {
                return Err(invalid("first chunk is not a valid IHDR"));
            }
            let b = &data[body_start..body_end];
            let w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let h = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
            let (depth, color, compression, filter, interlace) = (b[8], b[9], b[10], b[11], b[12]);
            let depth_ok = match color {
                0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
                3 => matches!(depth, 1 | 2 | 4 | 8),
                2 | 4 | 6 => matches!(depth, 8 | 16),
                _ => false,
            };
            if !depth_ok || compression != 0 || filter != 0 || interlace > 1 {
                return Err(invalid("unsupported PNG header"));
            }
            if !matches!((w, h), (64, 64) | (64, 32)) {
                return Err(invalid(&format!("dimensions must be 64x64 or 64x32, got {w}x{h}")));
            }
            dims = Some((w, h));
            first = false;
        } else {
            match &ty {
                b"IHDR" => return Err(invalid("duplicate IHDR")),
                b"IDAT" => saw_idat = true,
                b"IEND" => {
                    saw_iend = true;
                    break;
                }
                _ => {}
            }
        }
        pos = crc_end;
    }
    match (dims, saw_idat, saw_iend) {
        (Some(d), true, true) => Ok(d),
        (None, _, _) => Err(invalid("missing IHDR")),
        (_, false, _) => Err(invalid("no image data")),
        (_, _, false) => Err(invalid("missing IEND")),
    }
}

#[cfg(test)]
pub(crate) fn test_png(width: u32, height: u32) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut crc_in = ty.to_vec();
        crc_in.extend_from_slice(body);
        out.extend_from_slice(&crc_in);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }
    let mut out = PNG_SIGNATURE.to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // zlib stream "stored" empty block: 78 01 01 00 00 ff ff 00 00 00 01
    chunk(&mut out, b"IDAT", &[0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01]);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_64x64_and_64x32() {
        assert_eq!(validate_skin_png(&test_png(64, 64)).unwrap(), (64, 64));
        assert_eq!(validate_skin_png(&test_png(64, 32)).unwrap(), (64, 32));
    }

    #[test]
    fn rejects_other_sizes() {
        for (w, h) in [(32, 32), (128, 128), (64, 48), (0, 0), (64, 63), (65, 64)] {
            assert!(validate_skin_png(&test_png(w, h)).is_err(), "{w}x{h}");
        }
    }

    #[test]
    fn rejects_non_png() {
        assert!(validate_skin_png(b"").is_err());
        assert!(validate_skin_png(b"GIF89a....").is_err());
        assert!(validate_skin_png(b"<html>hello</html>").is_err());
        assert!(validate_skin_png(&PNG_SIGNATURE).is_err());
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.extend_from_slice(&[0; 64]);
        assert!(validate_skin_png(&jpeg).is_err());
    }

    #[test]
    fn rejects_corruption() {
        let good = test_png(64, 64);
        // flipped IHDR byte => CRC mismatch
        let mut bad = good.clone();
        bad[17] ^= 1;
        assert!(validate_skin_png(&bad).is_err());
        // truncated
        assert!(validate_skin_png(&good[..good.len() - 5]).is_err());
        assert!(validate_skin_png(&good[..20]).is_err());
        // missing IEND
        assert!(validate_skin_png(&good[..good.len() - 12]).is_err());
        // absurd chunk length
        let mut huge = good.clone();
        huge[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate_skin_png(&huge).is_err());
    }

    #[test]
    fn rejects_oversize() {
        let mut big = test_png(64, 64);
        big.resize(MAX_SKIN_BYTES + 1, 0);
        assert!(validate_skin_png(&big).is_err());
    }

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
