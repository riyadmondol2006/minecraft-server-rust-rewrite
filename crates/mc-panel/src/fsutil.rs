//! Path-traversal-proof file access inside an instance directory.
//!
//! Every user-supplied relative path is normalised component by component: absolute paths, `..`,
//! NUL bytes, backslashes and over-long paths are rejected, and no existing component may be a
//! symlink (checked with `lstat` while walking from the canonical root). Files are opened with
//! `O_NOFOLLOW` so a symlink swapped in after the check is still refused.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PathError {
    #[error("invalid path")]
    Invalid,
    #[error("path escapes the instance directory")]
    Traversal,
    #[error("symbolic links are not allowed")]
    Symlink,
    #[error("path too long")]
    TooLong,
    #[error("instance directory unavailable: {0}")]
    Root(String),
}

/// Split and validate a user path (`a/b/c`, leading `/` allowed and meaning the root).
pub fn normalize(rel: &str) -> Result<Vec<String>, PathError> {
    if rel.len() > 4096 {
        return Err(PathError::TooLong);
    }
    if rel.contains('\0') || rel.contains('\\') {
        return Err(PathError::Invalid);
    }
    let mut out = Vec::new();
    for part in rel.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err(PathError::Traversal),
            p => {
                if p.len() > 255 {
                    return Err(PathError::TooLong);
                }
                out.push(p.to_string());
            }
        }
    }
    if out.len() > 64 {
        return Err(PathError::TooLong);
    }
    Ok(out)
}

/// Resolve `rel` under `root`. The result may not exist yet (for creation), but every existing
/// component is a real directory/file, not a symlink.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, PathError> {
    let root = root.canonicalize().map_err(|e| PathError::Root(e.to_string()))?;
    let parts = normalize(rel)?;
    let mut cur = root.clone();
    let mut exists = true;
    for p in parts {
        cur.push(&p);
        if exists {
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => return Err(PathError::Symlink),
                Ok(_) => {}
                Err(_) => exists = false,
            }
        }
    }
    // Defence in depth: lexical containment.
    if !cur.starts_with(&root) || cur.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(PathError::Traversal);
    }
    Ok(cur)
}

/// Like [`resolve`], but the final component may itself be a symlink (it is never followed). Used
/// to delete or rename a link without touching its target. The parent chain must be link-free.
pub fn resolve_entry(root: &Path, rel: &str) -> Result<PathBuf, PathError> {
    let parts = normalize(rel)?;
    let Some((last, parents)) = parts.split_last() else {
        return resolve(root, rel);
    };
    let parent = resolve(root, &parents.join("/"))?;
    Ok(parent.join(last))
}

/// Path relative to the root, with `/` separators.
pub fn relative(root: &Path, p: &Path) -> String {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    p.strip_prefix(&root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default()
}

pub fn open_read_nofollow(p: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p)
}

pub fn open_write_nofollow(p: &Path, create_new: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).custom_flags(libc::O_NOFOLLOW);
    if create_new {
        o.create_new(true);
    } else {
        o.create(true).truncate(true);
    }
    o.open(p)
}

/// Atomically replace a file: write a sibling temp file, fsync, rename.
pub fn write_atomic(p: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let dir = p.parent().ok_or_else(|| io::Error::other("no parent"))?;
    let name = p.file_name().ok_or_else(|| io::Error::other("no file name"))?;
    let tmp = dir.join(format!(".{}.panel-tmp-{}", name.to_string_lossy(), std::process::id()));
    {
        let mut f = open_write_nofollow(&tmp, false)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if let Ok(m) = std::fs::symlink_metadata(p)
        && m.file_type().is_symlink() {
            let _ = std::fs::remove_file(&tmp);
            return Err(io::Error::other("refusing to replace a symlink"));
        }
    std::fs::rename(&tmp, p)
}

/// Total size of a directory tree (symlinks not followed).
pub fn dir_size(p: &Path) -> u64 {
    walkdir::WalkDir::new(p)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Copy a directory tree (regular files and directories only; symlinks are skipped).
pub fn copy_dir(src: &Path, dst: &Path) -> io::Result<u64> {
    let mut total = 0;
    std::fs::create_dir_all(dst)?;
    for e in walkdir::WalkDir::new(src).follow_links(false).min_depth(1) {
        let e = e.map_err(io::Error::other)?;
        let rel = e.path().strip_prefix(src).map_err(io::Error::other)?;
        let target = dst.join(rel);
        let ft = e.file_type();
        if ft.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if ft.is_file() {
            if rel.file_name().is_some_and(|n| n == "session.lock") {
                continue;
            }
            total += std::fs::copy(e.path(), &target)?;
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversal_rejected() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir(root.join("a")).unwrap();
        assert!(resolve(root, "a/b.txt").is_ok());
        assert!(resolve(root, "/a/./b.txt").unwrap().ends_with("a/b.txt"));
        assert_eq!(resolve(root, "../etc/passwd"), Err(PathError::Traversal));
        assert_eq!(resolve(root, "a/../../x"), Err(PathError::Traversal));
        assert_eq!(resolve(root, "a\\..\\x"), Err(PathError::Invalid));
        assert_eq!(resolve(root, "a/\0"), Err(PathError::Invalid));
        assert_eq!(resolve(root, &"x/".repeat(70)), Err(PathError::TooLong));
        assert_eq!(resolve(root, "").unwrap(), root.canonicalize().unwrap());
    }

    #[test]
    fn symlinks_rejected() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), d.path().join("f")).unwrap();
        assert_eq!(resolve(d.path(), "link/secret"), Err(PathError::Symlink));
        assert_eq!(resolve(d.path(), "f"), Err(PathError::Symlink));
        // Even if resolution were bypassed, O_NOFOLLOW refuses the final symlink.
        assert!(open_read_nofollow(&d.path().join("f")).is_err());
    }

    #[test]
    fn resolve_entry_allows_final_symlink_only() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("a/link")).unwrap();
        std::os::unix::fs::symlink(outside.path(), d.path().join("link")).unwrap();
        assert!(resolve_entry(d.path(), "a/link").unwrap().ends_with("a/link"));
        assert!(resolve_entry(d.path(), "link").unwrap().ends_with("link"));
        assert_eq!(resolve_entry(d.path(), "link/x"), Err(PathError::Symlink));
        assert_eq!(resolve_entry(d.path(), "a/../link"), Err(PathError::Traversal));
        assert_eq!(resolve_entry(d.path(), "/etc/../x"), Err(PathError::Traversal));
    }

    #[test]
    fn atomic_write() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.txt");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
