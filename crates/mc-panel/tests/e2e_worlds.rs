//! End-to-end test of the Worlds / Data packs / Pre-generation / Backups features against a REAL
//! `mcrs` started by the panel (feature audit B, docs/features/B-worlds.md).
//!
//! Run: `MCRS_BIN=<mcrs> cargo test -p mc-panel --test e2e_worlds -- --ignored --nocapture`
//! Needs `./server.jar` (vanilla data for mcrs). Optional: `MCRS_UPGRADE_WORLDS` (default
//! `run/datafix/worlds`) with `26.2/world` (made by the official 26.2 server) and
//! `1.21.11/world` (pre-26.1 layout). Ports 25955 (game) / 25956 (management).

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::bot::Bot;
use common::*;
use serde_json::{Value, json};
use sha2::Digest;

const GAME: u16 = 25955;
const MGMT: u16 = 25956;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn mcrs_bin() -> PathBuf {
    if let Ok(p) = std::env::var("MCRS_BIN") {
        return PathBuf::from(p);
    }
    let target = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| root().join("target"));
    target.join("debug/mcrs").canonicalize().expect("mcrs binary (cargo build -p mc-server, or set MCRS_BIN)")
}

/// sha256 of every file under `dir` (relative path → hex), `session.lock` excluded.
fn tree_hashes(dir: &Path) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for e in walkdir::WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        if e.file_type().is_file() && e.file_name() != "session.lock" {
            let rel = e.path().strip_prefix(dir).unwrap().display().to_string();
            m.insert(rel, hex::encode(sha2::Sha256::digest(std::fs::read(e.path()).unwrap())));
        }
    }
    m
}

fn zip_dir(dir: &Path, prefix: &str) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for e in walkdir::WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        if e.file_type().is_file() && e.file_name() != "session.lock" {
            let rel = e.path().strip_prefix(dir).unwrap().display().to_string();
            z.start_file(format!("{prefix}{rel}"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&std::fs::read(e.path()).unwrap()).unwrap();
        }
    }
    z.finish().unwrap().into_inner()
}

fn pack_zip() -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    z.start_file("pack.mcmeta", o).unwrap();
    z.write_all(br#"{"pack":{"description":"panel e2e","min_format":121,"max_format":121}}"#).unwrap();
    z.start_file("data/featb/function/hello.mcfunction", o).unwrap();
    z.write_all(b"say featb-pack-loaded\n").unwrap();
    z.finish().unwrap().into_inner()
}

async fn max_seq(c: &mut Client) -> u64 {
    let (_, v) = c.get("/instances/w/console?limit=5000").await;
    let lines = if v.is_array() { v.clone() } else { v["lines"].clone() };
    lines.as_array().map(|a| a.iter().filter_map(|l| l["seq"].as_u64()).max().unwrap_or(0)).unwrap_or(0)
}

