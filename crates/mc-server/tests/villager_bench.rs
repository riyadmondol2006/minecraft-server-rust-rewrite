//! MSPT benchmark (agent A2; opt-in): 200 villagers with job sites and beds on a superflat
//! world (brains: sensors, POI acquisition, schedules, pathfinding), measured with
//! `/tick query` after a warm-up, on mcrs and on the official server with the same script.
//!
//! `cargo test -p mc-server --test villager_bench -- --ignored --nocapture`. Ports 25812/25813.

mod a2_common;

use std::time::Duration;

use a2_common::{Server, Watcher, run_dir};

fn mspt(s: &mut Server) -> f64 {
    s.drain();
    s.console("tick query");
    let l = s.wait_for("Average time per tick", Duration::from_secs(10));
    let i = l.find("Average time per tick: ").unwrap() + "Average time per tick: ".len();
    l[i..].trim_start().split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap().parse().unwrap()
}

fn bench(s: &mut Server, name: &str) -> (f64, f64) {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamerule spawn_wandering_traders false",
        "gamerule max_entity_cramming 0",
        "time set 2000",
        "weather clear",
    ]);
    std::thread::sleep(Duration::from_secs(2));
    let idle = mspt(s);
    // a village: 40 job sites and 40 beds in rows, 200 villagers between them
    let jobs = [
        "minecraft:lectern",
        "minecraft:barrel",
        "minecraft:smoker",
        "minecraft:blast_furnace",
        "minecraft:cartography_table",
        "minecraft:fletching_table",
        "minecraft:grindstone",
        "minecraft:loom",
    ];
    for k in 0..40 {
        let x = -20 + k;
        s.console(&format!("setblock {x} -60 -12 {}", jobs[k as usize % jobs.len()]));
        s.console(&format!("setblock {x} -60 12 minecraft:white_bed[part=foot,facing=south]"));
        s.console(&format!("setblock {x} -60 13 minecraft:white_bed[part=head,facing=south]"));
        std::thread::sleep(Duration::from_millis(20));
    }
    for k in 0..200 {
        let (x, z) = (-20.0 + (k % 40) as f64 + 0.5, -8.0 + (k / 40) as f64 * 3.0 + 0.5);
        s.console(&format!("summon minecraft:villager {x:.1} -60 {z:.1}"));
        if k % 20 == 19 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    // warm up 30 s (job site claiming, pathing), then average the last 100 ticks
    std::thread::sleep(Duration::from_secs(30));
    let busy = mspt(s);
    eprintln!("BENCH {name}: idle {idle:.2} ms/tick, 200 villagers {busy:.2} ms/tick");
    (idle, busy)
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn mspt_200_villagers() {
    let base = run_dir();
    let mut results = Vec::new();
    for (name, port) in [("mcrs", 25812u16), ("vanilla", 25813)] {
        let dir = tempfile::tempdir_in(&base).unwrap();
        let Some(mut s) = (if name == "vanilla" { Server::vanilla(dir.path(), port) } else { Server::mcrs(dir.path(), port) }) else {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        };
        let _w = Watcher::join(port);
        std::thread::sleep(Duration::from_secs(3));
        let r = bench(&mut s, name);
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let (m, v) = (results[0].1, results[1].1);
    eprintln!("BENCH ratio vanilla/mcrs: {:.2}x", v / m.max(0.001));
    assert!(m < 50.0, "mcrs keeps 20 TPS with 200 villagers ({m:.2} ms/tick)");
}
