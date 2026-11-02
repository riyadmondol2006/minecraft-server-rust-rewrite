//! Differential test against the official 26.3 server (opt-in: launches Java).
//!
//! `cargo test -p mc-server --test vanilla_diff -- --ignored --nocapture`
//!
//! Runs `java -jar server.jar nogui` and `mcrs` side by side with the same superflat world and
//! compares what an offline client receives: status shape, the 32 registry_data packets
//! (byte-for-byte), update_tags (as sets, vanilla map order is unspecified), enabled features,
//! known packs, login fields, and chunk sections/heightmaps/light.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::config::UpdateTags;

const PROPS: &str = "online-mode=false\nwhite-list=false\nenforce-secure-profile=false\nview-distance=4\n\
simulation-distance=4\nlevel-seed=4242\nlevel-type=minecraft\\:flat\ngenerate-structures=false\nspawn-protection=0\n";

struct Proc(Child);
impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(cmd: &mut Command, ready: &str) -> Proc {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::piped()).spawn().expect("spawn");
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let ready = ready.to_owned();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if l.contains(&ready) {
                let _ = tx.send(());
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(180)).expect("server did not start");
    Proc(child)
}

fn session(port: u16) -> SessionLog {
    let mut log = SessionLog { keep_chunks: true, ..Default::default() };
    let mut c = Client::join("127.0.0.1", port, "Differ", &mut log).expect("join");
    c.play_for(Duration::from_secs(6), &mut log).expect("play");
    log
}

fn tags(log: &SessionLog) -> BTreeMap<String, BTreeMap<String, BTreeSet<i32>>> {
    let (_, body) = log.raw_config.iter().find(|(id, _)| *id == mc_data::packets::configuration::clientbound::UPDATE_TAGS).unwrap();
    let t: UpdateTags = mc_protocol::packets::decode_body(body).unwrap();
    t.registries
        .into_iter()
        .map(|r| (r.registry, r.tags.into_iter().map(|t| (t.name, t.entries.into_iter().collect())).collect()))
        .collect()
}

/// Decode network chunk sections (26.3 `LevelChunkSection.write`: non-empty count, fluid count,
/// blocks container, biomes container; containers = bits, palette, fixed long array) to values.
fn decode_sections(data: &[u8]) -> Vec<(i16, i16, Vec<u32>, Vec<u32>)> {
    let mut r = mc_protocol::Reader::new(data);
    let mut out = Vec::new();
    while !r.is_empty() {
        let ne = r.i16().unwrap();
        let fl = r.i16().unwrap();
        let blocks = container(&mut r, 4096, 4, 8);
        let biomes = container(&mut r, 64, 1, 3);
        out.push((ne, fl, blocks, biomes));
    }
    out
}

fn container(r: &mut mc_protocol::Reader<'_>, n: usize, min_bits: u8, max_indirect: u8) -> Vec<u32> {
    let bits = r.u8().unwrap();
    if bits == 0 {
        let v = r.varint().unwrap() as u32;
        return vec![v; n];
    }
    let palette: Option<Vec<u32>> = if bits <= max_indirect {
        let len = r.varint().unwrap() as usize;
        Some((0..len).map(|_| r.varint().unwrap() as u32).collect())
    } else {
        None
    };
    let b = if palette.is_some() { bits.max(min_bits) } else { bits } as usize;
    let per = 64 / b;
    let longs: Vec<u64> = (0..n.div_ceil(per)).map(|_| r.i64().unwrap() as u64).collect();
    (0..n)
        .map(|i| {
            let v = ((longs[i / per] >> ((i % per) * b)) & ((1u64 << b) - 1)) as u32;
            palette.as_ref().map(|p| p[v as usize]).unwrap_or(v)
        })
        .collect()
}