/// Send a console command and wait for a line containing one of `needles`.
async fn cmd(c: &mut Client, command: &str, needles: &[&str], secs: u64) -> String {
    let after = max_seq(c).await;
    let (s, v) = c.post("/instances/w/command", json!({"command": command})).await;
    assert_eq!(s, 200, "{v}");
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let (_, v) = c.get(&format!("/instances/w/console?after={after}&limit=5000")).await;
        let lines = if v.is_array() { v.clone() } else { v["lines"].clone() };
        for l in lines.as_array().cloned().unwrap_or_default() {
            let t = l["text"].as_str().unwrap_or("");
            if l["stream"] != "cmd" && needles.iter().any(|n| t.contains(n)) {
                return t.to_string();
            }
        }
        assert!(std::time::Instant::now() < deadline, "no reply to `{command}` containing {needles:?}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

async fn start(c: &mut Client) {
    let (s, v) = c.post("/instances/w/start", json!({})).await;
    assert_eq!(s, 200, "{v}");
    wait_for(c, "/instances/w", 300, |v| v["status"] == "running" && v["rpc"] == "connected").await;
}

async fn stop(c: &mut Client) {
    let (s, v) = c.post("/instances/w/stop", json!({})).await;
    assert_eq!(s, 200, "{v}");
    println!("stop: {}", v["result"]);
    wait_for(c, "/instances/w", 120, |v| v["status"] == "stopped").await;
}

async fn worlds(c: &mut Client) -> Value {
    let (s, v) = c.get("/instances/w/worlds").await;
    assert_eq!(s, 200, "{v}");
    v
}

fn world_of<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["worlds"].as_array().unwrap().iter().find(|w| w["name"] == name).unwrap_or_else(|| panic!("no world {name} in {v}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs an mcrs binary and server.jar at the repository root"]
async fn worlds_packs_pregen_backups_on_mcrs() {
    let jar = root().join("server.jar").canonicalize().expect("server.jar");
    let p = start_panel().await;
    let mut c = owner(&p).await;
    let (s, v) = c
        .post(
            "/instances",
            json!({"name": "E2E worlds", "id": "w", "kind": "rust", "binary": mcrs_bin(), "vanilla_jar": jar, "accept_eula": true,
            "server_port": GAME, "rpc_port": MGMT, "online_mode": false}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c.req("PATCH", "/instances/w", Some(json!({"engine_args": ["--threads", "4"]}))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = c
        .req(
            "PUT",
            "/instances/w/properties",
            Some(json!({"changes": {"white-list": "false", "view-distance": "3", "simulation-distance": "3", "spawn-protection": "0"}})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let dir = p.dir.path().join("instances/w");

    // ---- seeds: the preview and the created world use mc_anvil::parse_seed -------------------
    for (text, want) in [("Hello World", mc_anvil::parse_seed("Hello World").unwrap()), ("\u{0661}\u{0662}\u{0663}", 123), ("-42", -42)] {
        let (s, v) = c.get(&format!("/meta/seed?text={}", url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>())).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["seed"], want.to_string(), "{text}: {v}");
    }
    assert_eq!(mc_anvil::parse_seed("Hello World"), Some(-862545276));
    let (_, v) = c.get("/meta/seed?text=").await;
    assert_eq!(v["kind"], "random");

    // presets: every built-in preset is created with the right generator
    for (name, lt) in [
        ("p_flat", "flat"),
        ("p_large", "large_biomes"),
        ("p_amp", "amplified"),
        ("p_single", "single_biome_surface"),
        ("p_debug", "debug"),
        ("p_normal", "normal"),
    ] {
        let (s, v) = c.post("/instances/w/worlds", json!({"name": name, "seed": "7", "level_type": lt})).await;
        assert_eq!(s, 200, "{name}: {v}");
        let ws = mc_anvil::WorldSettings::load(&dir.join(name)).unwrap();
        assert_eq!(ws.world_gen.options.seed, 7);
        assert_eq!(ws.world_gen.dimensions.is_flat(), lt == "flat", "{name}");
        assert_eq!(ws.world_gen.dimensions.is_debug(), lt == "debug", "{name}");
    }
    // invalid flat settings are refused, nothing is left behind
    let (s, v) = c
        .post(
            "/instances/w/worlds",
            json!({"name": "badflat", "level_type": "flat", "generator_settings": {"layers": [{"block": "minecraft:nope", "height": 1}]}}),
        )
        .await;
    assert_eq!(s, 400, "{v}");
    assert!(!dir.join("badflat").exists());
    // bonus chest + fixed spawn is contradictory in vanilla; border is unsupported by mcrs
    let (s, _) = c.post("/instances/w/worlds", json!({"name": "x1", "bonus_chest": true, "spawn": {"x": 0, "y": 70, "z": 0}})).await;
    assert_eq!(s, 400);
    let (s, v) = c.post("/instances/w/worlds", json!({"name": "x2", "border": {"size": 1000}})).await;
    assert_eq!(s, 501, "{v}");
    // Arabic-Indic digits: numeric seed 123
    let (s, v) = c.post("/instances/w/worlds", json!({"name": "arabic", "seed": "\u{0661}\u{0662}\u{0663}"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["seed_value"], "123");
    assert_eq!(v["seed_kind"], "numeric");
    // the world we play: text seed, flat (fast), bonus chest, hardcore off, creative
    let (s, v) = c
        .post("/instances/w/worlds", json!({"name": "hw", "seed": "Hello World", "level_type": "flat", "bonus_chest": true, "gamemode": "creative", "difficulty": "hard"}))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["seed_value"], "-862545276");
    let wl = worlds(&mut c).await;
    assert_eq!(wl["active"], "hw");
    assert_eq!(world_of(&wl, "hw")["level"]["seed"], "-862545276");
    assert_eq!(world_of(&wl, "arabic")["level"]["seed"], "123");
    assert_eq!(world_of(&wl, "hw")["level"]["difficulty"], "hard");

    // ---- data pack upload while stopped (new pack → enabled on start) -------------------------
    let (s, v) = c.raw("POST", "/instances/w/worlds/hw/datapacks?name=featb.zip", Some((pack_zip(), "application/octet-stream"))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) =
        c.raw("POST", "/instances/w/worlds/hw/datapacks?name=bad.zip", Some((b"not a zip".to_vec(), "application/octet-stream"))).await;
    assert_eq!(s, 400, "{v}");

    // ---- start mcrs on the created world --------------------------------------------------------
    start(&mut c).await;
    let out = cmd(&mut c, "seed", &["Seed: ["], 30).await;
    println!("/seed -> {out}");
    assert!(out.contains("Seed: [-862545276]"), "{out}");
    let out = cmd(&mut c, "function featb:hello", &["featb-pack-loaded", "Unknown function", "nknown"], 30).await;
    println!("function with pack enabled -> {out}");
    assert!(out.contains("featb-pack-loaded"), "{out}");
    let bot = tokio::task::spawn_blocking(|| Bot::join(GAME, "WorldBot")).await.unwrap();
    wait_for(&mut c, "/instances/w/players/live", 60, |v| v["players"].as_array().is_some_and(|a| a.len() == 1)).await;
    // live toggle is refused on mcrs (no /datapack yet)
    let (s, v) = c.post("/instances/w/worlds/hw/datapacks/file%2Ffeatb.zip", json!({"enabled": false})).await;
    assert_eq!(s, 409, "{v}");
    // live spawn on mcrs: honest unsupported; border unsupported
    let (s, v) = c.post("/instances/w/spawn", json!({"x": 5, "y": 70, "z": 5})).await;
    println!("live spawn -> {s} {v}");
    let (s, _) = c.post("/instances/w/border", json!({"size": 1000})).await;
    assert_eq!(s, 501);

    // ---- pre-generation: radius 32, pause / resume / cancel ------------------------------------
    let (s, v) =
        c.post("/instances/w/pregen", json!({"dimension": "minecraft:overworld", "center_x": 0, "center_z": 0, "radius_chunks": 32})).await;
    assert_eq!(s, 200, "{v}");
    let tid = v["id"].as_u64().unwrap();
    assert_eq!(v["total"], 65 * 65);
    let v = wait_for(&mut c, "/instances/w/pregen", 300, |v| v["tasks"][0]["done"].as_u64().unwrap_or(0) >= 200).await;
    println!("pregen running: {}  process {}", v["tasks"][0], v["process"]);
    assert!(v["tasks"][0]["chunks_per_sec"].as_f64().unwrap() > 0.0);
    assert!(v["tasks"][0]["eta_s"].as_u64().is_some());
    let (s, v) = c.post(&format!("/instances/w/pregen/{tid}/pause"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "paused");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (_, a) = c.get("/instances/w/pregen").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (_, b) = c.get("/instances/w/pregen").await;
    assert_eq!(a["tasks"][0]["done"], b["tasks"][0]["done"], "no progress while paused");
    assert!(b["tasks"][0]["eta_s"].is_null());
    let (s, v) = c.post(&format!("/instances/w/pregen/{tid}/resume"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    let before = b["tasks"][0]["done"].as_u64().unwrap();
    let v = wait_for(&mut c, "/instances/w/pregen", 300, |v| v["tasks"][0]["done"].as_u64().unwrap_or(0) > before + 64).await;
    println!("pregen resumed: {}", v["tasks"][0]);
    let (s, v) = c.post(&format!("/instances/w/pregen/{tid}/cancel"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "cancelled");
    let (s, v) = c.post(&format!("/instances/w/pregen/{tid}/resume"), json!({})).await;
    assert!(s.is_client_error() || s.is_server_error(), "resume after cancel: {s} {v}");
    // second task runs to completion (radius 4)
    let (_, v) =
        c.post("/instances/w/pregen", json!({"dimension": "minecraft:the_nether", "center_x": 0, "center_z": 0, "radius_chunks": 4})).await;
    let t2 = v["id"].as_u64().unwrap();
    wait_for(&mut c, "/instances/w/pregen", 300, |v| v["tasks"].as_array().unwrap().iter().any(|t| t["id"] == t2 && t["state"] == "done"))
        .await;

    // ---- hot backup (save-off / save-all flush / save-on) ---------------------------------------
    let (s, v) = c.post("/instances/w/backups", json!({"scope": "world", "note": "hot"})).await;
    assert_eq!(s, 202, "{v}");
    let v = wait_for(&mut c, "/instances/w/backups", 120, |v| v["backups"].as_array().is_some_and(|a| !a.is_empty())).await;
    println!("hot backup: {}", v["backups"][0]);
    assert_eq!(v["backups"][0]["verified"], true);
    drop(bot);
    stop(&mut c).await;

    // ---- data pack disabled in level.dat → mcrs no longer loads it ------------------------------
    let (s, v) = c.post("/instances/w/worlds/hw/datapacks/file%2Ffeatb.zip", json!({"enabled": false})).await;
    assert_eq!(s, 200, "{v}");
    let (_, v) = c.get("/instances/w/worlds/hw/datapacks").await;
    assert_eq!(v["packs"][0]["enabled"], false, "{v}");
    start(&mut c).await;
    let out = cmd(&mut c, "function featb:hello", &["featb-pack-loaded", "nknown"], 30).await;
    println!("function with pack disabled -> {out}");
    assert!(!out.contains("featb-pack-loaded"), "{out}");
    stop(&mut c).await;
    let (s, _) = c.post("/instances/w/worlds/hw/datapacks/file%2Ffeatb.zip", json!({"enabled": true})).await;
    assert_eq!(s, 200);
    // offline spawn edit (mcrs reads level.dat's spawn)
    let (s, v) = c.post("/instances/w/spawn", json!({"x": 16, "y": 70, "z": -16})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(mc_anvil::WorldSettings::load(&dir.join("hw")).unwrap().level.spawn.pos, [16, 70, -16]);

    // ---- offline backup → damage → restore = byte-identical --------------------------------------
    let (s, v) = c.post("/instances/w/backups", json!({"scope": "world", "note": "cold"})).await;
    assert_eq!(s, 202, "{v}");
    let v = wait_for(&mut c, "/instances/w/backups", 120, |v| v["backups"].as_array().is_some_and(|a| a.len() == 2)).await;
    let b = v["backups"][0].clone();
    let original = tree_hashes(&dir.join("hw"));
    assert!(original.keys().any(|k| k.ends_with(".mca")), "{original:?}");
    // download = the recorded checksum
    let url = format!("{}/api/v1/instances/w/backups/{}/download", c.base, b["id"]);
    let bytes = reqwest::Client::new().get(&url).header("cookie", c.cookie.clone().unwrap()).send().await.unwrap().bytes().await.unwrap();
    assert_eq!(hex::encode(sha2::Sha256::digest(&bytes)), b["sha256"].as_str().unwrap());
    // damage the world
    std::fs::write(dir.join("hw/level.dat"), b"garbage").unwrap();
    let mca = original.keys().find(|k| k.ends_with(".mca")).unwrap().clone();
    std::fs::remove_file(dir.join("hw").join(&mca)).unwrap();
    let (s, v) = c.post(&format!("/instances/w/backups/{}/restore", b["id"]), json!({"confirm": true})).await;
    assert_eq!(s, 202, "{v}");
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while tree_hashes(&dir.join("hw")) != original {
        assert!(std::time::Instant::now() < deadline, "restore did not reproduce the world");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    println!("restore: {} files byte-identical", original.len());

    // ---- export → re-import round trip -------------------------------------------------------------
    let url = format!("{}/api/v1/instances/w/worlds/hw/export", c.base);
    let zip =
        reqwest::Client::new().get(&url).header("cookie", c.cookie.clone().unwrap()).send().await.unwrap().bytes().await.unwrap().to_vec();
    let (s, v) = c.raw("POST", "/instances/w/worlds/import?name=hw_copy&deep=true", Some((zip, "application/octet-stream"))).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["ok"], true);
    assert_eq!(v["report"]["corrupted"], false);
    assert_eq!(tree_hashes(&dir.join("hw_copy")), original, "export → import is byte-identical");

    // ---- clone / rename / delete -------------------------------------------------------------------
    let (s, v) = c.post("/instances/w/worlds/hw/clone", json!({"new_name": "hw_clone"})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(tree_hashes(&dir.join("hw_clone")), original);
    let (s, v) = c.post("/instances/w/worlds/hw_clone/rename", json!({"new_name": "hw_renamed"})).await;
    assert_eq!(s, 200, "{v}");
    assert!(dir.join("hw_renamed/level.dat").is_file() && !dir.join("hw_clone").exists());

    // ---- corrupted region file: detected, not repaired ---------------------------------------------
    let reg = dir.join("hw_renamed").join(&mca);
    let mut data = std::fs::read(&reg).unwrap();
    // point the first used header entry past the end of the file and smash its record
    let slot = (0..1024).find(|i| data[i * 4..i * 4 + 4] != [0, 0, 0, 0]).unwrap();
    let off = u32::from_be_bytes([0, data[slot * 4], data[slot * 4 + 1], data[slot * 4 + 2]]) as usize * 4096;
    for b in &mut data[off + 5..off + 64] {
        *b = 0xAB;
    }
    let slot2 = (slot + 1..1024).find(|i| data[i * 4..i * 4 + 4] != [0, 0, 0, 0]);
    if let Some(s2) = slot2 {
        data[s2 * 4..s2 * 4 + 4].copy_from_slice(&[0x7f, 0, 0, 1]);
    }
    std::fs::write(&reg, &data).unwrap();
    let before = std::fs::read(&reg).unwrap();
    let (s, v) = c.get("/instances/w/worlds/hw_renamed/validate?deep=true").await;
    assert_eq!(s, 200, "{v}");
    println!(
        "corrupted validate: corrupted={} deep={} warnings={}",
        v["report"]["corrupted"], v["report"]["deep_validation"], v["report"]["warnings"]
    );
    assert_eq!(v["report"]["corrupted"], true);
    assert!(v["report"]["deep"]["corrupt"].as_u64().unwrap() >= 1);
    assert_eq!(std::fs::read(&reg).unwrap(), before, "validation never repairs");
    let (s, v) = c.req("DELETE", "/instances/w/worlds/hw_renamed?confirm=hw_renamed&backup_first=true", None).await;
    assert_eq!(s, 200, "{v}");
    assert!(v["backup"].is_string() && !dir.join("hw_renamed").exists());

    // ---- dimension reset ---------------------------------------------------------------------------
    let (s, v) = c
        .post(
            "/instances/w/worlds/hw_copy/reset-dimension",
            json!({"dimension": "minecraft:the_nether", "confirm": true, "backup_first": false}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(!dir.join("hw_copy/dimensions/minecraft/the_nether").exists());
    assert!(dir.join("hw_copy/dimensions/minecraft/overworld").exists());

    // ---- importing worlds of the official server ---------------------------------------------------
    let up = std::env::var("MCRS_UPGRADE_WORLDS").map(PathBuf::from).unwrap_or_else(|_| root().join("run/datafix/worlds"));
    if up.join("1.21.11/world/level.dat").is_file() {
        let (s, v) = c
            .raw(
                "POST",
                "/instances/w/worlds/import?name=old&deep=false",
                Some((zip_dir(&up.join("1.21.11/world"), "world/"), "application/octet-stream")),
            )
            .await;
        println!("1.21.11 import into mcrs -> {s} {}", v["message"]);
        assert_eq!(s, 422, "{v}");
        assert!(v["message"].as_str().unwrap().contains("mcrs cannot load this world"), "{v}");
        assert!(!dir.join("old").exists());
    }
    if up.join("26.2/world/level.dat").is_file() {
        let (s, v) = c
            .raw(
                "POST",
                "/instances/w/worlds/import?name=w262&activate=true&deep=true",
                Some((zip_dir(&up.join("26.2/world"), ""), "application/octet-stream")),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        println!(
            "26.2 import: compat={} upgrade={} deep={}",
            v["report"]["compatibility"], v["report"]["upgrade"], v["report"]["deep_validation"]
        );
        assert_eq!(v["report"]["compatibility"], "older");
        start(&mut c).await;
        let bot = tokio::task::spawn_blocking(|| Bot::join(GAME, "ImportBot")).await.unwrap();
        wait_for(&mut c, "/instances/w/players/live", 120, |v| v["players"].as_array().is_some_and(|a| a.len() == 1)).await;
        let out = cmd(&mut c, "seed", &["Seed: ["], 30).await;
        println!("26.2 world in mcrs: {out}; bot online");
        assert!(bot.disconnected().is_none());
        drop(bot);
        stop(&mut c).await;
        let s = mc_panel::world::summarize_level(&dir.join("w262")).unwrap();
        assert_eq!(s.data_version, Some(mc_panel::world::DATA_VERSION), "level.dat upgraded to 5023");
    }
}
