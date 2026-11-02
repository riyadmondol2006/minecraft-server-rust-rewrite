//! Automation that only fires on failures or over time: crash-loop give-up, player-leave /
//! failed-job / failed-backup alerts, scheduled backups with retention, the scheduler's misfire
//! policy (fake clock) and, with a real mcrs, the process usage shown during pre-generation.
//! Ports 25970 (game) / 25971 (management) for the mcrs test.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use mc_panel::app::App;
use mc_panel::instance::{Instance, Status};
use serde_json::{Value, json};

fn inst(p: &Panel, id: &str) -> Arc<Instance> {
    p.app.instance(id).expect("instance")
}

async fn alerts_of(c: &mut Client, id: &str, kind: &str) -> Vec<Value> {
    let (s, v) = c.get(&format!("/alerts?instance={id}")).await;
    assert_eq!(s, 200, "{v}");
    v.as_array().unwrap().iter().filter(|a| a["kind"] == kind).cloned().collect()
}

async fn create_job(c: &mut Client, id: &str, body: Value) -> i64 {
    let (s, v) = c.post(&format!("/instances/{id}/jobs"), body).await;
    assert_eq!(s, 200, "{v}");
    v["id"].as_i64().unwrap()
}

async fn job(c: &mut Client, id: &str, jid: i64) -> Value {
    let (_, v) = c.get(&format!("/instances/{id}/jobs")).await;
    v.as_array().unwrap().iter().find(|j| j["id"] == jid).cloned().unwrap()
}

