//! Periodic sampling (process `/proc`, host, game metrics) and a downsampled time-series store.
//!
//! Tiers: 0 = raw samples (kept 6 h), 1 = 1-minute means (kept 8 days), 2 = 15-minute means
//! (kept 400 days). `*_max` fields aggregate with max instead of mean.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::params;
use serde_json::{Map, Value, json};

use crate::app::App;
use crate::db::{Db, now};
use crate::instance::{Instance, Kind, Status};
use crate::procfs;

pub const HOST_ID: &str = "_host";
const TIERS: [(i64, i64); 3] = [(0, 6 * 3600), (60, 8 * 86400), (900, 400 * 86400)];

pub fn store(db: &Db, instance: &str, tier: i64, ts: i64, data: &Value) {
    let _ = db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO metrics(instance_id, tier, ts, data) VALUES(?1,?2,?3,?4)",
            params![instance, tier, ts, data.to_string()],
        )
    });
}

fn rows(db: &Db, instance: &str, tier: i64, from: i64, to: i64) -> Vec<(i64, Map<String, Value>)> {
    db.with(|c| {
        let mut st = c.prepare("SELECT ts, data FROM metrics WHERE instance_id=?1 AND tier=?2 AND ts>=?3 AND ts<?4 ORDER BY ts")?;
        let v = st
            .query_map(params![instance, tier, from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .filter_map(|(ts, s)| match serde_json::from_str::<Value>(&s) {
                Ok(Value::Object(m)) => Some((ts, m)),
                _ => None,
            })
            .collect();
        Ok(v)
    })
    .unwrap_or_default()
}

/// Mean of numeric fields (max for `*_max`), ignoring nulls.
pub fn aggregate(items: &[Map<String, Value>]) -> Map<String, Value> {
    let mut acc: HashMap<String, (f64, u32)> = HashMap::new();
    for m in items {
        for (k, v) in m {
            if let Some(x) = v.as_f64() {
                let e = acc.entry(k.clone()).or_insert((if k.ends_with("_max") { f64::MIN } else { 0.0 }, 0));
                if k.ends_with("_max") {
                    e.0 = e.0.max(x);
                } else {
                    e.0 += x;
                }
                e.1 += 1;
            }
        }
    }
    acc.into_iter()
        .map(|(k, (s, n))| {
            let v = if k.ends_with("_max") { s } else { s / n as f64 };
            (k, json!((v * 1000.0).round() / 1000.0))
        })
        .collect()
}

/// Roll tier N-1 into tier N for completed buckets after `since`. Returns the last bucket end.
fn rollup(db: &Db, instance: &str, tier: usize, since: i64, upto: i64) -> i64 {
    let width = TIERS[tier].0;
    let src = (tier - 1) as i64;
    let mut start = since - since.rem_euclid(width);
    let end_limit = upto - upto.rem_euclid(width);
    while start < end_limit {
        let r = rows(db, instance, src, start, start + width);
        if !r.is_empty() {
            let items: Vec<_> = r.into_iter().map(|x| x.1).collect();
            store(db, instance, tier as i64, start, &Value::Object(aggregate(&items)));
        }
        start += width;
    }
    end_limit
}

pub fn prune(db: &Db) {
    let t = now();
    for (tier, (_, keep)) in TIERS.iter().enumerate() {
        let _ = db.with(|c| c.execute("DELETE FROM metrics WHERE tier=?1 AND ts < ?2", params![tier as i64, t - keep]));
    }
}

/// Columnar series for charts. Picks the tier from the span unless given.
pub fn query(db: &Db, instance: &str, from: i64, to: i64, tier: Option<i64>, max_points: usize) -> Value {
    let span = (to - from).max(1);
    let tier = tier
        .unwrap_or(if span <= TIERS[0].1 {
            0
        } else if span <= TIERS[1].1 {
            1
        } else {
            2
        })
        .clamp(0, 2);
    let mut r = rows(db, instance, tier, from, to);
    // Bucket further on the server if needed.
    if r.len() > max_points && max_points > 0 {
        let bucket = (span as f64 / max_points as f64).ceil() as i64;
        let mut out = Vec::new();
        let mut cur: Vec<Map<String, Value>> = Vec::new();
        let mut cur_start = None;
        for (ts, m) in r {
            let b = ts - (ts - from).rem_euclid(bucket);
            if cur_start.is_some_and(|s| s != b) {
                out.push((cur_start.unwrap_or(b), aggregate(&cur)));
                cur.clear();
            }
            cur_start = Some(b);
            cur.push(m);
        }
        if let Some(s) = cur_start {
            out.push((s, aggregate(&cur)));
        }
        r = out;
    }
    // Break lines where sampling stopped (panel or server down) instead of interpolating.
    let res = TIERS[tier as usize].0.max(5);
    let gap = (res * 4).max(((to - from) / max_points.max(1) as i64) * 4);
    let mut with_gaps = Vec::with_capacity(r.len());
    for (i, row) in r.into_iter().enumerate() {
        if i > 0 {
            let prev: i64 = with_gaps.last().map(|x: &(i64, Map<String, Value>)| x.0).unwrap_or(row.0);
            if row.0 - prev > gap {
                with_gaps.push((prev + 1, Map::new()));
            }
        }
        with_gaps.push(row);
    }
    let r = with_gaps;
    let mut keys: Vec<String> = r.iter().flat_map(|(_, m)| m.keys().cloned()).collect();
    keys.sort();
    keys.dedup();
    let ts: Vec<i64> = r.iter().map(|x| x.0).collect();
    let mut series = Map::new();
    for k in keys {
        let col: Vec<Value> = r.iter().map(|(_, m)| m.get(&k).cloned().unwrap_or(Value::Null)).collect();
        series.insert(k, Value::Array(col));
    }
    json!({"tier": tier, "resolution_secs": res, "ts": ts, "series": series})
}

#[derive(Default)]
struct Prev {
    at: Option<Instant>,
    cpu_ticks: u64,
    read: Option<u64>,
    write: Option<u64>,
    pid: Option<u32>,
}

struct HostPrev {
    at: Instant,
    cpu: procfs::CpuTimes,
    net: Option<(u64, u64)>,
}

/// The sampling loop. Runs forever.
pub async fn run_sampler(app: Arc<App>) {
    let interval = Duration::from_secs(app.cfg.metrics_interval_secs.clamp(2, 60));
    run_sampler_every(app, interval).await
}

/// The sampling loop with an explicit interval (tests use a short one).
pub async fn run_sampler_every(app: Arc<App>, interval: Duration) {
    let mut prev: HashMap<String, Prev> = HashMap::new();
    let mut host_prev: Option<HostPrev> = None;
    let mut disk_cache: HashMap<String, (Instant, u64)> = HashMap::new();
    let mut rolled: HashMap<(String, usize), i64> = HashMap::new();
    let mut last_prune = Instant::now();
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let ts = now();

        // Host
        let cpu = procfs::read_host_cpu();
        let net = procfs::read_net_dev(None);
        let mem = procfs::read_meminfo();
        let disk = procfs::disk_usage(&app.data_dir);
        let mut host = json!({
            "mem_total_bytes": mem.total_bytes,
            "mem_used_bytes": mem.total_bytes.saturating_sub(mem.available_bytes),
            "load1": procfs::loadavg().map(|l| l[0]),
            "disk_free_bytes": disk.as_ref().map(|d| d.available_bytes),
            "disk_total_bytes": disk.as_ref().map(|d| d.total_bytes),
        });
        if let (Some(p), Some(c)) = (&host_prev, cpu) {
            let dt = c.total.saturating_sub(p.cpu.total);
            let di = c.idle.saturating_sub(p.cpu.idle);
            if dt > 0 {
                host["cpu_pct"] = json!(((dt - di.min(dt)) as f64 / dt as f64 * 1000.0).round() / 10.0);
            }
            let secs = p.at.elapsed().as_secs_f64();
            if let (Some((rx0, tx0)), Some((rx, tx))) = (p.net, net) {
                host["net_rx_bps"] = json!((rx.saturating_sub(rx0) as f64 / secs).round());
                host["net_tx_bps"] = json!((tx.saturating_sub(tx0) as f64 / secs).round());
            }
        }
        if let Some(c) = cpu {
            host_prev = Some(HostPrev { at: Instant::now(), cpu: c, net });
        }
        store(&app.db, HOST_ID, 0, ts, &host);
        *app.host.lock() = host.clone();
        app.emit(None, "host", host);

        // Instances
        let instances: Vec<Arc<Instance>> = app.instances.read().values().cloned().collect();
        for inst in instances {
            let id = inst.id();
            let sample = sample_instance(&app, &inst, prev.entry(id.clone()).or_default(), &mut disk_cache).await;
            *inst.last_sample.lock() = sample.clone();
            if inst.is_alive() {
                store(&app.db, &id, 0, ts, &sample);
                app.emit(Some(&id), "metrics", sample.clone());
                crate::alerts::evaluate(&app, &inst, &sample).await;
            } else if sample["disk_free_bytes"].is_u64() {
                crate::alerts::evaluate(&app, &inst, &json!({"disk_free_bytes": sample["disk_free_bytes"]})).await;
            }
        }

        // Roll-ups
        let ids: Vec<String> = std::iter::once(HOST_ID.to_string()).chain(app.instances.read().keys().cloned()).collect();
        for id in ids {
            #[allow(clippy::needless_range_loop)]
            for tier in 1..=2 {
                let key = (id.clone(), tier);
                let since = *rolled.entry(key.clone()).or_insert_with(|| {
                    let last: Option<i64> = app
                        .db
                        .with(|c| {
                            c.query_row("SELECT MAX(ts) FROM metrics WHERE instance_id=?1 AND tier=?2", params![id, tier as i64], |r| {
                                r.get(0)
                            })
                        })
                        .ok()
                        .flatten();
                    last.map(|l| l + TIERS[tier].0).unwrap_or(ts - TIERS[tier].0 * 2)
                });
                let done = rollup(&app.db, &id, tier, since, ts);
                rolled.insert(key, done.max(since));
            }
        }
        if last_prune.elapsed() > Duration::from_secs(3600) {
            prune(&app.db);
            last_prune = Instant::now();
        }
    }
}

async fn sample_instance(app: &Arc<App>, inst: &Arc<Instance>, prev: &mut Prev, disk_cache: &mut HashMap<String, (Instant, u64)>) -> Value {
    let (id, dir, kind) = {
        let c = inst.cfg.read();
        (c.id.clone(), c.dir.clone(), c.kind)
    };
    let (pid, status, extensions) = {
        let rt = inst.rt.lock();
        (rt.pid, rt.status, rt.extensions)
    };
    let mut s = json!({});
    // Disk usage of the instance directory (refreshed every 60 s off the async runtime).
    let stale = disk_cache.get(&id).is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(60));
    if stale {
        let d = dir.clone();
        if let Ok(bytes) = tokio::task::spawn_blocking(move || crate::fsutil::dir_size(&d)).await {
            disk_cache.insert(id.clone(), (Instant::now(), bytes));
        }
    }
    if let Some((_, b)) = disk_cache.get(&id) {
        s["disk_bytes"] = json!(b);
    }
    if let Some(d) = procfs::disk_usage(&dir) {
        s["disk_free_bytes"] = json!(d.available_bytes);
    }
    if let Some(pid) = pid {
        // When wrapped in systemd-run the pid is still the server (scope mode execs in place).
        if let Some(r) = procfs::read_proc(pid) {
            s["rss_bytes"] = json!(r.rss_bytes);
            s["threads"] = json!(r.threads);
            if prev.pid == Some(pid)
                && let Some(at) = prev.at
            {
                let secs = at.elapsed().as_secs_f64();
                s["cpu_pct"] = json!((procfs::cpu_percent(prev.cpu_ticks, r.cpu_ticks, secs) * 10.0).round() / 10.0);
                if let (Some(a), Some(b)) = (prev.read, r.read_bytes) {
                    s["io_read_bps"] = json!((b.saturating_sub(a) as f64 / secs).round());
                }
                if let (Some(a), Some(b)) = (prev.write, r.write_bytes) {
                    s["io_write_bps"] = json!((b.saturating_sub(a) as f64 / secs).round());
                }
            }
            *prev = Prev { at: Some(Instant::now()), cpu_ticks: r.cpu_ticks, read: r.read_bytes, write: r.write_bytes, pid: Some(pid) };
        }
    } else {
        *prev = Prev::default();
    }
    if status != Status::Running {
        return s;
    }
    let Some(client) = inst.rpc_client() else { return s };
    if kind == Kind::Rust
        && extensions != Some(false)
        && let Ok(m) = client.call("mcrs:metrics", Value::Null).await
    {
        let mut g = inst.game.lock();
        g.source = "mcrs:metrics".into();
        g.at = crate::db::now_ms();
        g.tps = m["tps"].as_f64();
        g.mspt_avg = m["mspt"]["avg"].as_f64();
        g.mspt_p50 = m["mspt"]["p50"].as_f64();
        g.mspt_p95 = m["mspt"]["p95"].as_f64();
        g.mspt_p99 = m["mspt"]["p99"].as_f64();
        g.mspt_max = m["mspt"]["max"].as_f64();
        g.players = m["players"].as_u64();
        g.loaded_chunks = Some(m["loaded_chunks"].clone()).filter(|v| !v.is_null());
        g.entities = m["entities"].as_u64();
        g.chunk_gen = Some(m["chunk_gen"].clone()).filter(|v| !v.is_null());
        g.net = Some(m["net"].clone()).filter(|v| !v.is_null());
        g.uptime_s = m["uptime_s"].as_f64();
        g.memory_rss_bytes = m["memory_rss_bytes"].as_u64();
        inst.rt.lock().extensions = Some(true);
    }
    if (kind == Kind::Java || inst.game.lock().players.is_none())
        && let Ok(p) = client.call("minecraft:players", Value::Null).await
    {
        inst.game.lock().players = p.as_array().map(|a| a.len() as u64);
    }
    let g = inst.game.lock().clone();
    // Only report game metrics that are fresh (probe answered within 3 intervals).
    let fresh = crate::db::now_ms() - g.at < (app.cfg.metrics_interval_secs.max(5) as i64 * 1000 * 6).max(60_000);
    if fresh {
        s["tps"] = json!(g.tps);
        s["mspt_avg"] = json!(g.mspt_avg);
        s["mspt_p95"] = json!(g.mspt_p95);
        s["mspt_p99"] = json!(g.mspt_p99);
        if g.mspt_max.is_some() {
            s["mspt_max"] = json!(g.mspt_max);
        }
    }
    s["players"] = json!(g.players);
    if let Some(Value::Object(dims)) = &g.loaded_chunks {
        s["chunks"] = json!(dims.values().filter_map(Value::as_u64).sum::<u64>());
    }
    if g.entities.is_some() {
        s["entities"] = json!(g.entities);
    }
    if let Some(cg) = &g.chunk_gen {
        s["chunk_gen_per_sec"] = cg["per_second"].clone();
    }
    if let Some(n) = &g.net {
        s["net_in_bps"] = n["bytes_in_per_sec"].clone();
        s["net_out_bps"] = n["bytes_out_per_sec"].clone();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollup_and_query() {
        let db = Db::open_in_memory().unwrap();
        let base = 1_700_000_000 - 1_700_000_000 % 900;
        for i in 0..180 {
            store(&db, "a", 0, base + i * 5, &json!({"cpu_pct": i as f64, "mspt_max": (i % 7) as f64, "tps": null}));
        }
        let end = rollup(&db, "a", 1, base, base + 900);
        assert_eq!(end, base + 900);
        let q = query(&db, "a", base, base + 900, Some(1), 1000);
        assert_eq!(q["ts"].as_array().unwrap().len(), 15);
        // First minute = samples 0..11 → mean 5.5, max of i%7 = 6
        assert_eq!(q["series"]["cpu_pct"][0], json!(5.5));
        assert_eq!(q["series"]["mspt_max"][0], json!(6.0));
        assert!(q["series"].get("tps").is_none());
        let q0 = query(&db, "a", base, base + 900, None, 30);
        assert!(q0["ts"].as_array().unwrap().len() <= 31);
        // A sampling gap becomes an explicit null row.
        store(&db, "b", 0, base, &json!({"cpu_pct": 1.0}));
        store(&db, "b", 0, base + 5, &json!({"cpu_pct": 2.0}));
        store(&db, "b", 0, base + 600, &json!({"cpu_pct": 3.0}));
        let g = query(&db, "b", base, base + 700, Some(0), 1000);
        assert_eq!(g["series"]["cpu_pct"], json!([1.0, 2.0, null, 3.0]));
    }
}
