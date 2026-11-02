//! Differential check of chunk packets: join two servers (e.g. the official server and mcrs, both
//! with a default superflat world) and compare `level_chunk_with_light` for common positions.
//!
//! `cargo run -p mc-server --example chunkdiff -- 127.0.0.1:25603 127.0.0.1:25602`

use std::collections::BTreeSet;
use std::time::Duration;

use mc_protocol::client::{Client, SessionLog};

fn fetch(addr: &str) -> SessionLog {
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut log = SessionLog { keep_chunks: true, ..Default::default() };
    let mut c = Client::join(host, port.parse().unwrap(), "ChunkDiff", &mut log).expect("join");
    c.play_for(Duration::from_secs(6), &mut log).expect("play");
    log
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let a = fetch(&args[1]);
    let b = fetch(&args[2]);
    let common: BTreeSet<(i32, i32)> = a.chunk_packets.keys().filter(|k| b.chunk_packets.contains_key(k)).copied().collect();
    println!("chunks: {} vs {}, common {}", a.chunk_packets.len(), b.chunk_packets.len(), common.len());
    let (mut sections_eq, mut hm_eq, mut sky_eq, mut block_eq, mut be_eq) = (0, 0, 0, 0, 0);
    for k in &common {
        let (x, y) = (&a.chunk_packets[k], &b.chunk_packets[k]);
        if x.data == y.data {
            sections_eq += 1;
        } else if sections_eq == 0 {
            let n = x.data.iter().zip(&y.data).take_while(|(p, q)| p == q).count();
            println!("section data differs at {k:?}: lens {} {} first diff at byte {n}", x.data.len(), y.data.len());
        }
        let mut ha = x.heightmaps.clone();
        let mut hb = y.heightmaps.clone();
        ha.sort_by_key(|h| h.kind);
        hb.sort_by_key(|h| h.kind);
        if ha == hb {
            hm_eq += 1;
        } else if hm_eq == 0 {
            println!(
                "heightmaps differ at {k:?}: {:?} vs {:?}",
                ha.iter().map(|h| (h.kind, h.data.first())).collect::<Vec<_>>(),
                hb.iter().map(|h| (h.kind, h.data.first())).collect::<Vec<_>>()
            );
        }
        let la = &x.light;
        let lb = &y.light;
        if la.sky_y_mask == lb.sky_y_mask && la.empty_sky_y_mask == lb.empty_sky_y_mask && la.sky_updates == lb.sky_updates {
            sky_eq += 1;
        } else {
            println!(
                "sky light differs at {k:?}: masks {:?}/{:?} vs {:?}/{:?}, arrays {} vs {}",
                la.sky_y_mask.0,
                la.empty_sky_y_mask.0,
                lb.sky_y_mask.0,
                lb.empty_sky_y_mask.0,
                la.sky_updates.len(),
                lb.sky_updates.len()
            );
            for (i, (p, q)) in la.sky_updates.iter().zip(&lb.sky_updates).enumerate() {
                if p != q {
                    println!("  sky array {i} differs: {:?} vs {:?}", &p[..8], &q[..8]);
                }
            }
        }
        if la.block_y_mask == lb.block_y_mask && la.empty_block_y_mask == lb.empty_block_y_mask && la.block_updates == lb.block_updates {
            block_eq += 1;
        } else if block_eq == 0 {
            println!(
                "block light differs at {k:?}: {:?}/{:?} vs {:?}/{:?}",
                la.block_y_mask.0, la.empty_block_y_mask.0, lb.block_y_mask.0, lb.empty_block_y_mask.0
            );
        }
        if x.block_entities == y.block_entities {
            be_eq += 1;
        }
    }
    let n = common.len();
    println!(
        "identical: sections {sections_eq}/{n}, heightmaps {hm_eq}/{n}, sky light {sky_eq}/{n}, block light {block_eq}/{n}, block entities {be_eq}/{n}"
    );
    let ok = n > 0 && sections_eq == n && hm_eq == n;
    std::process::exit(if ok { 0 } else { 1 });
}
