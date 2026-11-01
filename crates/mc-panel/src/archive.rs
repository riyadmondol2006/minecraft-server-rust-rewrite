//! Safe archive handling: zip / tar.gz / tar.zst extraction with zip-slip, symlink and
//! decompression-bomb protection; streamed zip export; tar.zst creation for backups.

use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum total uncompressed bytes.
    pub max_total: u64,
    /// Maximum number of entries.
    pub max_entries: usize,
    /// Maximum size of one file.
    pub max_file: u64,
    /// Maximum compression ratio for a single zip entry larger than 1 MiB.
    pub max_ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_total: 32 << 30, max_entries: 500_000, max_file: 8 << 30, max_ratio: 200 }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("unsafe path in archive: {0}")]
    UnsafePath(String),
    #[error("archive contains a link or special file: {0}")]
    Special(String),
    #[error("archive exceeds limits: {0}")]
    TooLarge(String),
    #[error("unsupported archive format (expected .zip, .tar.gz or .tar.zst)")]
    Format,
    #[error("archive is encrypted")]
    Encrypted,
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("zip: {0}")]
    Zip(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    TarGz,
    TarZst,
    Tar,
}

/// Detect by magic bytes (never trust the file name alone).
pub fn detect(path: &Path) -> Result<Format, ArchiveError> {
    let mut f = File::open(path)?;
    let mut head = [0u8; 512];
    let n = read_full(&mut f, &mut head)?;
    let h = &head[..n];
    if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
        Ok(Format::Zip)
    } else if h.starts_with(&[0x1f, 0x8b]) {
        Ok(Format::TarGz)
    } else if h.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Ok(Format::TarZst)
    } else if n >= 262 && &h[257..262] == b"ustar" {
        Ok(Format::Tar)
    } else {
        Err(ArchiveError::Format)
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Validate an entry path: relative, only normal components, bounded.
pub fn safe_rel_path(name: &str) -> Result<PathBuf, ArchiveError> {
    if name.contains('\0') || name.contains('\\') || name.len() > 4096 {
        return Err(ArchiveError::UnsafePath(name.into()));
    }
    let p = Path::new(name);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return Err(ArchiveError::UnsafePath(name.into())),
        }
    }
    if out.components().count() > 64 {
        return Err(ArchiveError::UnsafePath(name.into()));
    }
    Ok(out)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ExtractReport {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
}

struct Budget {
    limits: Limits,
    report: ExtractReport,
}

impl Budget {
    fn entry(&mut self) -> Result<(), ArchiveError> {
        if self.report.files + self.report.dirs >= self.limits.max_entries {
            return Err(ArchiveError::TooLarge(format!("more than {} entries", self.limits.max_entries)));
        }
        Ok(())
    }
}

/// Copy with byte accounting; aborts as soon as a limit is exceeded (actual bytes, not headers).
fn copy_limited(r: &mut impl Read, w: &mut impl Write, b: &mut Budget) -> Result<u64, ArchiveError> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut n_file = 0u64;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        n_file += n as u64;
        b.report.bytes += n as u64;
        if n_file > b.limits.max_file {
            return Err(ArchiveError::TooLarge(format!("a file exceeds {} bytes", b.limits.max_file)));
        }
        if b.report.bytes > b.limits.max_total {
            return Err(ArchiveError::TooLarge(format!("more than {} bytes uncompressed", b.limits.max_total)));
        }
        w.write_all(&buf[..n])?;
    }
    Ok(n_file)
}

fn create_file(dest: &Path, rel: &Path) -> Result<File, ArchiveError> {
    let target = dest.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
        // An earlier entry can't have planted a symlink (we never create them), but check anyway.
        ensure_no_symlink(dest, parent)?;
    }
    Ok(crate::fsutil::open_write_nofollow(&target, false)?)
}

fn ensure_no_symlink(root: &Path, p: &Path) -> Result<(), ArchiveError> {
    let mut cur = root.to_path_buf();
    if let Ok(rel) = p.strip_prefix(root) {
        for c in rel.components() {
            cur.push(c);
            if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(ArchiveError::Special(cur.display().to_string()));
            }
        }
    }
    Ok(())
}

