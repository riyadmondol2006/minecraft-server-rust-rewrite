//! Host and process facts for the startup summary and crash reports (Linux `/proc`; other
//! systems report "unknown").

use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    /// `Linux (x86_64) version 6.8.0` — vanilla SystemReport "Operating System" shape
    pub os: String,
    /// `/etc/os-release` PRETTY_NAME
    pub distro: Option<String>,
    pub cpu_model: Option<String>,
    pub logical_cpus: usize,
    pub mem_total: Option<u64>,
    pub mem_available: Option<u64>,
    pub process_rss: Option<u64>,
    pub process_peak_rss: Option<u64>,
    pub process_threads: Option<u64>,
}

fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

/// `MemTotal:  32768 kB` → bytes
fn kb_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let rest = l.strip_prefix(key)?.strip_prefix(':')?;
        let n: u64 = rest.split_whitespace().next()?.parse().ok()?;
        Some(n * 1024)
    })
}

impl SystemInfo {
    pub fn collect() -> SystemInfo {
        let kernel = read("/proc/sys/kernel/osrelease").map(|s| s.trim().to_owned()).unwrap_or_else(|| "unknown".into());
        let os_name = match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "Mac OS X",
            "windows" => "Windows",
            o => o,
        };
        let distro = read("/etc/os-release").and_then(|s| {
            s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_owned()))
        });
        let cpu_model = read("/proc/cpuinfo").and_then(|s| {
            s.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim() == "model name" || k.trim() == "Model").then(|| v.trim().to_owned())
            })
        });
        let meminfo = read("/proc/meminfo").unwrap_or_default();
        let status = read("/proc/self/status").unwrap_or_default();
        SystemInfo {
            os: format!("{os_name} ({}) version {kernel}", std::env::consts::ARCH),
            distro,
            cpu_model,
            logical_cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
            mem_total: kb_field(&meminfo, "MemTotal"),
            mem_available: kb_field(&meminfo, "MemAvailable"),
            process_rss: kb_field(&status, "VmRSS"),
            process_peak_rss: kb_field(&status, "VmHWM"),
            process_threads: status.lines().find_map(|l| l.strip_prefix("Threads:")?.trim().parse().ok()),
        }
    }
}

/// Free / total bytes of the file system holding `p`.
pub fn disk_space(p: &Path) -> Option<(u64, u64)> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: valid NUL-terminated path and a zeroed out-struct
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        let bs = s.f_frsize as u64;
        Some((s.f_bavail as u64 * bs, s.f_blocks as u64 * bs))
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = p;
        None
    }
}

pub fn mib(b: u64) -> String {
    format!("{} MiB", b / (1024 * 1024))
}

pub fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc() {
        assert_eq!(kb_field("MemTotal:       16384 kB\nMemFree: 1 kB\n", "MemTotal"), Some(16384 * 1024));
        assert_eq!(kb_field("MemTotalX: 5 kB", "MemTotal"), None);
        let s = SystemInfo::collect();
        assert!(s.os.contains(std::env::consts::ARCH));
        assert!(s.logical_cpus >= 1);
        if cfg!(target_os = "linux") {
            assert!(s.mem_total.unwrap() > 0 && s.process_rss.unwrap() > 0);
            assert!(disk_space(Path::new(".")).unwrap().1 > 0);
        }
    }
}
