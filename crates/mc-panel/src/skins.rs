//! Built-in skin restoring support in the panel (docs/skins.md):
//! - `[skins]` of `mcrs.toml` while the instance is stopped (read, validate with `mc-skins`,
//!   rewrite only that table, keep every other line);
//! - head previews: the skin texture is fetched **by the panel** from an allow-listed host
//!   (`textures.minecraft.net`, `/texture/<hex>` only, no redirects, size-capped), decoded and
//!   reduced to the 8×8 face + hat overlay, re-encoded as a tiny PNG. The browser never loads a
//!   user-supplied URL.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_skins::{FieldError, SkinsConfig};
use parking_lot::Mutex;

// ---------------------------------------------------------------------------------------------
// mcrs.toml [skins]

pub const MCRS_TOML: &str = "mcrs.toml";
const MAX_TOML: usize = 1 << 20;

fn read_toml(dir: &Path) -> Result<String, String> {
    let p = dir.join(MCRS_TOML);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("reading mcrs.toml: {e}")),
        Ok(m) if !m.is_file() => Err("mcrs.toml is not a regular file".into()),
        Ok(m) if m.len() as usize > MAX_TOML => Err("mcrs.toml is too large".into()),
        Ok(_) => std::fs::read_to_string(&p).map_err(|e| format!("reading mcrs.toml: {e}")),
    }
}

/// Current `[skins]` (defaults when absent) as the server would load it.
pub fn read_config(dir: &Path) -> Result<SkinsConfig, String> {
    let text = read_toml(dir)?;
    SkinsConfig::from_toml_document(&text).map(SkinsConfig::sanitized).map_err(|e| format!("mcrs.toml: {e}"))
}

/// Replace the `[skins]` table (and its sub-tables, inline/dotted forms) of a document with
/// `section`, keeping every other table, key and comment byte-for-byte.
pub fn replace_skins_section(doc: &str, section: &str) -> Result<String, String> {
    let mut d: toml_edit::DocumentMut = doc.parse().map_err(|e| format!("mcrs.toml is not valid TOML: {e}"))?;
    d.remove("skins");
    let mut out = d.to_string();
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(section.trim_end());
    out.push('\n');
    // Every non-skins value must read back identically.
    let before: toml::Table = toml::from_str(doc).map_err(|e| format!("mcrs.toml is not valid TOML: {e}"))?;
    let after: toml::Table = toml::from_str(&out).map_err(|e| format!("rewriting mcrs.toml would produce invalid TOML: {e}"))?;
    let strip = |mut t: toml::Table| {
        t.remove("skins");
        t
    };
    if strip(before) != strip(after) {
        return Err("rewriting [skins] would change other settings; not written".into());
    }
    Ok(out)
}

/// Validation failure of a posted config.
#[derive(Debug)]
pub enum ConfigWriteError {
    Invalid(Vec<FieldError>),
    Other(String),
}

/// Validate `json` (keeping the stored API key when the redacted placeholder is posted back)
/// and write it into `mcrs.toml`. Returns the stored config.
pub fn write_config(dir: &Path, json: serde_json::Value) -> Result<SkinsConfig, ConfigWriteError> {
    let mut cfg = SkinsConfig::from_json(json).map_err(|e| ConfigWriteError::Other(e.to_string()))?;
    let text = read_toml(dir).map_err(ConfigWriteError::Other)?;
    let old = SkinsConfig::from_toml_document(&text).unwrap_or_default();
    cfg.keep_secrets_from(&old);
    let errors = cfg.validate();
    if !errors.is_empty() {
        return Err(ConfigWriteError::Invalid(errors));
    }
    let section = cfg.to_toml_section().map_err(|e| ConfigWriteError::Other(e.to_string()))?;
    let new = replace_skins_section(&text, &section).map_err(ConfigWriteError::Other)?;
    let back = SkinsConfig::from_toml_document(&new).map_err(|e| ConfigWriteError::Other(e.to_string()))?;
    if back.clone().sanitized() != cfg.clone().sanitized() {
        return Err(ConfigWriteError::Other("mcrs.toml [skins] did not read back identically; not written".into()));
    }
    crate::fsutil::write_atomic(&dir.join(MCRS_TOML), new.as_bytes())
        .map_err(|e| ConfigWriteError::Other(format!("writing mcrs.toml: {e}")))?;
    Ok(back)
}

// ---------------------------------------------------------------------------------------------
// Texture URL allow-list

pub const TEXTURE_HOST: &str = "textures.minecraft.net";