#[test]
#[ignore = "launches the official server (java); run with --ignored"]
fn vanilla_vs_mcrs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let jar = root.join("server.jar").canonicalize().expect("server.jar at repo root");
    let jdir = tempfile::tempdir().unwrap();
    let mdir = tempfile::tempdir().unwrap();
    for (d, port) in [(jdir.path(), 25613u16), (mdir.path(), 25614u16)] {
        std::fs::write(d.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(d.join("server.properties"), format!("{PROPS}server-port={port}\n")).unwrap();
    }
    let t0 = Instant::now();
    let _java = spawn(Command::new("java").args(["-Xmx1500M", "-jar"]).arg(&jar).arg("nogui").current_dir(jdir.path()), "Done (");
    println!("official server up in {:?}", t0.elapsed());
    let _mcrs = spawn(Command::new(env!("CARGO_BIN_EXE_mcrs")).arg("--vanilla").arg(&jar).current_dir(mdir.path()), "Done (");

    let (sv, _) = Client::status("127.0.0.1", 25613).unwrap();
    let (sm, _) = Client::status("127.0.0.1", 25614).unwrap();
    assert_eq!(sv["version"], sm["version"]);
    assert_eq!(sv["players"]["max"], sm["players"]["max"]);

    let v = session(25613);
    let m = session(25614);
    assert!(v.decode_errors.iter().all(|(_, _, e)| e.contains("unimplemented")), "vanilla decode errors: {:?}", v.decode_errors);
    assert!(m.decode_errors.is_empty(), "mcrs decode errors: {:?}", m.decode_errors);

    // configuration phase
    use mc_data::packets::configuration::clientbound as cb;
    let pick =
        |l: &SessionLog, id: i32| -> Vec<Vec<u8>> { l.raw_config.iter().filter(|(i, _)| *i == id).map(|(_, b)| b.clone()).collect() };
    assert_eq!(pick(&v, cb::REGISTRY_DATA), pick(&m, cb::REGISTRY_DATA), "registry_data must be byte-identical");
    assert_eq!(pick(&v, cb::REGISTRY_DATA).len(), 32);
    assert_eq!(pick(&v, cb::UPDATE_ENABLED_FEATURES), pick(&m, cb::UPDATE_ENABLED_FEATURES));
    assert_eq!(pick(&v, cb::SELECT_KNOWN_PACKS), pick(&m, cb::SELECT_KNOWN_PACKS));
    assert_eq!(tags(&v), tags(&m), "tags must match");

    // play phase login fields that do not depend on server identity
    let (lv, lm) = (v.login.as_ref().unwrap(), m.login.as_ref().unwrap());
    assert_eq!(lv.spawn.hashed_seed, lm.spawn.hashed_seed, "BiomeManager.obfuscateSeed");
    assert_eq!(lv.spawn.dimension_type, lm.spawn.dimension_type);
    assert_eq!(lv.spawn.sea_level, lm.spawn.sea_level);
    assert_eq!(lv.spawn.is_flat, lm.spawn.is_flat);
    assert_eq!(lv.chunk_radius, lm.chunk_radius);

    // chunks
    let common: Vec<_> = v.chunk_packets.keys().filter(|k| m.chunk_packets.contains_key(k)).copied().collect();
    assert!(common.len() >= 100, "common chunks {}", common.len());
    let mut light_eq = 0;
    for k in &common {
        let (a, b) = (&v.chunk_packets[k], &m.chunk_packets[k]);
        if a.data != b.data {
            // Palette order depends on generation/reload history; compare decoded values.
            assert_eq!(decode_sections(&a.data), decode_sections(&b.data), "section contents differ at {k:?}");
        }
        let mut ha = a.heightmaps.clone();
        let mut hb = b.heightmaps.clone();
        ha.sort_by_key(|h| h.kind);
        hb.sort_by_key(|h| h.kind);
        assert_eq!(ha, hb, "heightmaps differ at {k:?}");
        assert_eq!(a.block_entities, b.block_entities);
        if a.light == b.light {
            light_eq += 1;
        }
    }
    println!("chunks compared: {}, light identical in {light_eq}", common.len());
    // vanilla keeps a zero light layer below the world for a few spawn chunks; tolerate ≤ 5%.
    assert!(light_eq * 100 >= common.len() * 95, "light identical only in {light_eq}/{}", common.len());
}
