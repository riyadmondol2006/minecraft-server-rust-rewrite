//! Client-compatibility regressions found while running real 26.3 clients (vanilla, Fabric,
//! Fabric + mods) against mcrs — see docs/client-compatibility.md. Each test reproduces with the
//! protocol test client what a real/modded client sends. Needs the official `server.jar` at the
//! repository root (vanilla data); skipped otherwise. Ports 25752-25759 (client-compat range).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_data::packets::configuration::{clientbound as ccb, serverbound as csb};
use mc_protocol::client::{Client, JoinOptions, SessionLog};
use mc_protocol::packets::config::{self, KnownPack, RegistryData};
use mc_protocol::packets::{decode_body, play};
use mc_protocol::{Packet, WriteExt};

fn vanilla_jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.is_file().then(|| p.canonicalize().unwrap())
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Proc {
    fn wait_for(&self, needle: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(200))
                && l.contains(needle)
            {
                return l;
            }
        }
        panic!("timed out waiting for log line containing {needle:?}");
    }
    fn stop(mut self) {
        let _ = writeln!(self.stdin, "stop");
        let _ = self.stdin.flush();
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(mut cmd: Command, tag: &'static str, ready: &str) -> Proc {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("spawn server");
    let stdin = child.stdin.take().unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            println!("[{tag}] {l}");
            let _ = tx.send(l);
        }
    });
    let p = Proc { child, stdin, lines: rx };
    p.wait_for(ready, Duration::from_secs(180));
    p
}

fn properties(dir: &Path, port: u16, extra: &str) {
    std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    std::fs::write(
        dir.join("server.properties"),
        format!(
            "{extra}online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=3\nsimulation-distance=3\n\
             level-seed=7\nlevel-type=minecraft\\:flat\nspawn-protection=0\nmanagement-server-enabled=false\n"
        ),
    )
    .unwrap();
}

fn mcrs(dir: &Path, port: u16, jar: &Path, extra: &str) -> Proc {
    properties(dir, port, extra);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcrs"));
    cmd.arg("--vanilla").arg(jar).arg("--threads").arg("2").current_dir(dir);
    spawn(cmd, "mcrs", "Done (")
}

fn registry_packets(log: &SessionLog) -> Vec<RegistryData> {
    log.raw_config
        .iter()
        .filter(|(id, _)| *id == ccb::REGISTRY_DATA)
        .map(|(_, b)| decode_body::<RegistryData>(b).expect("registry_data decodes"))
        .collect()
}

/// A Fabric (Fabric API) client's configuration traffic: brand, channel registration and
/// common-protocol payloads, plus a `custom_click_action` from a dialog mod.
fn fabric_like() -> JoinOptions {
    let mut brand = Vec::new();
    brand.put_str("fabric");
    let mut version = Vec::new();
    version.put_varint(1);
    version.put_varint(1);
    let mut click = Vec::new();
    click.put_str("examplemod:open_menu");
    click.push(0); // Optional<Tag>.empty(): TAG_End
    JoinOptions {
        known_packs: None,
        config_payloads: vec![
            ("minecraft:brand".into(), brand),
            ("minecraft:register".into(), b"fabric:registry/sync\0c:version\0c:register\0fabric:custom_ingredient_sync".to_vec()),
            ("c:version".into(), version),
            ("c:register".into(), vec![0, 0, 0]),
            ("fabric:custom_ingredient_sync".into(), vec![1, 2, 3, 4]),
            ("xaerominimap:main".into(), vec![0; 2000]),
        ],
        config_raw: vec![(csb::CUSTOM_CLICK_ACTION, click)],
    }
}

