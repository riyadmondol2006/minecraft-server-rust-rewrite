//! Hardware / software description recorded with every run.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn cmd(program: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(program).args(args).output().ok()?;
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    Some(s.trim().to_owned())
}

fn lscpu_field(lscpu: &str, key: &str) -> Option<String> {
    lscpu.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_owned())
    })
}

pub fn mem_total_gib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: f64 = s.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0 / 1024.0)
}

pub fn mem_available_gib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: f64 = s.lines().find(|l| l.starts_with("MemAvailable:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0 / 1024.0)
}

pub fn swap_used_gib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let get = |k: &str| -> Option<f64> { s.lines().find(|l| l.starts_with(k))?.split_whitespace().nth(1)?.parse().ok() };
    Some((get("SwapTotal:")? - get("SwapFree:")?) / 1024.0 / 1024.0)
}

/// Git commit of the checkout and whether the working tree has uncommitted changes.
pub fn git(repo: &Path) -> Value {
    let rev = cmd("git", &["-C", &repo.to_string_lossy(), "rev-parse", "HEAD"]);
    let dirty = cmd("git", &["-C", &repo.to_string_lossy(), "status", "--porcelain"]).map(|s| s.lines().count());
    json!({ "commit": rev, "uncommitted_paths": dirty })
}

pub fn collect(repo: &Path, data_dir: &Path, java: &str) -> Value {
    let lscpu = cmd("lscpu", &[]).unwrap_or_default();
    let disk = cmd("df", &["-hT", &data_dir.to_string_lossy()]);
    let lsblk = cmd("lsblk", &["-d", "-o", "NAME,ROTA,SIZE,MODEL"]);
    json!({
        "cpu": lscpu_field(&lscpu, "Model name"),
        "cpus_online": crate::procmon::num_cpus(),
        "threads_per_core": lscpu_field(&lscpu, "Thread(s) per core"),
        "cores_per_socket": lscpu_field(&lscpu, "Core(s) per socket"),
        "cpu_max_mhz": lscpu_field(&lscpu, "CPU max MHz"),
        "ram_gib": mem_total_gib().map(|g| (g * 10.0).round() / 10.0),
        "kernel": cmd("uname", &["-srvm"]),
        "os": std::fs::read_to_string("/etc/os-release").ok().and_then(|s| s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| l[12..].trim_matches('"').to_owned())),
        "disk_df": disk,
        "block_devices": lsblk,
        "java_version": cmd(java, &["-version"]).map(|s| s.lines().next().unwrap_or("").to_owned()),
        "java_runtime": cmd(java, &["-version"]),
        "rustc": cmd("rustc", &["-V"]),
        "git": git(repo),
    })
}

/// Machine load snapshot (taken before and after every workload).
pub fn load_snapshot() -> Value {
    json!({
        "time": chrono::Local::now().to_rfc3339(),
        "loadavg": crate::procmon::loadavg(),
        "mem_available_gib": mem_available_gib().map(|g| (g * 100.0).round() / 100.0),
        "swap_used_gib": swap_used_gib().map(|g| (g * 100.0).round() / 100.0),
    })
}

/// Average busy cores of the whole host over `secs` (used before a run starts).
pub fn host_busy_over(secs: f64) -> Option<f64> {
    let a = crate::procmon::host_cpu()?;
    std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    let b = crate::procmon::host_cpu()?;
    let dt = b.1.saturating_sub(a.1) as f64;
    (dt > 0.0).then(|| b.0.saturating_sub(a.0) as f64 / dt * crate::procmon::num_cpus() as f64)
}
