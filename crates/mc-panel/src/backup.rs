//! Backups: consistent tar.zst snapshots (save-off → save-all flush → archive → save-on),
//! retention, verification and restore (stop → restore → start).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::app::App;
use crate::db::now;
use crate::instance::{self, Instance};

#[derive(Clone, Debug, Serialize)]
pub struct Backup {
    pub id: i64,
    pub instance_id: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub scope: String,
    pub kind: String,
    pub note: String,
    pub created_at: i64,
    pub verified: bool,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Backup> {
    Ok(Backup {
        id: r.get("id")?,
        instance_id: r.get("instance_id")?,
        file: r.get("file")?,
        size: r.get::<_, i64>("size")? as u64,
        sha256: r.get("sha256")?,
        scope: r.get("scope")?,
        kind: r.get("kind")?,
        note: r.get("note")?,
        created_at: r.get("created_at")?,
        verified: r.get::<_, i64>("verified")? != 0,
    })
}

pub fn list(app: &App, instance_id: &str) -> Vec<Backup> {
    app.db
        .with(|c| {
            let mut st = c.prepare("SELECT * FROM backups WHERE instance_id=?1 ORDER BY created_at DESC, id DESC")?;
            let v = st.query_map([instance_id], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(v)
        })
        .unwrap_or_default()
}

pub fn get(app: &App, instance_id: &str, id: i64) -> Option<Backup> {
    app.db
        .with(|c| c.query_row("SELECT * FROM backups WHERE instance_id=?1 AND id=?2", params![instance_id, id], row).optional())
        .ok()
        .flatten()
}

pub fn path_of(app: &App, b: &Backup) -> PathBuf {
    app.backups_dir(&b.instance_id).join(&b.file)
}

fn active_world(dir: &Path) -> String {
    std::fs::read(dir.join("server.properties"))
        .ok()
        .and_then(|b| instance::decode_properties(&b).lines().find_map(|l| l.strip_prefix("level-name=").map(|v| v.trim().to_string())))
        .filter(|w| crate::props_schema::validate_level_name(w).is_ok())
        .unwrap_or_else(|| "world".into())
}

fn full_exclude(rel: &Path) -> bool {
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    first.starts_with(".panel-") || ["logs", "libraries", "versions", "cache", "crash-reports"].contains(&first.as_str())
}

/// Create a backup. Caller must hold `inst.op`.
pub async fn create(app: &Arc<App>, inst: &Arc<Instance>, kind: &str, note: &str, scope_override: Option<&str>) -> Result<Backup, String> {
    let cfg = inst.cfg.read().clone();
    let scope = scope_override.unwrap_or(&cfg.backup.scope).to_string();
    if scope != "world" && scope != "full" {
        return Err("scope must be world or full".into());
    }
    let world = active_world(&cfg.dir);
    if scope == "world" && !cfg.dir.join(&world).is_dir() {
        return Err(format!("world folder '{world}' does not exist yet"));
    }
    let running = inst.status() == instance::Status::Running;
    // vanilla console messages: commands.save.disabled / commands.save.success / commands.save.enabled
    if running {
        inst.command_and_wait("save-off", &["Automatic saving is now disabled", "Saving is already turned off"], Duration::from_secs(30))
            .await
            .map_err(|e| format!("save-off failed: {e}"))?;
        if let Err(e) = inst.command_and_wait("save-all flush", &["Saved the game"], Duration::from_secs(300)).await {
            let _ = inst.send_stdin("save-on").await;
            return Err(format!("save-all flush failed: {e}"));
        }
    }
    let dir = app.backups_dir(&cfg.id);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    // Two backups within one second must not share a file (retention of one would delete both).
    let taken = |f: &str| dir.join(f).exists() || dir.join(f).with_extension("partial").exists();
    let mut file = format!("{}-{stamp}-{scope}.tar.zst", cfg.id);
    for n in 2.. {
        if !taken(&file) {
            break;
        }
        file = format!("{}-{stamp}-{n}-{scope}.tar.zst", cfg.id);
    }
    let out = dir.join(&file);
    let root = cfg.dir.clone();
    let level = cfg.backup.compression_level;
    let world2 = world.clone();
    let scope2 = scope.clone();
    let out2 = out.clone();
    let res = tokio::task::spawn_blocking(move || -> std::io::Result<(u64, String)> {
        std::fs::create_dir_all(out2.parent().unwrap_or(Path::new(".")))?;
        let files = if scope2 == "world" {
            crate::archive::collect_files(&root, &[PathBuf::from(&world2)], &|_| false)?
        } else {
            crate::archive::collect_files(&root, &[PathBuf::new()], &full_exclude)?
        };
        let tmp = out2.with_extension("partial");
        let r = crate::archive::write_tar_zst(&root, &files, &tmp, level)?;
        std::fs::rename(&tmp, &out2)?;
        Ok(r)
    })
    .await
    .map_err(|e| e.to_string());
    if running {
        let _ = inst
            .command_and_wait("save-on", &["Automatic saving is now enabled", "Saving is already turned on"], Duration::from_secs(30))
            .await;
    }
    let (size, sha) = res?.map_err(|e| format!("archive failed: {e}"))?;
    // Verify by reading the archive back.
    let out3 = out.clone();
    let verified = tokio::task::spawn_blocking(move || crate::archive::verify_tar_zst(&out3).is_ok()).await.unwrap_or(false);
    let created = now();
    let id = app
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO backups(instance_id,file,size,sha256,scope,kind,note,created_at,verified) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![cfg.id, file, size as i64, sha, scope, kind, note, created, verified as i64],
            )?;
            Ok(c.last_insert_rowid())
        })
        .map_err(|e| e.to_string())?;
    apply_retention(app, &cfg.id);
    let b = get(app, &cfg.id, id).ok_or("backup vanished")?;
    app.emit(Some(&cfg.id), "backup", serde_json::to_value(&b).unwrap_or_default());
    Ok(b)
}

