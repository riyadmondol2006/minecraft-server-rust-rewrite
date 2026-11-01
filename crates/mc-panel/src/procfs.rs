//! `/proc` sampling for supervised processes and the host (Linux only).

use std::path::Path;

use serde::Serialize;

pub fn clk_tck() -> f64 {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

pub fn num_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProcRaw {
    /// utime + stime in clock ticks.
    pub cpu_ticks: u64,
    pub rss_bytes: u64,
    pub vsize_bytes: u64,
    pub threads: u64,
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
}

/// Parse `/proc/<pid>/stat` + `status` + `io`.
pub fn read_proc(pid: u32) -> Option<ProcRaw> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut r = parse_stat(&stat)?;
    if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        for line in status.lines() {
            if let Some(v) = line.strip_prefix("VmRSS:") {
                r.rss_bytes = parse_kb(v).unwrap_or(r.rss_bytes);
            }
        }
    }
    if let Ok(io) = std::fs::read_to_string(format!("/proc/{pid}/io")) {
        for line in io.lines() {
            if let Some(v) = line.strip_prefix("read_bytes:") {
                r.read_bytes = v.trim().parse().ok();
            } else if let Some(v) = line.strip_prefix("write_bytes:") {
                r.write_bytes = v.trim().parse().ok();
            }
        }
    }
    Some(r)
}

fn parse_kb(v: &str) -> Option<u64> {
    v.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|k| k * 1024)
}

pub fn parse_stat(stat: &str) -> Option<ProcRaw> {
    // comm may contain spaces/parentheses: split after the last ')'.
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // f[0] = state (field 3). utime=14, stime=15, num_threads=20, vsize=23, rss=24.
    let get = |n: usize| f.get(n - 3).and_then(|s| s.parse::<u64>().ok());
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
    Some(ProcRaw {
        cpu_ticks: get(14)? + get(15)?,
        threads: get(20)?,
        vsize_bytes: get(23)?,
        rss_bytes: get(24)? * page,
        read_bytes: None,
        write_bytes: None,
    })
}

/// Bytes received/sent over all non-loopback interfaces of the process' network namespace.
pub fn read_net_dev(pid: Option<u32>) -> Option<(u64, u64)> {
    let path = match pid {
        Some(p) => format!("/proc/{p}/net/dev"),
        None => "/proc/net/dev".into(),
    };
    let s = std::fs::read_to_string(path).ok()?;
    let mut rx = 0;
    let mut tx = 0;
    for line in s.lines().skip(2) {
        let (iface, rest) = line.split_once(':')?;
        if iface.trim() == "lo" {
            continue;
        }
        let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 9 {
            rx += v[0];
            tx += v[8];
        }
    }
    Some((rx, tx))
}

/// Loopback traffic (local players and the panel's own management connection).
pub fn read_net_dev_lo() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/net/dev").ok()?;
    for line in s.lines().skip(2) {
        let (iface, rest) = line.split_once(':')?;
        if iface.trim() == "lo" {
            let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            return (v.len() >= 9).then(|| (v[0], v[8]));
        }
    }
    None
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

pub fn read_host_cpu() -> Option<CpuTimes> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?.strip_prefix("cpu ")?;
    let v: Vec<u64> = line.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest is included in user).
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some(CpuTimes { total, idle })
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MemInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
}

pub fn read_meminfo() -> MemInfo {
    let mut m = MemInfo::default();
    if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
        for line in s.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let v = parse_kb(v).unwrap_or(0);
            match k {
                "MemTotal" => m.total_bytes = v,
                "MemAvailable" => m.available_bytes = v,
                "SwapTotal" => m.swap_total_bytes = v,
                "SwapFree" => m.swap_free_bytes = v,
                _ => {}
            }
        }
    }
    m
}

pub fn loadavg() -> Option<[f64; 3]> {
    let s = std::fs::read_to_string("/proc/loadavg").ok()?;
    let v: Vec<f64> = s.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DiskInfo {
    pub path: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub available_bytes: u64,
}

pub fn disk_usage(p: &Path) -> Option<DiskInfo> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid NUL-terminated path and out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let f = st.f_frsize as u64;
    Some(DiskInfo {
        path: p.display().to_string(),
        total_bytes: st.f_blocks as u64 * f,
        free_bytes: st.f_bfree as u64 * f,
        available_bytes: st.f_bavail as u64 * f,
    })
}

pub fn uptime_secs() -> Option<f64> {
    std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()
}

/// CPU% (100 = one core) from two samples.
pub fn cpu_percent(prev_ticks: u64, cur_ticks: u64, wall_secs: f64) -> f64 {
    if wall_secs <= 0.0 {
        return 0.0;
    }
    (cur_ticks.saturating_sub(prev_ticks) as f64 / clk_tck()) / wall_secs * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_parsing_handles_weird_comm() {
        let s = "1234 (java (x) y) S 1 1234 1234 0 -1 4194304 100 0 0 0 250 50 0 0 20 0 42 0 999 123456789 2048 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0";
        let r = parse_stat(s).unwrap();
        assert_eq!(r.cpu_ticks, 300);
        assert_eq!(r.threads, 42);
        assert_eq!(r.vsize_bytes, 123456789);
        assert!(r.rss_bytes >= 2048 * 4096);
    }

    #[test]
    fn self_sampling_works() {
        let me = read_proc(std::process::id()).unwrap();
        assert!(me.threads >= 1);
        assert!(me.rss_bytes > 0);
        assert!(read_host_cpu().unwrap().total > 0);
        assert!(read_meminfo().total_bytes > 0);
        assert!(disk_usage(Path::new("/")).unwrap().total_bytes > 0);
        assert!((cpu_percent(0, clk_tck() as u64, 1.0) - 100.0).abs() < 1e-9);
    }
}
