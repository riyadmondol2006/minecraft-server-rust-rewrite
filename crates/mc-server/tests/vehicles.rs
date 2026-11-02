//! Vehicles against the official 26.3 server, tick-stepped (agent A2; opt-in: launches Java and
//! mcrs). `cargo test -p mc-server --test vehicles -- --ignored --nocapture`
//!
//! A minecart runs a fixed track (straight rails, a powered rail on a redstone block, a slope
//! up, rails on the upper level) with frozen ticks; `Pos` / `Motion` are compared after every
//! `tick step 1`. Ports 25814-25815.

mod a2_common;

use std::time::Duration;

use a2_common::{Server, Watcher, numbers, run_dir};

fn track(s: &mut Server) {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamemode creative Watcher",
        "time set 6000",
        "weather clear",
        "tick freeze",
        // supports: the upper level and the redstone block under the powered rail
        "fill 40 -60 30 46 -60 30 minecraft:stone",
        "setblock 35 -61 30 minecraft:redstone_block",
    ]);
    // rails west → east so the shapes connect like a player would place them
    for x in 30..=39 {
        let block = if x == 35 { "minecraft:powered_rail" } else { "minecraft:rail" };
        s.console(&format!("setblock {x} -60 30 {block}"));
        std::thread::sleep(Duration::from_millis(60));
    }
    for x in 40..=46 {
        s.console(&format!("setblock {x} -59 30 minecraft:rail"));
        std::thread::sleep(Duration::from_millis(60));
    }
    std::thread::sleep(Duration::from_millis(300));
}

fn minecart_scenario(s: &mut Server) -> Vec<(String, Vec<f64>)> {
    track(s);
    s.console("summon minecraft:minecart 30.5 -60.0 30.5 {Tags:[\"m\"],Motion:[0.25d,0.0d,0.0d]}");
    std::thread::sleep(Duration::from_millis(400));
    let mut out = Vec::new();
    // the rail shapes the carts run on (block states written by agent B's rail logic)
    for x in [34, 35, 39, 40] {
        let y = if x >= 40 { -59 } else { -60 };
        s.console(&format!("execute if block {x} {y} 30 minecraft:rail[shape=ascending_east] run say SHAPE {x} ascending"));
    }
    for step in 0..60 {
        s.console("tick step 1");
        std::thread::sleep(Duration::from_millis(200));
        for key in ["Pos", "Motion"] {
            let r = s.query(&format!("data get entity @e[tag=m,limit=1] {key}"));
            out.push((format!("t{step} {key} {r}"), numbers(&r)));
        }
    }
    out
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn minecart_track_matches_vanilla() {
    let base = run_dir();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25814u16), ("mcrs", 25815)] {
        let dir = tempfile::tempdir_in(&base).unwrap();
        let Some(mut s) = (if name == "vanilla" { Server::vanilla(dir.path(), port) } else { Server::mcrs(dir.path(), port) }) else {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        };
        let _w = Watcher::join(port);
        std::thread::sleep(Duration::from_secs(2));
        let r = minecart_scenario(&mut s);
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let (v, m) = (&results[0], &results[1]);
    let mut mismatches = 0;
    for (a, b) in v.iter().zip(m.iter()) {
        if a.1 != b.1 {
            mismatches += 1;
            if mismatches <= 30 {
                eprintln!("MISMATCH\n  vanilla: {}\n  mcrs:    {}", a.0, b.0);
            }
        }
    }
    eprintln!("{} values compared, {mismatches} mismatches", v.len());
    if std::env::var_os("A2_DEBUG").is_some() {
        for (a, b) in v.iter().zip(m.iter()) {
            eprintln!("{} | {}", a.0, b.0);
        }
    }
    for (label, nums) in v.iter().chain(m.iter()) {
        assert!(!nums.is_empty(), "no value parsed: {label}");
    }
    assert_eq!(mismatches, 0, "minecart trajectories differ from vanilla");
}