pub fn apply_retention(app: &App, instance_id: &str) {
    let Some(inst) = app.instance(instance_id) else { return };
    let policy = inst.cfg.read().backup.clone();
    let all = list(app, instance_id);
    let t = now();
    for (i, b) in all.iter().enumerate() {
        let too_many = policy.keep_last > 0 && i >= policy.keep_last as usize;
        let too_old = policy.max_age_days > 0 && t - b.created_at > policy.max_age_days as i64 * 86400;
        // Never delete the newest backup through retention.
        if i > 0 && (too_many || too_old) {
            let _ = delete(app, b);
        }
    }
}

pub fn delete(app: &App, b: &Backup) -> Result<(), String> {
    let p = path_of(app, b);
    if p.exists() {
        std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    }
    app.db.with(|c| c.execute("DELETE FROM backups WHERE id=?1", [b.id])).map_err(|e| e.to_string())?;
    Ok(())
}

/// Verify a backup file: checksum matches and archive is readable.
pub async fn verify(app: &Arc<App>, b: &Backup) -> Result<serde_json::Value, String> {
    let p = path_of(app, b);
    let expected = b.sha256.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(usize, u64), String> {
        let sha = crate::archive::sha256_file(&p).map_err(|e| e.to_string())?;
        if sha != expected {
            return Err(format!("checksum mismatch: expected {expected}, got {sha}"));
        }
        crate::archive::verify_tar_zst(&p).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    let ok = res.is_ok();
    let _ = app.db.with(|c| c.execute("UPDATE backups SET verified=?2 WHERE id=?1", params![b.id, ok as i64]));
    let (entries, bytes) = res?;
    Ok(serde_json::json!({"ok": true, "entries": entries, "uncompressed_bytes": bytes}))
}

/// Restore: verify → stop (if running) → extract to staging → swap → validate → start (if it was
/// running). The replaced data is kept under `.panel-pre-restore/`. Caller must hold `inst.op`.
pub async fn restore(app: &Arc<App>, inst: &Arc<Instance>, b: &Backup) -> Result<String, String> {
    verify(app, b).await.map_err(|e| format!("backup failed verification, not restoring: {e}"))?;
    let was_running = inst.is_alive();
    if was_running {
        instance::stop(app, inst).await?;
    }
    let cfg = inst.cfg.read().clone();
    let src = path_of(app, b);
    let scope = b.scope.clone();
    let world = active_world(&cfg.dir);
    let dir = cfg.dir.clone();
    let kind = if cfg.kind == instance::Kind::Rust { crate::world::ServerKind::Mcrs } else { crate::world::ServerKind::Java };
    let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let staging = dir.join(format!(".panel-restore-{stamp}"));
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        let cleanup = |e: String| {
            let _ = std::fs::remove_dir_all(&staging);
            e
        };
        crate::archive::extract(&src, &staging, crate::archive::Limits::default()).map_err(|e| cleanup(e.to_string()))?;
        let keep = dir.join(".panel-pre-restore").join(&stamp);
        std::fs::create_dir_all(&keep).map_err(|e| cleanup(e.to_string()))?;
        let top: Vec<_> = std::fs::read_dir(&staging).map_err(|e| cleanup(e.to_string()))?.flatten().collect();
        if scope == "world" && !top.iter().any(|e| e.file_name().to_string_lossy() == world) {
            // A world backup of a different level-name: restore it under its own name.
            if top.len() != 1 {
                return Err(cleanup("world backup has an unexpected layout".into()));
            }
        }
        let mut restored = Vec::new();
        for e in top {
            let name = e.file_name();
            let target = dir.join(&name);
            if target.exists() {
                std::fs::rename(&target, keep.join(&name)).map_err(|e| cleanup(e.to_string()))?;
            }
            std::fs::rename(e.path(), &target).map_err(|e| cleanup(e.to_string()))?;
            restored.push(name.to_string_lossy().into_owned());
        }
        let _ = std::fs::remove_dir_all(&staging);
        // Validate the restored world(s).
        for r in &restored {
            let p = dir.join(r);
            if p.join("level.dat").is_file() {
                let v = crate::world::validate_world(&p, kind, false);
                if !v.ok {
                    return Err(format!("restored world '{r}' failed validation: {}", v.errors.join("; ")));
                }
            }
        }
        Ok(format!("restored {} (previous data kept in .panel-pre-restore/{stamp})", restored.join(", ")))
    })
    .await
    .map_err(|e| e.to_string())??;
    if was_running {
        instance::start(app, inst).await.map_err(|e| format!("{res}; but restart failed: {e}"))?;
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes() {
        assert!(full_exclude(Path::new("logs/latest.log")));
        assert!(full_exclude(Path::new(".panel-restore-1/x")));
        assert!(!full_exclude(Path::new("world/level.dat")));
        assert!(!full_exclude(Path::new("server.properties")));
    }
}
