//! Compare the light part of vanilla's `level_chunk_with_light` packets with
//! `LevelLight::packet_data`.
//!
//! `packet_diff <world>`: starts the official server on `<world>` (via tools/vanilla.py serve,
//! port 25760), joins as an offline player, keeps every chunk packet, leaves, lets the server
//! save and stop, then loads the saved world through the vanilla load path and compares masks
//! and arrays chunk by chunk.
#[path = "../tests/support/mod.rs"]
mod support;

use std::io::BufRead;
use std::time::Duration;
use support::*;

fn clone_v(v: &VChunk) -> VChunk {
    VChunk { chunk: v.chunk.clone(), status: v.status, light_on: v.light_on, sky: v.sky.clone(), block: v.block.clone() }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let world = std::path::PathBuf::from(&a[1]);
    let root = repo_root();
    let mut child = std::process::Command::new("python3")
        .args([
            "-I",
            root.join("crates/mc-light/tools/vanilla.py").to_str().unwrap(),
            "serve",
            world.to_str().unwrap(),
            "45",
            "gamerule fire_spread_radius_around_player 0;gamerule random_tick_speed 0;gamerule spawn_mobs false",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("start vanilla");
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        if out.read_line(&mut line).unwrap() == 0 {
            panic!("vanilla exited before READY");
        }
        if line.trim() == "READY" {
            break;
        }
    }
    let mut log = mc_protocol::client::SessionLog { keep_chunks: true, ..Default::default() };
    let r = mc_protocol::client::Client::join("127.0.0.1", 25760, "LightProbe", &mut log)
        .and_then(|mut c| c.play_for(Duration::from_secs(20), &mut log));
    if let Err(e) = r {
        eprintln!("client error: {e}");
    }
    let status = child.wait().expect("vanilla");
    eprintln!("vanilla exited: {status}; {} chunk packets", log.chunk_packets.len());
    let chunks = load_dimension(&world, OVERWORLD);
    let engine = load_path(&chunks, OVERWORLD);
    // optional: the world before the session (packets are sent right after start)
    let before = a.get(2).map(|b| {
        let c = load_dimension(std::path::Path::new(b), OVERWORLD);
        let e = load_path(&c, OVERWORLD);
        (c, e)
    });
    let (mut total, mut post_eq, mut pre_eq, mut neither) = (0, 0, 0, 0);
    let mut keys: Vec<_> = log.chunk_packets.keys().copied().collect();
    keys.sort();
    let norm = |v: &[u64]| {
        let mut v = v.to_vec();
        while v.last() == Some(&0) {
            v.pop();
        }
        v
    };
    for (x, z) in keys {
        let p = &log.chunk_packets[&(x, z)];
        let l = &p.light;
        let pos = mc_world::ChunkPos::new(x, z);
        let same = |m: &mc_light::LightPacketData| {
            norm(&l.sky_y_mask.0) == norm(&m.sky_y_mask)
                && norm(&l.block_y_mask.0) == norm(&m.block_y_mask)
                && norm(&l.empty_sky_y_mask.0) == norm(&m.empty_sky_y_mask)
                && norm(&l.empty_block_y_mask.0) == norm(&m.empty_block_y_mask)
                && l.sky_updates == m.sky_updates
                && l.block_updates == m.block_updates
        };
        total += 1;
        if same(&engine.packet_data(pos, None, None)) {
            post_eq += 1;
            continue;
        }
        if let Some((_, be)) = &before
            && same(&be.packet_data(pos, None, None))
        {
            pre_eq += 1;
            continue;
        }
        neither += 1;
        let changed = before.as_ref().map(|(bc, _)| {
            block_diff(
                &bc.iter().filter(|(k, _)| **k == pos).map(|(k, v)| (*k, clone_v(v))).collect(),
                &chunks.iter().filter(|(k, _)| **k == pos).map(|(k, v)| (*k, clone_v(v))).collect(),
            )
        });
        println!(
            "chunk {x},{z}: equals neither state; blocks changed in it during the session: {:?}",
            changed.map(|c| c.iter().take(4).map(|c| (c.x, c.y, c.z, c.old.block().name(), c.new.block().name())).collect::<Vec<_>>())
        );
    }
    println!(
        "light packet data of {total} chunk packets: {post_eq} identical to mcrs(saved world), {pre_eq} identical to mcrs(pre-session world), {neither} neither"
    );
}