/// Canonical `https://textures.minecraft.net/texture/<hex>` for an allowed texture URL, or why
/// it is refused. Only the hex hash of the input is used to build the request.
pub fn canonical_texture_url(input: &str) -> Result<String, String> {
    if input.len() > 300 {
        return Err("texture URL too long".into());
    }
    let u = url::Url::parse(input).map_err(|_| "not a URL")?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http(s) texture URLs are allowed".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("credentials in the URL are not allowed".into());
    }
    match u.host() {
        Some(url::Host::Domain(h)) if h == TEXTURE_HOST => {}
        _ => return Err(format!("only {TEXTURE_HOST} texture URLs are allowed")),
    }
    if u.port().is_some() {
        return Err("explicit ports are not allowed".into());
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err("query strings are not allowed".into());
    }
    let hash = u.path().strip_prefix("/texture/").ok_or("not a texture path")?;
    if !(16..=128).contains(&hash.len()) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid texture hash".into());
    }
    Ok(format!("https://{TEXTURE_HOST}/texture/{}", hash.to_ascii_lowercase()))
}

// ---------------------------------------------------------------------------------------------
// PNG decode (just enough for skins) / encode

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
/// Largest texture accepted from the texture server.
pub const MAX_TEXTURE_BYTES: usize = 256 * 1024;

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = flate2::Crc::new();
    for p in parts {
        c.update(p);
    }
    c.sum()
}

/// Decode a skin PNG (64×64 or 64×32; 8-bit grey/RGB/palette/grey+alpha/RGBA, not
/// interlaced) to RGBA.
pub fn decode_skin_rgba(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if data.len() > MAX_TEXTURE_BYTES || data.len() < 8 || data[..8] != PNG_SIG {
        return Err("not a PNG".into());
    }
    let mut pos = 8;
    let (mut w, mut h, mut ct, mut depth) = (0u32, 0u32, 0u8, 0u8);
    let mut idat = Vec::new();
    let mut palette: Vec<[u8; 4]> = Vec::new();
    let mut ended = false;
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap_or_default()) as usize;
        let ty = &data[pos + 4..pos + 8];
        let end = pos.checked_add(12).and_then(|e| e.checked_add(len)).filter(|&e| e <= data.len()).ok_or("truncated PNG")?;
        let body = &data[pos + 8..pos + 8 + len];
        let crc = u32::from_be_bytes(data[end - 4..end].try_into().unwrap_or_default());
        if crc32(&[ty, body]) != crc {
            return Err("PNG CRC mismatch".into());
        }
        match ty {
            b"IHDR" if len == 13 => {
                w = u32::from_be_bytes(body[0..4].try_into().unwrap_or_default());
                h = u32::from_be_bytes(body[4..8].try_into().unwrap_or_default());
                depth = body[8];
                ct = body[9];
                if body[10] != 0 || body[11] != 0 {
                    return Err("unsupported PNG compression/filter".into());
                }
                if body[12] != 0 {
                    return Err("interlaced PNGs are not supported".into());
                }
            }
            b"PLTE" => palette = body.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2], 255]).collect(),
            b"tRNS" => {
                for (i, a) in body.iter().enumerate() {
                    if let Some(p) = palette.get_mut(i) {
                        p[3] = *a;
                    }
                }
            }
            b"IDAT" => {
                if idat.len() + body.len() > MAX_TEXTURE_BYTES {
                    return Err("PNG too large".into());
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => {
                ended = true;
                break;
            }
            _ => {}
        }
        pos = end;
    }
    if !ended || w == 0 {
        return Err("incomplete PNG".into());
    }
    if w != 64 || (h != 64 && h != 32) {
        return Err(format!("unexpected skin size {w}x{h} (64x64 or 64x32)"));
    }
    if depth != 8 {
        return Err("only 8-bit PNG skins are supported".into());
    }
    let channels: usize = match ct {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err("unsupported PNG colour type".into()),
    };
    if ct == 3 && palette.is_empty() {
        return Err("palette PNG without PLTE".into());
    }
    let stride = w as usize * channels;
    let expected = (stride + 1) * h as usize;
    let mut raw = Vec::with_capacity(expected);
    flate2::read::ZlibDecoder::new(&idat[..]).take(expected as u64 + 1).read_to_end(&mut raw).map_err(|e| format!("PNG data: {e}"))?;
    if raw.len() != expected {
        return Err("PNG data has the wrong size".into());
    }
    // vanilla PNG filters (None, Sub, Up, Average, Paeth)
    let mut px = vec![0u8; stride * h as usize];
    for y in 0..h as usize {
        let f = raw[y * (stride + 1)];
        let src = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let a = if x >= channels { px[y * stride + x - channels] } else { 0 } as i32;
            let b = if y > 0 { px[(y - 1) * stride + x] } else { 0 } as i32;
            let c = if y > 0 && x >= channels { px[(y - 1) * stride + x - channels] } else { 0 } as i32;
            let pred = match f {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return Err("bad PNG filter".into()),
            };
            px[y * stride + x] = (src[x] as i32 + pred) as u8;
        }
    }
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..(w * h) as usize {
        let s = &px[i * channels..(i + 1) * channels];
        let p = match ct {
            0 => [s[0], s[0], s[0], 255],
            2 => [s[0], s[1], s[2], 255],
            3 => *palette.get(s[0] as usize).ok_or("palette index out of range")?,
            4 => [s[0], s[0], s[0], s[1]],
            _ => [s[0], s[1], s[2], s[3]],
        };
        rgba.extend_from_slice(&p);
    }
    Ok((w, h, rgba))
}

