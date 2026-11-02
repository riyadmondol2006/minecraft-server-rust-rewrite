//! Fixed-interval /proc sampling of one process (CPU time, RSS, threads, disk I/O) plus host
//! CPU activity, used to attribute resource usage and to detect background load.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

pub fn clk_tck() -> f64 {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

/// Online CPUs of the host (not the affinity mask of this process).
pub fn num_cpus() -> usize {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if v > 0 { v as usize } else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ProcStat {
    /// utime + stime of the process (all threads), in clock ticks.
    pub cpu_ticks: u64,
    pub rss_kb: u64,
    /// VmHWM: peak resident set size reported by the kernel.
    pub hwm_kb: u64,
    pub threads: u64,
    /// Bytes this process caused to be fetched from / sent to the storage layer.
    pub read_bytes: u64,
    pub write_bytes: u64,
}

pub fn read_proc(pid: u32) -> Option<ProcStat> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // f[0] is field 3 (state); utime = field 14, stime = 15, num_threads = 20.
    let utime: u64 = f.get(11)?.parse().ok()?;
    let stime: u64 = f.get(12)?.parse().ok()?;
    let threads: u64 = f.get(17)?.parse().ok()?;
    let mut p = ProcStat { cpu_ticks: utime + stime, threads, ..Default::default() };
    if let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        for line in s.lines() {
            let kb = || line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            if line.starts_with("VmRSS:") {
                p.rss_kb = kb();
            } else if line.starts_with("VmHWM:") {
                p.hwm_kb = kb();
            }
        }
    }
    if let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/io")) {
        for line in s.lines() {
            let v = || line.split(':').nth(1).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            if line.starts_with("read_bytes:") {
                p.read_bytes = v();
            } else if line.starts_with("write_bytes:") {
                p.write_bytes = v();
            }
        }
    }
    Some(p)
}

/// (busy, total) jiffies over all CPUs from /proc/stat.
pub fn host_cpu() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest is included in user)
    let idle = v[3] + v[4];
    let total: u64 = v.iter().take(8).sum();
    Some((total - idle, total))
}

