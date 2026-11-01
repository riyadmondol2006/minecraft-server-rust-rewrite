//! Java modified UTF-8 (DataInput/DataOutput writeUTF encoding).

use std::borrow::Cow;

/// Encode a Rust string as Java modified UTF-8: NUL becomes `C0 80`, supplementary
/// characters become two 3-byte surrogate encodings.
pub fn encode_mutf8(s: &str) -> Cow<'_, [u8]> {
    if s.bytes().all(|b| b != 0 && b < 0x80) || !s.chars().any(|c| c == '\0' || c as u32 > 0xFFFF) {
        return Cow::Borrowed(s.as_bytes());
    }
    let mut out = Vec::with_capacity(s.len() + 8);
    for c in s.chars() {
        let cp = c as u32;
        if cp == 0 {
            out.extend_from_slice(&[0xC0, 0x80]);
        } else if cp > 0xFFFF {
            let mut buf = [0u16; 2];
            for unit in c.encode_utf16(&mut buf) {
                let u = *unit as u32;
                out.push((0xE0 | (u >> 12)) as u8);
                out.push((0x80 | ((u >> 6) & 0x3F)) as u8);
                out.push((0x80 | (u & 0x3F)) as u8);
            }
        } else {
            let mut b = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
        }
    }
    Cow::Owned(out)
}

/// Decode Java modified UTF-8. Unpaired surrogates are replaced with U+FFFD (like a lossy decode).
pub fn decode_mutf8(bytes: &[u8]) -> Option<Cow<'_, str>> {
    if bytes.iter().all(|&b| b != 0 && b < 0x80) {
        return std::str::from_utf8(bytes).ok().map(Cow::Borrowed);
    }
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i] as u32;
        if a & 0x80 == 0 {
            if a == 0 {
                return None;
            }
            units.push(a as u16);
            i += 1;
        } else if a & 0xE0 == 0xC0 {
            let b = *bytes.get(i + 1)? as u32;
            if b & 0xC0 != 0x80 {
                return None;
            }
            units.push((((a & 0x1F) << 6) | (b & 0x3F)) as u16);
            i += 2;
        } else if a & 0xF0 == 0xE0 {
            let b = *bytes.get(i + 1)? as u32;
            let c = *bytes.get(i + 2)? as u32;
            if b & 0xC0 != 0x80 || c & 0xC0 != 0x80 {
                return None;
            }
            units.push((((a & 0x0F) << 12) | ((b & 0x3F) << 6) | (c & 0x3F)) as u16);
            i += 3;
        } else {
            return None;
        }
    }
    Some(Cow::Owned(String::from_utf16_lossy(&units)))
}