/// Extract any supported archive into `dest` (which must exist and should be empty).
pub fn extract(src: &Path, dest: &Path, limits: Limits) -> Result<ExtractReport, ArchiveError> {
    match detect(src)? {
        Format::Zip => extract_zip(src, dest, limits),
        Format::TarGz => extract_tar(flate2::read::MultiGzDecoder::new(BufReader::new(File::open(src)?)), dest, limits),
        Format::TarZst => extract_tar(zstd::stream::read::Decoder::new(File::open(src)?)?, dest, limits),
        Format::Tar => extract_tar(BufReader::new(File::open(src)?), dest, limits),
    }
}

pub fn extract_zip(src: &Path, dest: &Path, limits: Limits) -> Result<ExtractReport, ArchiveError> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(src)?)).map_err(|e| ArchiveError::Zip(e.to_string()))?;
    if zip.len() > limits.max_entries {
        return Err(ArchiveError::TooLarge(format!("{} entries", zip.len())));
    }
    let mut b = Budget { limits, report: ExtractReport::default() };
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| ArchiveError::Zip(e.to_string()))?;
        b.entry()?;
        let name = String::from_utf8_lossy(f.name_raw()).into_owned();
        if f.encrypted() {
            return Err(ArchiveError::Encrypted);
        }
        let rel = safe_rel_path(&name)?;
        if f.enclosed_name().is_none() {
            return Err(ArchiveError::UnsafePath(name));
        }
        let mode = f.unix_mode().unwrap_or(0);
        let ftype = mode & 0o170000;
        if f.is_symlink() || (ftype != 0 && ftype != 0o100000 && ftype != 0o040000) {
            return Err(ArchiveError::Special(name));
        }
        if f.is_dir() {
            std::fs::create_dir_all(dest.join(&rel))?;
            b.report.dirs += 1;
            continue;
        }
        if f.size() > limits.max_file {
            return Err(ArchiveError::TooLarge(format!("{name} is {} bytes", f.size())));
        }
        if f.size() > (1 << 20) && f.compressed_size() > 0 && f.size() / f.compressed_size() > limits.max_ratio {
            return Err(ArchiveError::TooLarge(format!("{name} has a suspicious compression ratio")));
        }
        if rel.as_os_str().is_empty() {
            continue;
        }
        let mut out = create_file(dest, &rel)?;
        let written = copy_limited(&mut f, &mut out, &mut b)?;
        if written != f.size() {
            return Err(ArchiveError::Zip(format!("{name}: size mismatch")));
        }
        b.report.files += 1;
    }
    Ok(b.report)
}

pub fn extract_tar(r: impl Read, dest: &Path, limits: Limits) -> Result<ExtractReport, ArchiveError> {
    let mut ar = tar::Archive::new(r);
    let mut b = Budget { limits, report: ExtractReport::default() };
    for e in ar.entries()? {
        let mut e = e?;
        let name = String::from_utf8_lossy(&e.path_bytes()).into_owned();
        let et = e.header().entry_type();
        match et {
            tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName => continue,
            tar::EntryType::Directory => {
                b.entry()?;
                let rel = safe_rel_path(&name)?;
                std::fs::create_dir_all(dest.join(&rel))?;
                ensure_no_symlink(dest, &dest.join(&rel))?;
                b.report.dirs += 1;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                b.entry()?;
                let rel = safe_rel_path(&name)?;
                if rel.as_os_str().is_empty() {
                    continue;
                }
                let mut out = create_file(dest, &rel)?;
                copy_limited(&mut e, &mut out, &mut b)?;
                b.report.files += 1;
            }
            _ => return Err(ArchiveError::Special(name)),
        }
    }
    Ok(b.report)
}

/// Files to include in an archive (regular files only; symlinks skipped), relative to `root`.
pub fn collect_files(root: &Path, include: &[PathBuf], exclude: &dyn Fn(&Path) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for inc in include {
        let base = root.join(inc);
        if !base.exists() {
            continue;
        }
        for e in walkdir::WalkDir::new(&base).follow_links(false).sort_by_file_name() {
            let e = e.map_err(io::Error::other)?;
            let rel = e.path().strip_prefix(root).map_err(io::Error::other)?.to_path_buf();
            if exclude(&rel) {
                continue;
            }
            if e.file_type().is_file() || (e.file_type().is_dir() && e.depth() > 0) {
                out.push(rel);
            }
        }
    }
    Ok(out)
}