/// Clients that do not accept the offered known packs (another version through a proxy, a
/// modded client without the vanilla pack) get every registry entry with its network NBT
/// (vanilla SynchronizeRegistriesTask.handleResponse). mcrs used to disconnect them.
#[test]
fn full_registry_data_for_client_without_core_pack() {
    let Some(jar) = vanilla_jar() else { return eprintln!("skipped: no server.jar") };
    let dir = tempfile::tempdir().unwrap();
    let server = mcrs(dir.path(), 25752, &jar, "");

    // a normal client: entries known from minecraft:core carry no data
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", 25752, "Known", &mut log).expect("join");
    let known = registry_packets(&log);
    assert_eq!(known.len(), 32, "32 synchronized registries");
    assert!(known.iter().all(|r| r.entries.iter().all(|e| e.data.is_none())));
    c.play_for(Duration::from_secs(2), &mut log).unwrap();
    assert!(log.login.is_some() && log.disconnect.is_none());
    drop(c);

    // a client that knows no pack: every entry carries data, same ids in the same order
    let mut log = SessionLog::default();
    let opts = JoinOptions { known_packs: Some(vec![]), ..Default::default() };
    let mut c = Client::join_opts("127.0.0.1", 25752, "Unknown", &mut log, &opts).expect("join without known packs");
    let full = registry_packets(&log);
    assert_eq!(full.len(), known.len());
    for (f, k) in full.iter().zip(&known) {
        assert_eq!(f.registry, k.registry);
        let ids = |r: &RegistryData| r.entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(f), ids(k), "{}", f.registry);
        assert!(f.entries.iter().all(|e| e.data.is_some()), "{} has an entry without data", f.registry);
    }
    let biomes = full.iter().find(|r| r.registry == "minecraft:worldgen/biome").unwrap();
    let plains = biomes.entries.iter().find(|e| e.id == "minecraft:plains").unwrap();
    let mc_nbt::Tag::Compound(c0) = plains.data.as_ref().unwrap() else { panic!("biome is a compound") };
    assert!(c0.get("temperature").is_some() && c0.get("effects").is_some());
    c.play_for(Duration::from_secs(3), &mut log).unwrap();
    assert!(log.login.is_some(), "reached play");
    assert!(!log.chunks.is_empty(), "receives chunks");
    assert!(log.disconnect.is_none(), "not disconnected: {:?}", log.disconnect);

    // a client that knows a *different* version of the core pack is treated the same way
    let mut log = SessionLog::default();
    let old = KnownPack { namespace: "minecraft".into(), id: "core".into(), version: "26.2".into() };
    let opts = JoinOptions { known_packs: Some(vec![old]), ..Default::default() };
    let c = Client::join_opts("127.0.0.1", 25752, "OldPack", &mut log, &opts).expect("join with another core version");
    assert!(registry_packets(&log).iter().all(|r| r.entries.iter().all(|e| e.data.is_some())));
    drop(c);
    server.stop();
}

/// Modded clients send custom payloads on channels the server does not know (Fabric API's
/// `minecraft:register`, `c:*`, `fabric:*`, mod channels), dialog `custom_click_action`s and
/// unusual chunk-batch rates. Vanilla ignores them; so must mcrs.
#[test]
fn modded_client_traffic_is_ignored_like_vanilla() {
    let Some(jar) = vanilla_jar() else { return eprintln!("skipped: no server.jar") };
    let dir = tempfile::tempdir().unwrap();
    let server = mcrs(dir.path(), 25753, &jar, "");
    let mut log = SessionLog::default();
    let mut c = Client::join_opts("127.0.0.1", 25753, "Fabric", &mut log, &fabric_like()).expect("fabric-like join");
    c.play_for(Duration::from_secs(2), &mut log).unwrap();
    assert!(log.login.is_some() && log.disconnect.is_none());

    // play phase: payloads on unknown channels (up to vanilla's 32767-byte limit)
    for (channel, len) in [("minecraft:register", 40), ("fabric:block_entity_sync", 300), ("jade:request_entity", 32767)] {
        c.send(&play::CustomPayloadPlay { channel: channel.into(), data: vec![7; len] }).unwrap();
    }
    // dialog click action with an NBT payload
    let mut click = Vec::new();
    click.put_varint(mc_data::packets::play::serverbound::CUSTOM_CLICK_ACTION);
    click.put_str("examplemod:confirm");
    let mut tag = mc_nbt::Compound::new();
    tag.insert("choice".into(), mc_nbt::Tag::Int(2));
    mc_nbt::write_network(&mut click, &mc_nbt::Tag::Compound(tag));
    c.send_raw(&click).unwrap();
    // chunk batch acknowledgements outside the vanilla range are clamped, not fatal
    for desired in [f32::NAN, 0.0, 1.0e9, -5.0] {
        c.send(&play::ChunkBatchReceived { desired_chunks_per_tick: desired }).unwrap();
    }
    c.send(&play::ClientTickEnd {}).unwrap();
    let before = log.keep_alives;
    c.play_for(Duration::from_secs(17), &mut log).unwrap();
    assert!(log.disconnect.is_none(), "kicked: {:?}", log.disconnect);
    assert!(log.keep_alives > before, "still connected and answering keep-alives");
    server.stop();
}