/// A world folder with one file, so `world`-scope backups have something to archive.
fn make_world(dir: &Path) {
    std::fs::create_dir_all(dir.join("world")).unwrap();
    std::fs::write(dir.join("world/level.dat"), b"not really nbt").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_loop_gives_up_and_alerts() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    java_instance(&p, &mut c, "cl").await;
    // The "java" binary is a script that crashes right away.
    let script = p.dir.path().join("crash.sh");
    std::fs::write(&script, "#!/bin/sh\necho 'Exception in server tick loop'\nexit 3\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let i = inst(&p, "cl");
    {
        let mut cfg = i.cfg.write();
        cfg.java_path = script.display().to_string();
        cfg.manage_rpc = false;
        cfg.auto_restart = true;
        cfg.restart_backoff_initial_secs = 1;
        cfg.restart_backoff_max_secs = 1;
        cfg.max_consecutive_restarts = 2;
    }
    {
        let _g = i.op.lock().await;
        mc_panel::instance::start(&p.app, &i).await.unwrap();
    }
    // crash 1 → restart, crash 2 → restart, crash 3 → give up
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !(i.status() == Status::Crashed && i.rt.lock().consecutive_crashes == 3) {
        assert!(std::time::Instant::now() < deadline, "no give-up: {}", i.summary());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // no further restart once given up
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(i.status(), Status::Crashed);
    assert_eq!(i.rt.lock().consecutive_crashes, 3);
    assert!(i.rt.lock().next_restart_at.is_none());
    let crashes = alerts_of(&mut c, "cl", "crash").await;
    assert_eq!(crashes.len(), 3, "{crashes:?}");
    // newest first
    let last = crashes[0]["message"].as_str().unwrap();
    assert!(last.contains("gave up after repeated crashes"), "{last}");
    assert!(crashes[1]["message"].as_str().unwrap().contains("Restarting in 1s"), "{crashes:?}");
    assert_eq!(crashes[0]["severity"], "critical");
}

#[tokio::test]
async fn player_leave_alert() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    java_instance(&p, &mut c, "pl").await;
    let i = inst(&p, "pl");
    i.cfg.write().alerts.on_player_leave = true;
    // what the RPC client hands over for vanilla/mcrs `players/left` (positional param unwrapped)
    let left = |name: &str| mc_panel::rpc::Notification {
        method: "minecraft:notification/players/left".into(),
        params: json!({"id": "00000000-0000-0000-0000-000000000001", "name": name}),
    };
    mc_panel::notifications::handle(&p.app, &i, left("Bob")).await;
    let a = alerts_of(&mut c, "pl", "player_leave").await;
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(a[0]["message"].as_str().unwrap().starts_with("Bob left"), "{a:?}");
    // switched off → no alert
    i.cfg.write().alerts.on_player_leave = false;
    mc_panel::notifications::handle(&p.app, &i, left("Eve")).await;
    assert_eq!(alerts_of(&mut c, "pl", "player_leave").await.len(), 1);
}

#[tokio::test]
async fn failed_job_and_failed_backup_alert() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    java_instance(&p, &mut c, "fj").await;
    // a console command while the server is stopped fails
    let jid =
        create_job(&mut c, "fj", json!({"name": "say", "kind": "command", "cron": "0 4 * * *", "params": {"command": "say hi"}})).await;
    let (s, _) = c.post(&format!("/instances/fj/jobs/{jid}/run"), json!({})).await;
    assert_eq!(s, 202);
    let a = wait_for(&mut c, "/alerts?instance=fj", 10, |v| v.as_array().unwrap().iter().any(|a| a["kind"] == "job_failed")).await;
    println!("{a}");
    assert_eq!(job(&mut c, "fj", jid).await["last_status"], "error");

    // a backup into a directory the panel cannot write fails
    make_world(&p.dir.path().join("instances/fj"));
    let bdir = p.app.backups_dir("fj");
    std::fs::create_dir_all(&bdir).unwrap();
    std::fs::set_permissions(&bdir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let bj = create_job(&mut c, "fj", json!({"name": "nightly", "kind": "backup", "cron": "0 4 * * *"})).await;
    let (s, _) = c.post(&format!("/instances/fj/jobs/{bj}/run"), json!({})).await;
    assert_eq!(s, 202);
    let v = wait_for(&mut c, "/alerts?instance=fj", 10, |v| v.as_array().unwrap().iter().any(|a| a["kind"] == "backup_failed")).await;
    let msg = v.as_array().unwrap().iter().find(|a| a["kind"] == "backup_failed").unwrap()["message"].as_str().unwrap().to_string();
    assert!(msg.contains("nightly") && msg.contains("archive failed"), "{msg}");
    assert_eq!(job(&mut c, "fj", bj).await["last_status"], "error");
    std::fs::set_permissions(&bdir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Drive the scheduler with a fake clock and wait for the jobs it starts.
async fn tick(app: &Arc<App>, t: i64) -> usize {
    let started = mc_panel::scheduler::tick_jobs(app, t);
    let n = started.len();
    for h in started {
        h.await.unwrap();
    }
    n
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    v.sort();
    v
}

#[tokio::test]
async fn scheduled_backups_with_retention_and_missed_runs() {
    let p = start_panel().await;
    let mut c = owner(&p).await;
    java_instance(&p, &mut c, "sb").await;
    make_world(&p.dir.path().join("instances/sb"));
    inst(&p, "sb").cfg.write().backup.keep_last = 2;
    let jid = create_job(&mut c, "sb", json!({"name": "every 5 min", "kind": "backup", "cron": "*/5 * * * *"})).await;

    // creation records the epoch; t0 = the first occurrence after it
    let t0 = (mc_panel::db::now() / 300 + 1) * 300;
    assert_eq!(tick(&p.app, t0 - 1).await, 0, "not due before the first occurrence");
    for k in 0..4 {
        assert_eq!(tick(&p.app, t0 + 300 * k + 2).await, 1, "occurrence {k}");
        assert_eq!(job(&mut c, "sb", jid).await["last_status"], "ok");
    }
    // 4 scheduled backups, retention keeps the 2 newest (rows and files)
    let (_, list) = c.get("/instances/sb/backups").await;
    let list = list["backups"].as_array().unwrap().clone();
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(list.iter().all(|b| b["kind"] == "scheduled"), "{list:?}");
    let ids: Vec<i64> = list.iter().map(|b| b["id"].as_i64().unwrap()).collect();
    assert!(ids[0] > ids[1] && ids[1] >= 3, "newest kept: {ids:?}");
    let files = files_in(&p.app.backups_dir("sb"));
    assert_eq!(files.len(), 2, "{files:?}");
    for b in &list {
        assert!(files.iter().any(|f| f.file_name().unwrap() == b["file"].as_str().unwrap()), "{b} not on disk");
    }

    // panel "down" for two hours, back 200 s after an occurrence: skipped, nothing runs
    let late = t0 + 7200 + 200;
    assert_eq!(tick(&p.app, late).await, 0);
    let j = job(&mut c, "sb", jid).await;
    assert_eq!(j["last_status"], "skipped", "{j}");
    assert!(j["last_message"].as_str().unwrap().starts_with("missed run skipped"), "{j}");
    let (_, audit) = c.get("/audit?action=job.missed").await;
    assert_eq!(audit.as_array().unwrap().len(), 1, "{audit}");
    assert_eq!(c.get("/instances/sb/backups").await.1["backups"].as_array().unwrap().len(), 2);
    // ...and the schedule continues normally afterwards
    assert_eq!(tick(&p.app, t0 + 7500 + 1).await, 1);
    // run-now is unaffected by the misfire policy
    let (s, _) = c.post(&format!("/instances/sb/jobs/{jid}/run"), json!({})).await;
    assert_eq!(s, 202);
    wait_for(&mut c, "/audit?action=job.run", 10, |v| v.as_array().unwrap().iter().filter(|e| e["action"] == "job.run").count() == 6).await;
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs an mcrs binary (MCRS_BIN) and server.jar at the repository root"]
async fn pregen_shows_process_usage_while_running() {
    let bin = PathBuf::from(std::env::var("MCRS_BIN").expect("MCRS_BIN"));
    let jar = root().join("server.jar").canonicalize().expect("server.jar");
    let p = start_panel().await;
    // the sampler main.rs runs; 2 s so CPU (a delta of two samples) is ready quickly
    tokio::spawn(mc_panel::metrics::run_sampler_every(p.app.clone(), Duration::from_secs(2)));
    let mut c = owner(&p).await;
    let (s, v) = c
        .post(
            "/instances",
            json!({"name": "pregen", "id": "pg", "kind": "rust", "binary": bin, "vanilla_jar": jar, "accept_eula": true,
            "server_port": 25970, "rpc_port": 25971, "online_mode": false}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) =
        c.req("PUT", "/instances/pg/properties", Some(json!({"changes": {"view-distance": "3", "simulation-distance": "3"}}))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c.post("/instances/pg/start", json!({})).await;
    assert!(s.is_success(), "{v}");
    wait_for(&mut c, "/instances/pg", 120, |v| v["status"] == "running" && v["rpc"] == "connected").await;
    let (s, v) = c.post("/instances/pg/pregen", json!({"dimension": "minecraft:overworld", "radius_chunks": 40})).await;
    assert_eq!(s, 200, "{v}");
    let v = wait_for(&mut c, "/instances/pg/pregen", 120, |v| {
        let u = &v["process"];
        v["tasks"][0]["state"] == "running"
            && u["cpu_pct"].as_f64().is_some_and(|c| c > 0.0)
            && u["rss_bytes"].as_u64().is_some_and(|r| r > 0)
            && u["chunk_gen_per_sec"].as_f64().is_some_and(|r| r > 0.0)
    })
    .await;
    println!("pregen process usage: {}", v["process"]);
    let (s, v) = c.post("/instances/pg/stop", json!({})).await;
    assert!(s.is_success(), "{v}");
    wait_for(&mut c, "/instances/pg", 60, |v| v["status"] == "stopped").await;
}