/// Write a zip of `files` (relative to root) to `w` without seeking (streamable).
pub fn write_zip_stream<W: Write>(root: &Path, files: &[PathBuf], prefix: &str, w: W) -> io::Result<()> {
    let mut z = zip::ZipWriter::new_stream(w);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    for rel in files {
        let p = root.join(rel);
        let name = format!("{prefix}{}", rel.to_string_lossy());
        let m = std::fs::symlink_metadata(&p)?;
        if m.is_dir() {
            z.add_directory(format!("{name}/"), opts).map_err(io::Error::other)?;
        } else if m.is_file() {
            // Region files change while a server is running; read what is there.
            let Ok(mut f) = crate::fsutil::open_read_nofollow(&p) else { continue };
            z.start_file(name, opts).map_err(io::Error::other)?;
            io::copy(&mut f, &mut z)?;
        }
    }
    z.finish().map_err(io::Error::other)?;
    Ok(())
}

/// A `Write` that hashes and counts bytes.
pub struct HashingWriter<W: Write> {
    pub inner: W,
    pub hasher: Sha256,
    pub count: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.count += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Create a tar.zst of `files` (relative to `root`). Returns (size, sha256).
pub fn write_tar_zst(root: &Path, files: &[PathBuf], out: &Path, level: i32) -> io::Result<(u64, String)> {
    let f = File::create(out)?;
    let hw = HashingWriter { inner: io::BufWriter::new(f), hasher: Sha256::new(), count: 0 };
    let enc = zstd::stream::write::Encoder::new(hw, level)?;
    let mut tb = tar::Builder::new(enc);
    tb.follow_symlinks(false);
    for rel in files {
        let p = root.join(rel);
        let m = std::fs::symlink_metadata(&p)?;
        if m.is_dir() {
            tb.append_dir(rel, &p)?;
        } else if m.is_file() {
            if rel.file_name().is_some_and(|n| n == "session.lock") {
                continue;
            }
            let mut f = crate::fsutil::open_read_nofollow(&p)?;
            // Use the size we will actually read (files may still be growing).
            let mut data = Vec::new();
            if m.len() <= 256 << 20 {
                f.read_to_end(&mut data)?;
                let mut h = tar::Header::new_gnu();
                h.set_metadata(&m);
                h.set_size(data.len() as u64);
                tb.append_data(&mut h, rel, &data[..])?;
            } else {
                tb.append_file(rel, &mut f)?;
            }
        }
    }
    let enc = tb.into_inner()?;
    let mut hw = enc.finish()?;
    hw.flush()?;
    hw.inner.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok((hw.count, hex::encode(hw.hasher.finalize())))
}

pub fn sha256_file(p: &Path) -> io::Result<String> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    io::copy(&mut f, &mut h)?;
    Ok(hex::encode(h.finalize()))
}