/// `bug-report-link` becomes vanilla's `server_links` packet (BUG_REPORT) right after the brand;
/// unsolicited cookie responses disconnect like vanilla.
#[test]
fn server_links_and_unexpected_cookie_response() {
    let Some(jar) = vanilla_jar() else { return eprintln!("skipped: no server.jar") };
    let dir = tempfile::tempdir().unwrap();
    let server = mcrs(dir.path(), 25754, &jar, "bug-report-link=https\\://example.com/report?x=1\n");
    let mut log = SessionLog::default();
    let c = Client::join("127.0.0.1", 25754, "Links", &mut log).expect("join");
    let order: Vec<i32> = log.raw_config.iter().map(|(id, _)| *id).take(4).collect();
    assert_eq!(order, vec![ccb::CUSTOM_PAYLOAD, ccb::SERVER_LINKS, ccb::UPDATE_ENABLED_FEATURES, ccb::SELECT_KNOWN_PACKS]);
    let body = &log.raw_config[1].1;
    let mut want = vec![1u8, 1, 0, 30];
    want.extend_from_slice(b"https://example.com/report?x=1");
    assert_eq!(body, &want, "one BUG_REPORT link");
    let links = decode_body::<config::ServerLinks>(body).unwrap();
    assert_eq!(links.links[0].kind, Ok(0));
    drop(c);

    // configuration: a cookie response nobody asked for
    let mut cookie = Vec::new();
    cookie.put_str("examplemod:session");
    cookie.put_bool(false);
    let opts = JoinOptions { config_raw: vec![(csb::COOKIE_RESPONSE, cookie.clone())], ..Default::default() };
    let mut log = SessionLog::default();
    let err = Client::join_opts("127.0.0.1", 25754, "Cookie", &mut log, &opts).err().expect("disconnected");
    let msg = err.to_string();
    assert!(msg.contains("config disconnect"), "{msg}");
    assert!(msg.contains("unexpected_query_response") || msg.contains("Unexpected"), "{msg}");

    // play: same
    let mut log = SessionLog::default();
    let mut c = Client::join("127.0.0.1", 25754, "Cookie2", &mut log).expect("join");
    c.play_for(Duration::from_secs(1), &mut log).unwrap();
    let mut raw = Vec::new();
    raw.put_varint(mc_data::packets::play::serverbound::COOKIE_RESPONSE);
    raw.extend_from_slice(&cookie);
    c.send_raw(&raw).unwrap();
    c.play_for(Duration::from_secs(3), &mut log).unwrap();
    let reason = log.disconnect.expect("kicked");
    assert!(reason.contains("unexpected_query_response") || reason.contains("Unexpected"), "{reason}");
    server.stop();
}

/// Differential: the official server and mcrs send the same `server_links` bytes and, to a client
/// without known packs, the same full registry data (every entry's network NBT, same order).
#[test]
#[ignore = "launches the official server (java); run with --ignored"]
fn full_registry_data_matches_vanilla() {
    let Some(jar) = vanilla_jar() else { return eprintln!("skipped: no server.jar") };
    let (jdir, mdir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let extra = "bug-report-link=https\\://example.com/bugs\n";
    properties(jdir.path(), 25755, extra);
    let mut cmd = Command::new("java");
    cmd.args(["-Xmx1500M", "-jar"]).arg(&jar).arg("nogui").current_dir(jdir.path());
    let java = spawn(cmd, "java", "Done (");
    let m = mcrs(mdir.path(), 25756, &jar, extra);
    let opts = JoinOptions { known_packs: Some(vec![]), ..Default::default() };
    let session = |port| {
        let mut log = SessionLog::default();
        let c = Client::join_opts("127.0.0.1", port, "Diff", &mut log, &opts).expect("join");
        drop(c);
        log
    };
    let (v, r) = (session(25755), session(25756));
    let links = |l: &SessionLog| l.raw_config.iter().find(|(id, _)| *id == config::ServerLinks::ID).map(|(_, b)| b.clone());
    assert_eq!(links(&v), links(&r), "server_links bytes");
    assert!(links(&v).is_some());
    let regs = |l: &SessionLog| l.raw_config.iter().filter(|(id, _)| *id == ccb::REGISTRY_DATA).map(|(_, b)| b.clone()).collect::<Vec<_>>();
    let (rv, rr) = (regs(&v), regs(&r));
    assert_eq!(rv.len(), 32, "the official server sent every synchronized registry");
    assert_eq!(rv.len(), rr.len());
    let with_data: usize =
        rv.iter().map(|b| decode_body::<RegistryData>(b).unwrap().entries.iter().filter(|e| e.data.is_some()).count()).sum();
    assert!(with_data > 400, "vanilla sent full data ({with_data} entries)");
    println!(
        "{} registry_data packets, {with_data} entries with NBT, {} bytes: identical",
        rv.len(),
        rv.iter().map(Vec::len).sum::<usize>()
    );
    let mut differing = Vec::new();
    for (a, b) in rv.iter().zip(&rr) {
        if a != b {
            let (pa, pb) = (decode_body::<RegistryData>(a).unwrap(), decode_body::<RegistryData>(b).unwrap());
            for (ea, eb) in pa.entries.iter().zip(&pb.entries) {
                if ea != eb {
                    differing.push(format!("{} {}", pa.registry, ea.id));
                }
            }
            if pa.entries.len() != pb.entries.len() {
                differing.push(format!("{}: {} vs {} entries", pa.registry, pa.entries.len(), pb.entries.len()));
            }
        }
    }
    assert!(differing.is_empty(), "{} entries differ: {:?}", differing.len(), &differing[..differing.len().min(20)]);
    m.stop();
    java.stop();
}
