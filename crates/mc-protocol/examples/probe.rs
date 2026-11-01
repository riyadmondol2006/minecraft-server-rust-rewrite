//! Differential probe: connect to a server (official or mcrs), run status + offline join +
//! play for a few seconds, and report every packet received and every decode failure.
//!
//! `cargo run -p mc-protocol --example probe -- 127.0.0.1 25601 [seconds] [name]`

use std::time::Duration;

use mc_protocol::client::{Client, SessionLog};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let host = args.get(1).map(String::as_str).unwrap_or("127.0.0.1");
    let port: u16 = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(25565);
    let secs: u64 = args.get(3).and_then(|p| p.parse().ok()).unwrap_or(8);
    let name = args.get(4).map(String::as_str).unwrap_or("Probe");
    match Client::status(host, port) {
        Ok((json, rtt)) => println!("status ({rtt:?}): {json}"),
        Err(e) => {
            eprintln!("status failed: {e}");
            std::process::exit(1);
        }
    }
    let mut log = SessionLog::default();
    let mut c = match Client::join(host, port, name, &mut log) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("join failed: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = c.play_for(Duration::from_secs(secs), &mut log) {
        eprintln!("play error: {e}");
    }
    for ((phase, name), n) in &log.counts {
        println!("{phase:>13} {name:<40} {n}");
    }
    println!("registries: {}", log.registries.len());
    for (r, n) in &log.registries {
        println!("  {r} ({n} entries)");
    }
    println!("tag registries: {}", log.tag_registries);
    println!("chunks: {}  batches: {}  keepalives: {}", log.chunks.len(), log.chunk_batches, log.keep_alives);
    if let Some(l) = &log.login {
        println!("login: {l:?}");
    }
    for m in &log.system_messages {
        println!("chat: {m}");
    }
    if let Some(d) = &log.disconnect {
        println!("disconnected: {d}");
    }
    println!("decode errors: {}", log.decode_errors.len());
    for (ph, n, e) in &log.decode_errors {
        println!("  {ph} {n}: {e}");
    }
    if !log.decode_errors.is_empty() {
        std::process::exit(2);
    }
}