pub fn loadavg() -> Option<[f64; 3]> {
    let s = std::fs::read_to_string("/proc/loadavg").ok()?;
    let mut it = s.split_whitespace().filter_map(|x| x.parse().ok());
    Some([it.next()?, it.next()?, it.next()?])
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sample {
    /// Seconds since the sampler started.
    pub t: f64,
    pub proc: ProcStat,
    /// Busy CPU cores on the whole host since the previous sample.
    pub host_busy_cores: f64,
    /// CPU cores used by the sampled process since the previous sample.
    pub proc_cores: f64,
    pub load1: f64,
}

pub struct Sampler {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<Sample>>>,
    pub started: Instant,
}

impl Sampler {
    pub fn start(pid: u32, interval: Duration) -> Sampler {
        let stop = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let s2 = stop.clone();
        let handle = std::thread::Builder::new()
            .name("procmon".into())
            .spawn(move || {
                let tck = clk_tck();
                let mut out = Vec::new();
                let mut prev_host = host_cpu();
                let mut prev_proc: Option<(Instant, u64)> = None;
                loop {
                    let now = Instant::now();
                    let Some(p) = read_proc(pid) else { break };
                    let host = host_cpu();
                    let (mut host_busy, mut proc_cores) = (f64::NAN, f64::NAN);
                    if let (Some((b0, t0)), Some((b1, t1))) = (prev_host, host) {
                        let dt = t1.saturating_sub(t0) as f64;
                        if dt > 0.0 {
                            host_busy = (b1.saturating_sub(b0)) as f64 / dt * num_cpus() as f64;
                        }
                    }
                    if let Some((t, c)) = prev_proc {
                        let secs = now.duration_since(t).as_secs_f64();
                        if secs > 0.0 {
                            proc_cores = p.cpu_ticks.saturating_sub(c) as f64 / tck / secs;
                        }
                    }
                    prev_host = host;
                    prev_proc = Some((now, p.cpu_ticks));
                    out.push(Sample {
                        t: now.duration_since(started).as_secs_f64(),
                        proc: p,
                        host_busy_cores: host_busy,
                        proc_cores,
                        load1: loadavg().map(|l| l[0]).unwrap_or(f64::NAN),
                    });
                    // sleep in small steps so stop() is prompt
                    let until = now + interval;
                    while Instant::now() < until {
                        if s2.load(Ordering::Relaxed) {
                            return out;
                        }
                        std::thread::sleep(Duration::from_millis(20).min(until.saturating_duration_since(Instant::now())));
                    }
                    if s2.load(Ordering::Relaxed) {
                        return out;
                    }
                }
                out
            })
            .expect("spawn sampler thread");
        Sampler { stop, handle: Some(handle), started }
    }

    pub fn stop(mut self) -> Vec<Sample> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Resource usage of a process over a time window, from samples.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Usage {
    pub secs: f64,
    pub cpu_seconds: f64,
    /// Average CPU cores used (cpu_seconds / secs).
    pub cpu_cores_avg: f64,
    pub rss_avg_mb: f64,
    pub rss_max_mb: f64,
    /// Kernel peak RSS (VmHWM) at the end of the window (peak since process start).
    pub hwm_mb: f64,
    pub threads_max: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    /// Average busy cores on the host NOT used by this process (other agents, the bots, ...).
    pub background_cores_avg: f64,
    pub load1_max: f64,
}

/// Summarize the window `t0..=t1` (seconds since sampler start), bracketed by the last sample at
/// or before `t0` and the first at or after `t1`, so even sub-interval windows are covered (the
/// window can then be widened by up to one sampling interval on each side).
pub fn usage(samples: &[Sample], t0: f64, t1: f64) -> Option<Usage> {
    let lo = samples.iter().rposition(|s| s.t <= t0 + 1e-9).unwrap_or(0);
    let hi = samples.iter().position(|s| s.t >= t1 - 1e-9).unwrap_or(samples.len().checked_sub(1)?);
    if hi < lo {
        return None;
    }
    let w: Vec<&Sample> = samples[lo..=hi].iter().collect();
    let (first, last) = (w.first()?, w.last()?);
    let secs = last.t - first.t;
    let cpu_seconds = last.proc.cpu_ticks.saturating_sub(first.proc.cpu_ticks) as f64 / clk_tck();
    let mb = |kb: u64| kb as f64 / 1024.0;
    let n = w.len() as f64;
    let bg: Vec<f64> = w
        .iter()
        .skip(1)
        .filter(|s| s.host_busy_cores.is_finite() && s.proc_cores.is_finite())
        .map(|s| (s.host_busy_cores - s.proc_cores).max(0.0))
        .collect();
    Some(Usage {
        secs,
        cpu_seconds,
        cpu_cores_avg: if secs > 0.0 { cpu_seconds / secs } else { f64::NAN },
        rss_avg_mb: w.iter().map(|s| mb(s.proc.rss_kb)).sum::<f64>() / n,
        rss_max_mb: w.iter().map(|s| mb(s.proc.rss_kb)).fold(0.0, f64::max),
        hwm_mb: mb(last.proc.hwm_kb),
        threads_max: w.iter().map(|s| s.proc.threads).max().unwrap_or(0),
        disk_read_bytes: last.proc.read_bytes.saturating_sub(first.proc.read_bytes),
        disk_write_bytes: last.proc.write_bytes.saturating_sub(first.proc.write_bytes),
        background_cores_avg: if bg.is_empty() { f64::NAN } else { bg.iter().sum::<f64>() / bg.len() as f64 },
        load1_max: w.iter().map(|s| s.load1).fold(f64::NAN, f64::max),
    })
}

/// Write samples as CSV (raw output).
pub fn write_csv(path: &std::path::Path, samples: &[Sample]) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut s = String::from("t_s,cpu_ticks,rss_kb,hwm_kb,threads,read_bytes,write_bytes,proc_cores,host_busy_cores,load1\n");
    for x in samples {
        let _ = writeln!(
            s,
            "{:.3},{},{},{},{},{},{},{:.3},{:.3},{:.2}",
            x.t,
            x.proc.cpu_ticks,
            x.proc.rss_kb,
            x.proc.hwm_kb,
            x.proc.threads,
            x.proc.read_bytes,
            x.proc.write_bytes,
            x.proc_cores,
            x.host_busy_cores,
            x.load1
        );
    }
    std::fs::write(path, s)
}

/// Total size of regular files under `dir` (apparent size, not blocks), not following symlinks.
pub fn dir_size(dir: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                total += m.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_self() {
        let s = Sampler::start(std::process::id(), Duration::from_millis(50));
        let mut x = 0u64;
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(300) {
            x = x.wrapping_add(std::hint::black_box(1));
        }
        let v = s.stop();
        assert!(v.len() >= 3, "{v:?}");
        let u = usage(&v, 0.0, f64::MAX).unwrap();
        assert!(u.cpu_seconds > 0.05, "{u:?}");
        assert!(u.rss_max_mb > 0.0);
        assert!(u.threads_max >= 2);
        std::hint::black_box(x);
    }
}
