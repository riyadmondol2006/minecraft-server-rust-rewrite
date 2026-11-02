//! File manager confined to the instance directory (see `fsutil` for the path rules).

use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{Actor, ApiError, ApiResult, access, bad, conflict, internal, not_found};
use crate::app::App;
use crate::fsutil;
use crate::rbac::Perm;

pub const MAX_TEXT: u64 = 2 << 20;

#[derive(Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    path: String,
    recursive: Option<bool>,
    overwrite: Option<bool>,
}

fn root(inst: &crate::instance::Instance) -> PathBuf {
    inst.cfg.read().dir.clone()
}

pub async fn list(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let r = root(&inst);
    let p = fsutil::resolve(&r, &q.path)?;
    let m = std::fs::symlink_metadata(&p).map_err(|_| not_found("no such file or directory"))?;
    if !m.is_dir() {
        return Err(bad("not a directory"));
    }
    let mut entries = Vec::new();
    for e in std::fs::read_dir(&p).map_err(internal)?.flatten().take(10_000) {
        let Ok(md) = e.metadata() else { continue };
        let ft = e.file_type().map_err(internal)?;
        let kind = if ft.is_symlink() {
            "symlink"
        } else if ft.is_dir() {
            "dir"
        } else if ft.is_file() {
            "file"
        } else {
            "other"
        };
        let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
        entries.push(json!({"name": e.file_name().to_string_lossy(), "type": kind, "size": md.len(), "modified": modified}));
    }
    entries.sort_by(|a, b| (a["type"] != "dir", a["name"].as_str()).cmp(&(b["type"] != "dir", b["name"].as_str())));
    Ok(Json(
        json!({"path": fsutil::relative(&r, &p), "entries": entries, "running": inst.is_alive(), "max_upload_mb": app.cfg.max_upload_mb, "max_text_bytes": MAX_TEXT}),
    ))
}

pub async fn read(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let p = fsutil::resolve(&root(&inst), &q.path)?;
    let m = std::fs::symlink_metadata(&p).map_err(|_| not_found("no such file"))?;
    if !m.is_file() {
        return Err(bad("not a regular file"));
    }
    if m.len() > MAX_TEXT {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "file is larger than 2 MiB; download it instead"));
    }
    let mut f = fsutil::open_read_nofollow(&p).map_err(internal)?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut buf).map_err(internal)?;
    let text = String::from_utf8(buf).map_err(|_| bad("file is not UTF-8 text; download it instead"))?;
    Ok(Json(json!({"path": q.path, "content": text, "size": m.len()})))
}

pub async fn write(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<PathQuery>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let content = b["content"].as_str().ok_or_else(|| bad("content (string) is required"))?;
    if content.len() as u64 > MAX_TEXT {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "content larger than 2 MiB"));
    }
    let p = fsutil::resolve(&root(&inst), &q.path)?;
    if p == root(&inst).canonicalize().map_err(internal)? {
        return Err(bad("invalid path"));
    }
    if std::fs::symlink_metadata(&p).is_ok_and(|m| !m.is_file()) {
        return Err(bad("not a regular file"));
    }
    if !p.parent().is_some_and(|d| d.is_dir()) {
        return Err(bad("parent directory does not exist"));
    }
    fsutil::write_atomic(&p, content.as_bytes()).map_err(internal)?;
    actor.audit(&app, "file.write", Some(&id), &q.path, json!({"bytes": content.len()}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn stream_file(p: &FsPath, name: &str, mime: &str) -> ApiResult<Response> {
    let f = fsutil::open_read_nofollow(p).map_err(|_| not_found("no such file"))?;
    let len = f.metadata().map_err(internal)?.len();
    let stream = tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(f), 256 * 1024);
    let mut r = Body::from_stream(stream).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")).map_err(internal)?);
    Ok(r)
}

pub async fn download(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Response> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let p = fsutil::resolve(&root(&inst), &q.path)?;
    if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
        return Err(bad("not a regular file"));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
    actor.audit(&app, "file.download", Some(&id), &q.path, json!({}), true);
    stream_file(&p, &name, "application/octet-stream").await
}

/// Stream a request body to a file with a size cap. Removes the partial file on error.
pub async fn body_to_file(body: Body, dest: &FsPath, max: u64) -> ApiResult<u64> {
    let mut f = tokio::fs::File::from_std(fsutil::open_write_nofollow(dest, true).map_err(|e| bad(format!("cannot create file: {e}")))?);
    let mut stream = body.into_data_stream();
    let mut n: u64 = 0;
    let res: ApiResult<()> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| bad(format!("upload interrupted: {e}")))?;
            n += chunk.len() as u64;
            if n > max {
                return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("upload exceeds {} MiB", max >> 20)));
            }
            f.write_all(&chunk).await.map_err(internal)?;
        }
        f.flush().await.map_err(internal)?;
        f.sync_all().await.map_err(internal)?;
        Ok(())
    }
    .await;
    if let Err(e) = res {
        let _ = tokio::fs::remove_file(dest).await;
        return Err(e);
    }
    Ok(n)
}