/// Encode RGBA pixels as a PNG (filter 0, zlib).
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    for row in rgba.chunks_exact(w as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = std::io::Write::write_all(&mut z, &raw);
    let idat = z.finish().unwrap_or_default();
    let mut out = PNG_SIG.to_vec();
    let mut chunk = |ty: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(ty);
        out.extend_from_slice(body);
        out.extend_from_slice(&crc32(&[ty, body]).to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", &[]);
    out
}

/// The 8×8 head: face (8,8) with the hat layer (40,8) blended on top. Like the client
/// (vanilla `SkinTextureDownloader.processLegacySkin`), the face is opaque and a fully opaque
/// hat on a legacy 64×32 skin is ignored ("notch transparency hack").
pub fn face_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    let legacy_opaque_hat = h == 32 && (8..16).all(|y| (40..48).all(|x| at(x, y)[3] >= 128));
    let mut out = Vec::with_capacity(8 * 8 * 4);
    for y in 8..16 {
        for x in 8..16 {
            let f = at(x, y);
            let hat = at(x + 32, y);
            let a = if legacy_opaque_hat { 0u32 } else { hat[3] as u32 };
            let mix = |fc: u8, hc: u8| ((hc as u32 * a + fc as u32 * (255 - a) + 127) / 255) as u8;
            out.extend_from_slice(&[mix(f[0], hat[0]), mix(f[1], hat[1]), mix(f[2], hat[2]), 255]);
        }
    }
    out
}

/// Skin PNG bytes → 8×8 face PNG.
pub fn face_png(skin: &[u8]) -> Result<Vec<u8>, String> {
    let (w, h, rgba) = decode_skin_rgba(skin)?;
    Ok(encode_png(8, 8, &face_rgba(w, h, &rgba)))
}

// ---------------------------------------------------------------------------------------------
// Fetching (allow-listed, cached)

const CACHE_MAX: usize = 512;
const CACHE_TTL: Duration = Duration::from_secs(24 * 3600);

/// url → (fetched at, face PNG)
type FaceMap = HashMap<String, (Instant, Arc<Vec<u8>>)>;

pub struct TextureCache {
    client: reqwest::Client,
    faces: Mutex<FaceMap>,
    /// Serialises fetches (texture URLs are content-addressed: one fetch per hash).
    fetch: tokio::sync::Mutex<()>,
}

impl Default for TextureCache {
    fn default() -> Self {
        let client = mc_skins::http::build_client(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .connect_timeout(Duration::from_secs(5))
                .user_agent(concat!("mcrs-panel/", env!("CARGO_PKG_VERSION")))
        })
        .expect("HTTP client with bundled root certificates");
        TextureCache { client, faces: Mutex::new(HashMap::new()), fetch: tokio::sync::Mutex::new(()) }
    }
}

impl TextureCache {
    fn cached(&self, key: &str) -> Option<Arc<Vec<u8>>> {
        self.faces.lock().get(key).filter(|(t, _)| t.elapsed() < CACHE_TTL).map(|(_, v)| v.clone())
    }

