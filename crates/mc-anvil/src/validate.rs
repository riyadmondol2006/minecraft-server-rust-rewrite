use crate::{LevelData, RegionFile, check_version};
use std::path::Path;
#[derive(Debug, Default)]
pub struct Report {
    pub region_files: usize,
    pub chunks: usize,
    pub issues: Vec<String>,
}
impl Report {
    pub fn is_valid(&self) -> bool {
        self.issues.is_empty()
    }
}
/// Read-only validation: never creates missing files, never repairs and never upgrades world
/// versions. Region damage that vanilla tolerates (short header, invalid or overlapping header
/// entries, truncated records) is reported as issues.
pub fn validate_world(path: impl AsRef<Path>) -> Report {
    fn walk(path: &Path, report: &mut Report, depth: usize) {
        if depth > 16 {
            report.issues.push(format!("{}: directory depth exceeds limit", path.display()));
            return;
        }
        let entries = match std::fs::read_dir(path) {
            Ok(v) => v,
            Err(e) => {
                report.issues.push(format!("{}: {e}", path.display()));
                return;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(v) => v,
                Err(e) => {
                    report.issues.push(e.to_string());
                    continue;
                }
            };
            let p = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                walk(&p, report, depth + 1);
                continue;
            }
            if p.extension().and_then(|v| v.to_str()) != Some("mca") {
                continue;
            }
            report.region_files += 1;
            let Some((rx, rz)) = p.file_stem().and_then(|v| v.to_str()).and_then(|v| {
                let parts: Vec<_> = v.split('.').collect();
                if parts.len() != 3 || parts[0] != "r" {
                    None
                } else {
                    Some((parts[1].parse::<i32>().ok()?, parts[2].parse::<i32>().ok()?))
                }
            }) else {
                report.issues.push(format!("{}: invalid region name", p.display()));
                continue;
            };
            let mut r = match RegionFile::open_read_only(&p) {
                Ok(r) => r,
                Err(e) => {
                    report.issues.push(format!("{}: {e}", p.display()));
                    continue;
                }
            };
            // vanilla tolerates these (and drops invalid entries); validation reports them
            for w in r.warnings() {
                report.issues.push(format!("{}: {w}", p.display()));
            }
            for slot in r.occupied_slots() {
                let Some(x) = rx.checked_mul(32).and_then(|v| v.checked_add((slot % 32) as i32)) else {
                    report.issues.push("region coordinate overflow".into());
                    continue;
                };
                let Some(z) = rz.checked_mul(32).and_then(|v| v.checked_add((slot / 32) as i32)) else {
                    report.issues.push("region coordinate overflow".into());
                    continue;
                };
                match r.read_nbt(x, z) {
                    Ok(Some(c)) => {
                        report.chunks += 1;
                        if let Err(e) = check_version(&c) {
                            report.issues.push(format!("{} ({x},{z}): {e}", p.display()));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => report.issues.push(format!("{} ({x},{z}): {e}", p.display())),
                }
            }
        }
    }
    let path = path.as_ref();
    let mut report = Report::default();
    if let Err(e) = LevelData::read(path) {
        report.issues.push(format!("level.dat: {e}"));
    }
    walk(path, &mut report, 0);
    report
}