pub async fn upload(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<PathQuery>,
    body: Body,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let r = root(&inst);
    let p = fsutil::resolve(&r, &q.path)?;
    if p == r.canonicalize().map_err(internal)? || !p.parent().is_some_and(|d| d.is_dir()) {
        return Err(bad("invalid target path (parent directory must exist)"));
    }
    if let Ok(m) = std::fs::symlink_metadata(&p)
        && (!m.is_file() || q.overwrite != Some(true))
    {
        return Err(conflict("file exists (set overwrite=true to replace)"));
    }
    // Short temp name: the target name may already be 255 bytes long.
    let tmp = p.with_file_name(format!(".upload-{}", crate::auth::random_token(8)));
    let n = body_to_file(body, &tmp, app.cfg.max_upload_mb << 20).await?;
    std::fs::rename(&tmp, &p).map_err(internal)?;
    actor.audit(&app, "file.upload", Some(&id), &q.path, json!({"bytes": n}), true);
    Ok(Json(json!({"ok": true, "bytes": n})))
}

pub async fn mkdir(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let p = fsutil::resolve(&root(&inst), &q.path)?;
    if p.exists() {
        return Err(conflict("already exists"));
    }
    std::fs::create_dir_all(&p).map_err(internal)?;
    actor.audit(&app, "file.mkdir", Some(&id), &q.path, json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn rename(State(app): State<Arc<App>>, actor: Actor, Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let r = root(&inst);
    let from = fsutil::resolve_entry(&r, b["from"].as_str().ok_or_else(|| bad("from is required"))?)?;
    let to = fsutil::resolve(&r, b["to"].as_str().ok_or_else(|| bad("to is required"))?)?;
    let rc = r.canonicalize().map_err(internal)?;
    if from == rc || to == rc {
        return Err(bad("cannot rename the instance root"));
    }
    if std::fs::symlink_metadata(&from).is_err() {
        return Err(not_found("source does not exist"));
    }
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(conflict("target exists"));
    }
    if to.starts_with(&from) {
        return Err(bad("cannot move a directory into itself"));
    }
    std::fs::rename(&from, &to).map_err(internal)?;
    actor.audit(&app, "file.rename", Some(&id), &format!("{} -> {}", b["from"], b["to"]), json!({}), true);
    Ok(Json(json!({"ok": true})))
}

pub async fn delete(
    State(app): State<Arc<App>>,
    actor: Actor,
    Path(id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<Value>> {
    let inst = access(&app, &actor, &id, Perm::Manage)?;
    let r = root(&inst);
    // The final component may be a symlink: it is unlinked, never followed.
    let p = fsutil::resolve_entry(&r, &q.path)?;
    if p == r.canonicalize().map_err(internal)? {
        return Err(bad("cannot delete the instance root"));
    }
    let m = std::fs::symlink_metadata(&p).map_err(|_| not_found("no such file"))?;
    if m.is_dir() {
        if q.recursive != Some(true) {
            std::fs::remove_dir(&p).map_err(|_| conflict("directory not empty (set recursive=true)"))?;
        } else {
            let p2 = p.clone();
            tokio::task::spawn_blocking(move || std::fs::remove_dir_all(p2)).await.map_err(internal)?.map_err(internal)?;
        }
    } else {
        std::fs::remove_file(&p).map_err(internal)?;
    }
    actor.audit(&app, "file.delete", Some(&id), &q.path, json!({"recursive": q.recursive}), true);
    Ok(Json(json!({"ok": true})))
}
