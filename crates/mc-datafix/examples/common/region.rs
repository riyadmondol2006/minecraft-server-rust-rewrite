//! Minimal Anvil region reader for the differential tools (gzip/zlib/none; external `.mcc`).

use std::io::Read;
use std::path::{Path, PathBuf};

pub struct Region {
    path: PathBuf,
    data: Vec<u8>,
}

impl Region {
    pub fn open(path: &Path) -> std::io::Result<Region> {
        Ok(Region { path: path.to_owned(), data: std::fs::read(path)? })
    }
    /// (local x, local z) of every present chunk.
    pub fn chunks(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if self.data.len() < 8192 {
            return out;
        }
        for i in 0..1024 {
            let e = &self.data[i * 4..i * 4 + 4];
            let off = ((e[0] as usize) << 16) | ((e[1] as usize) << 8) | e[2] as usize;
            if off != 0 && e[3] != 0 {
                out.push((i % 32, i / 32));
            }
        }
        out
    }
    /// Raw NBT bytes of a chunk (local coordinates).
    pub fn read(&self, lx: usize, lz: usize) -> Result<Option<Vec<u8>>, String> {
        let i = lx + lz * 32;
        let e = &self.data[i * 4..i * 4 + 4];
        let off = ((e[0] as usize) << 16) | ((e[1] as usize) << 8) | e[2] as usize;
        if off == 0 {
            return Ok(None);
        }
        let start = off * 4096;
        if start + 5 > self.data.len() {
            return Err("truncated".into());
        }
        let len = u32::from_be_bytes(self.data[start..start + 4].try_into().unwrap()) as usize;
        let ty = self.data[start + 4];
        let payload: Vec<u8> = if ty & 0x80 != 0 {
            let (rx, rz) = parse_region_name(&self.path).ok_or("bad region name")?;
            let mcc = self.path.with_file_name(format!("c.{}.{}.mcc", rx * 32 + lx as i32, rz * 32 + lz as i32));
            std::fs::read(mcc).map_err(|e| e.to_string())?
        } else {
            if start + 4 + len > self.data.len() || len == 0 {
                return Err("truncated".into());
            }
            self.data[start + 5..start + 4 + len].to_vec()
        };
        let mut out = Vec::new();
        match ty & 0x7f {
            1 => {
                flate2::read::GzDecoder::new(&payload[..]).read_to_end(&mut out).map_err(|e| e.to_string())?;
            }
            2 => {
                flate2::read::ZlibDecoder::new(&payload[..]).read_to_end(&mut out).map_err(|e| e.to_string())?;
            }
            3 => out = payload,
            other => return Err(format!("compression {other} unsupported")),
        }
        Ok(Some(out))
    }
}

pub fn parse_region_name(p: &Path) -> Option<(i32, i32)> {
    let n = p.file_name()?.to_str()?;
    let mut it = n.strip_prefix("r.")?.strip_suffix(".mca")?.split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

pub fn read_nbt(bytes: &[u8]) -> Result<mc_nbt::Compound, String> {
    let (_, tag, _) = mc_nbt::read_named(bytes, mc_nbt::ReadLimits::default()).map_err(|e| e.to_string())?;
    match tag {
        mc_nbt::Tag::Compound(c) => Ok(c),
        _ => Err("root is not a compound".into()),
    }
}

/// Reads a (possibly gzip-compressed) NBT file.
pub fn read_nbt_file(p: &Path) -> Result<mc_nbt::Compound, String> {
    let raw = std::fs::read(p).map_err(|e| e.to_string())?;
    if raw.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out).map_err(|e| e.to_string())?;
        read_nbt(&out)
    } else {
        read_nbt(&raw)
    }
}

pub fn write_nbt_file(p: &Path, c: &mc_nbt::Compound) -> std::io::Result<()> {
    let mut out = Vec::new();
    mc_nbt::write_named(&mut out, "", &mc_nbt::Tag::Compound(c.clone()));
    std::fs::write(p, out)
}