    /// 8×8 face PNG for an allow-listed texture URL.
    pub async fn face(&self, input_url: &str) -> Result<Arc<Vec<u8>>, String> {
        let url = canonical_texture_url(input_url)?;
        if let Some(v) = self.cached(&url) {
            return Ok(v);
        }
        let _g = self.fetch.lock().await;
        if let Some(v) = self.cached(&url) {
            return Ok(v);
        }
        let mut resp = self.client.get(&url).send().await.map_err(|e| format!("texture fetch failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("texture server answered {}", resp.status()));
        }
        if resp.content_length().is_some_and(|l| l as usize > MAX_TEXTURE_BYTES) {
            return Err("texture too large".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("texture fetch failed: {e}"))? {
            if body.len() + chunk.len() > MAX_TEXTURE_BYTES {
                return Err("texture too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        let face = Arc::new(face_png(&body)?);
        let mut m = self.faces.lock();
        if m.len() >= CACHE_MAX {
            m.retain(|_, (t, _)| t.elapsed() < CACHE_TTL);
            if m.len() >= CACHE_MAX {
                m.clear();
            }
        }
        m.insert(url, (Instant::now(), face.clone()));
        Ok(face)
    }
}

/// Validate an uploaded skin PNG (structure via mc-skins, then a full decode).
pub fn validate_upload(png: &[u8]) -> Result<(u32, u32), String> {
    let dims = mc_skins::png::validate_skin_png(png).map_err(|e| e.to_string())?;
    if png.len() <= MAX_TEXTURE_BYTES {
        decode_skin_rgba(png)?;
    }
    Ok(dims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_allow_list_blocks_ssrf() {
        let h = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            canonical_texture_url(&format!("http://textures.minecraft.net/texture/{h}")).unwrap(),
            format!("https://textures.minecraft.net/texture/{h}")
        );
        assert_eq!(
            canonical_texture_url(&format!("https://TEXTURES.minecraft.net/texture/{}", h.to_uppercase())).unwrap(),
            format!("https://textures.minecraft.net/texture/{h}")
        );
        for bad in [
            format!("http://127.0.0.1/texture/{h}"),
            format!("http://localhost/texture/{h}"),
            format!("http://169.254.169.254/latest/meta-data/{h}"),
            format!("http://[::1]/texture/{h}"),
            format!("http://2130706433/texture/{h}"),
            format!("http://textures.minecraft.net.evil.com/texture/{h}"),
            format!("http://evil.com/textures.minecraft.net/texture/{h}"),
            format!("http://textures.minecraft.net@evil.com/texture/{h}"),
            format!("http://user:pw@textures.minecraft.net/texture/{h}"),
            format!("http://textures.minecraft.net:8080/texture/{h}"),
            format!("http://textures.minecraft.net/texture/{h}?x=http://127.0.0.1"),
            format!("http://textures.minecraft.net/texture/{h}#frag"),
            "http://textures.minecraft.net/texture/../../admin".to_string(),
            format!("http://textures.minecraft.net/texture/%2e%2e%2f{h}"),
            format!("http://textures.minecraft.net/other/{h}"),
            "file:///etc/passwd".to_string(),
            format!("gopher://textures.minecraft.net/texture/{h}"),
            format!("ftp://textures.minecraft.net/texture/{h}"),
            "http://textures.minecraft.net/texture/zz".to_string(),
            "not a url".to_string(),
            format!("http://textures.minecraft.net/texture/{}", "a".repeat(400)),
        ] {
            assert!(canonical_texture_url(&bad).is_err(), "{bad}");
        }
    }

    fn skin(h: u32, face: [u8; 4], hat: [u8; 4]) -> Vec<u8> {
        let mut rgba = vec![0u8; (64 * h * 4) as usize];
        for y in 8..16 {
            for x in 8..16 {
                let i = ((y * 64 + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&face);
                let j = ((y * 64 + x + 32) * 4) as usize;
                rgba[j..j + 4].copy_from_slice(&hat);
            }
        }
        encode_png(64, h, &rgba)
    }

    #[test]
    fn face_rendering() {
        let png = face_png(&skin(64, [10, 20, 30, 255], [0, 0, 0, 0])).unwrap();
        let (w, h, px) = {
            // our own 8x8 output is not a skin; decode its pixels by hand
            let mut z = Vec::new();
            let idat_len = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
            flate2::read::ZlibDecoder::new(&png[41..41 + idat_len]).read_to_end(&mut z).unwrap();
            (8, 8, z)
        };
        assert_eq!((w, h), (8, 8));
        assert_eq!(&px[1..5], &[10, 20, 30, 255]);
        // hat overlay wins where opaque
        let f = face_rgba(64, 64, &decode_skin_rgba(&skin(64, [10, 20, 30, 255], [200, 0, 0, 255])).unwrap().2);
        assert_eq!(&f[0..4], &[200, 0, 0, 255]);
        // legacy 64x32 skin with an opaque hat: hat ignored
        let f = face_rgba(64, 32, &decode_skin_rgba(&skin(32, [10, 20, 30, 255], [200, 0, 0, 255])).unwrap().2);
        assert_eq!(&f[0..4], &[10, 20, 30, 255]);
        // translucent face becomes opaque
        let f = face_rgba(64, 64, &decode_skin_rgba(&skin(64, [10, 20, 30, 0], [0, 0, 0, 0])).unwrap().2);
        assert_eq!(f[3], 255);
    }

    #[test]
    fn rejects_bad_pngs() {
        assert!(decode_skin_rgba(b"GIF89a").is_err());
        assert!(decode_skin_rgba(&encode_png(8, 8, &[0u8; 256])).is_err(), "wrong size");
        let mut p = skin(64, [1, 2, 3, 255], [0; 4]);
        let n = p.len();
        p[n - 20] ^= 0xff;
        assert!(decode_skin_rgba(&p).is_err(), "CRC");
        assert!(decode_skin_rgba(&p[..p.len() / 2]).is_err(), "truncated");
        assert!(validate_upload(&skin(64, [1, 2, 3, 255], [0; 4])).is_ok());
        assert!(validate_upload(&encode_png(128, 128, &vec![0u8; 128 * 128 * 4])).is_err());
    }

    #[test]
    fn skins_section_round_trip_keeps_other_content() {
        let dir = tempfile::tempdir().unwrap();
        let src = "# engine tuning\n[threads]\nio-threads = 3 # keep\n\n[skins]\nenabled = true\n\n[skins.command]\nenabled = false\n\n\
                   [[skins.providers.collection.sources]]\npath = \"a.png\"\n\n[limits]\nview-distance-cap = 16\n";
        std::fs::write(dir.path().join(MCRS_TOML), src).unwrap();
        let cfg = read_config(dir.path()).unwrap();
        assert_eq!(cfg.enabled, mc_skins::config::Enabled::On);
        assert!(!cfg.command.enabled);
        let mut j = cfg.redacted().to_json();
        j["enabled"] = serde_json::json!(false);
        j["providers"]["mineskin"]["api_key"] = serde_json::json!("secret-key-1");
        let back = write_config(dir.path(), j).unwrap();
        assert_eq!(back.enabled, mc_skins::config::Enabled::Off);
        let out = std::fs::read_to_string(dir.path().join(MCRS_TOML)).unwrap();
        assert!(out.starts_with("# engine tuning\n[threads]\nio-threads = 3 # keep\n"), "{out}");
        assert!(out.contains("[limits]\nview-distance-cap = 16\n"));
        assert_eq!(out.matches("[skins]").count(), 1);
        // posting the redacted placeholder keeps the stored secret
        let mut j = read_config(dir.path()).unwrap().redacted().to_json();
        assert_eq!(j["providers"]["mineskin"]["api_key"], "********");
        j["enabled"] = serde_json::json!("auto");
        write_config(dir.path(), j).unwrap();
        assert_eq!(read_config(dir.path()).unwrap().providers.mineskin.api_key, "secret-key-1");
        assert_eq!(read_config(dir.path()).unwrap().enabled, mc_skins::config::Enabled::Auto);
        assert!(std::fs::read_to_string(dir.path().join(MCRS_TOML)).unwrap().contains("enabled = \"auto\""));
        // invalid values come back as field errors and nothing is written
        let before = std::fs::read_to_string(dir.path().join(MCRS_TOML)).unwrap();
        let mut j = read_config(dir.path()).unwrap().redacted().to_json();
        j["request"]["timeout"] = serde_json::json!(0);
        j["command"]["permission_level"] = serde_json::json!(9);
        match write_config(dir.path(), j) {
            Err(ConfigWriteError::Invalid(e)) => {
                assert!(e.iter().any(|f| f.field.contains("timeout")), "{e:?}");
                assert!(e.iter().any(|f| f.field.contains("permission_level")), "{e:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read_to_string(dir.path().join(MCRS_TOML)).unwrap(), before);
    }

    #[test]
    fn missing_file_and_dotted_keys() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_config(dir.path()).unwrap().enabled, mc_skins::config::Enabled::Auto, "absent file = defaults (auto)");
        let j = SkinsConfig { enabled: mc_skins::config::Enabled::Off, ..Default::default() }.to_json();
        write_config(dir.path(), j).unwrap();
        assert_eq!(read_config(dir.path()).unwrap().enabled, mc_skins::config::Enabled::Off);
        let out = replace_skins_section("skins.enabled = false\n[metrics]\nenabled = true\n", "[skins]\nenabled = true\n").unwrap();
        assert_eq!(SkinsConfig::from_toml_document(&out).unwrap().enabled, mc_skins::config::Enabled::On);
        assert!(out.contains("[metrics]\nenabled = true"));
        assert!(replace_skins_section("[[[broken", "[skins]\n").is_err());
    }
}