/// Read every entry of a tar.zst (verifies the zstd frame checksums and tar structure).
pub fn verify_tar_zst(p: &Path) -> Result<(usize, u64), ArchiveError> {
    let mut ar = tar::Archive::new(zstd::stream::read::Decoder::new(File::open(p)?)?);
    let mut n = 0;
    let mut bytes = 0;
    for e in ar.entries()? {
        let mut e = e?;
        bytes += io::copy(&mut e, &mut io::sink())?;
        n += 1;
    }
    Ok((n, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn zip_with(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data, mode) in entries {
            let mut o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            if let Some(m) = mode {
                o = o.unix_permissions(*m);
            }
            if mode.is_some_and(|m| m & 0o170000 == 0o120000) {
                z.add_symlink(*name, std::str::from_utf8(data).unwrap(), o).unwrap();
            } else {
                z.start_file(*name, o).unwrap();
                z.write_all(data).unwrap();
            }
        }
        z.finish().unwrap().into_inner()
    }

    fn extract_bytes(bytes: &[u8], limits: Limits) -> Result<ExtractReport, ArchiveError> {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("a.bin");
        std::fs::write(&src, bytes).unwrap();
        let dest = d.path().join("out");
        std::fs::create_dir(&dest).unwrap();
        extract(&src, &dest, limits)
    }

    #[test]
    fn zip_ok() {
        let z = zip_with(&[("world/level.dat", b"x", None), ("world/region/r.0.0.mca", b"yy", None)]);
        let r = extract_bytes(&z, Limits::default()).unwrap();
        assert_eq!(r.files, 2);
        assert_eq!(r.bytes, 3);
    }

    #[test]
    fn zip_slip_rejected() {
        for bad in ["../evil", "/abs/evil", "a/../../evil"] {
            let z = zip_with(&[(bad, b"x", None)]);
            assert!(matches!(extract_bytes(&z, Limits::default()), Err(ArchiveError::UnsafePath(_))), "{bad}");
        }
    }

    #[test]
    fn zip_symlink_rejected() {
        let z = zip_with(&[("link", b"/etc/passwd", Some(0o120777))]);
        assert!(matches!(extract_bytes(&z, Limits::default()), Err(ArchiveError::Special(_))));
    }

    #[test]
    fn zip_bomb_rejected() {
        let big = vec![0u8; 8 << 20];
        let z = zip_with(&[("zeros", &big, None)]);
        assert!(matches!(extract_bytes(&z, Limits::default()), Err(ArchiveError::TooLarge(_))));
        let small = Limits { max_total: 10, ..Limits::default() };
        let z = zip_with(&[("a", b"0123456789abc", None)]);
        assert!(matches!(extract_bytes(&z, small), Err(ArchiveError::TooLarge(_))));
        let few = Limits { max_entries: 1, ..Limits::default() };
        let z = zip_with(&[("a", b"1", None), ("b", b"2", None)]);
        assert!(matches!(extract_bytes(&z, few), Err(ArchiveError::TooLarge(_))));
    }

    fn tar_gz(build: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        build(&mut b);
        let raw = b.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&raw).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn tar_checks() {
        let ok = tar_gz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_size(3);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "w/level.dat", &b"abc"[..]).unwrap();
        });
        assert_eq!(extract_bytes(&ok, Limits::default()).unwrap().files, 1);

        let link = tar_gz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            b.append_link(&mut h, "w/evil", "/etc").unwrap();
        });
        assert!(matches!(extract_bytes(&link, Limits::default()), Err(ArchiveError::Special(_))));

        let hard = tar_gz(|b| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Link);
            h.set_size(0);
            b.append_link(&mut h, "w/hard", "/etc/passwd").unwrap();
        });
        assert!(matches!(extract_bytes(&hard, Limits::default()), Err(ArchiveError::Special(_))));

        // Raw header with a ../ path (tar::Builder refuses to write one, so forge it).
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..9].copy_from_slice(b"../escape");
        h.set_size(1);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        let mut raw = h.as_bytes().to_vec();
        raw.extend_from_slice(b"x");
        raw.resize(1024, 0);
        raw.extend_from_slice(&[0u8; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&raw).unwrap();
        assert!(matches!(extract_bytes(&gz.finish().unwrap(), Limits::default()), Err(ArchiveError::UnsafePath(_))));
    }

    #[test]
    fn tar_zst_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("inst");
        std::fs::create_dir_all(root.join("world/region")).unwrap();
        std::fs::write(root.join("world/level.dat"), b"lvl").unwrap();
        std::fs::write(root.join("world/region/r.0.0.mca"), vec![7u8; 10000]).unwrap();
        std::fs::write(root.join("world/session.lock"), b"lock").unwrap();
        let files = collect_files(&root, &[PathBuf::from("world")], &|_| false).unwrap();
        let out = d.path().join("b.tar.zst");
        let (size, sha) = write_tar_zst(&root, &files, &out, 3).unwrap();
        assert_eq!(size, std::fs::metadata(&out).unwrap().len());
        assert_eq!(sha, sha256_file(&out).unwrap());
        assert!(verify_tar_zst(&out).is_ok());
        let dest = d.path().join("restore");
        std::fs::create_dir(&dest).unwrap();
        extract(&out, &dest, Limits::default()).unwrap();
        assert_eq!(std::fs::read(dest.join("world/level.dat")).unwrap(), b"lvl");
        assert!(!dest.join("world/session.lock").exists());

        let mut zipped = Vec::new();
        write_zip_stream(&root, &files, "", &mut zipped).unwrap();
        let mut za = zip::ZipArchive::new(Cursor::new(zipped)).unwrap();
        let mut s = String::new();
        za.by_name("world/level.dat").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "lvl");
    }
}
