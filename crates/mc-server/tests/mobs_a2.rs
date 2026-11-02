//! Agent A2's mobs against the official 26.3 server (opt-in: launches Java and mcrs).
//! `cargo test -p mc-server --test mobs_a2 -- --ignored --nocapture`
//!
//! Compared outcomes are the deterministic parts (sizes, attributes, inherited state, split
//! children); random counts are checked against vanilla's range. Ports 25806-25809.

mod a2_common;

use std::time::Duration;

use a2_common::{Server, Watcher, numbers, run_dir};

fn cube_scenario(s: &mut Server) -> Vec<(String, String)> {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamemode creative Watcher",
        "time set 6000",
        "weather clear",
        "summon minecraft:slime 30.5 -60.0 30.5 {Size:3,NoAI:1b,Tags:[\"s\"],PersistenceRequired:1b}",
        "summon minecraft:magma_cube 40.5 -60.0 30.5 {Size:3,NoAI:1b,Tags:[\"m\"],PersistenceRequired:1b}",
    ]);
    std::thread::sleep(Duration::from_millis(500));
    let mut out = Vec::new();
    for (tag, path) in [
        ("s", "Health"),
        ("s", "Size"),
        ("s", "attributes[{id:\"minecraft:max_health\"}].base"),
        ("s", "attributes[{id:\"minecraft:movement_speed\"}].base"),
        ("s", "attributes[{id:\"minecraft:attack_damage\"}].base"),
        ("m", "Health"),
        ("m", "attributes[{id:\"minecraft:armor\"}].base"),
        ("m", "attributes[{id:\"minecraft:attack_damage\"}].base"),
    ] {
        out.push((format!("{tag} {path}"), s.query(&format!("data get entity @e[tag={tag},limit=1] {path}"))));
    }
    // kill the big slime: 2..4 children of size 2 inherit NoAI and tags
    s.console("kill @e[tag=s,limit=1]");
    std::thread::sleep(Duration::from_secs(3));
    let mut sizes = Vec::new();
    for i in 0..5 {
        let r = s.query("data get entity @e[type=minecraft:slime,tag=s,limit=1,sort=nearest,x=30.5,y=-60,z=30.5] Size");
        if r == "<none>" {
            break;
        }
        sizes.push(r.clone());
        let health = s.query("data get entity @e[type=minecraft:slime,tag=s,limit=1,sort=nearest,x=30.5,y=-60,z=30.5] Health");
        let noai = s.query("data get entity @e[type=minecraft:slime,tag=s,limit=1,sort=nearest,x=30.5,y=-60,z=30.5] NoAI");
        out.push((format!("child {i} size/health/noai"), format!("{r} {health} {noai}")));
        s.console("tag @e[type=minecraft:slime,tag=s,limit=1,sort=nearest,x=30.5,y=-60,z=30.5] remove s");
        std::thread::sleep(Duration::from_millis(150));
    }
    out.push(("children".into(), sizes.len().to_string()));
    out
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn cube_mob_sizes_and_splitting_match_vanilla() {
    let base = run_dir();
    let only_mcrs = std::env::var_os("A2_ONLY_MCRS").is_some();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25806u16), ("mcrs", 25807)] {
        if only_mcrs && name == "vanilla" {
            continue;
        }
        let dir = tempfile::tempdir_in(&base).unwrap();
        let Some(mut s) = (if name == "vanilla" { Server::vanilla(dir.path(), port) } else { Server::mcrs(dir.path(), port) }) else {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        };
        let _w = Watcher::join(port);
        std::thread::sleep(Duration::from_secs(2));
        let r = cube_scenario(&mut s);
        for (k, v) in &r {
            eprintln!("{name}: {k} = {v}");
        }
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    for r in &results {
        let n: usize = r.last().unwrap().1.parse().unwrap();
        assert!((2..=4).contains(&n), "split count {n} outside vanilla's 2..=4");
        for (k, v) in r.iter().filter(|(k, _)| k.starts_with("child ")) {
            assert_eq!(numbers(v.split(' ').next().unwrap()), vec![1.0], "{k}: child Size");
        }
    }
    if results.len() == 2 {
        // everything before the children list is deterministic
        let fixed = |r: &Vec<(String, String)>| r.iter().take(8).cloned().collect::<Vec<_>>();
        assert_eq!(fixed(&results[0]), fixed(&results[1]), "vanilla vs mcrs");
        let child = |r: &Vec<(String, String)>| r.iter().find(|(k, _)| k == "child 0 size/health/noai").map(|x| x.1.clone());
        assert_eq!(child(&results[0]), child(&results[1]), "first child state");
    }
}

fn enderman_scenario(s: &mut Server) -> Vec<(String, String)> {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamemode creative Watcher",
        "time set 18000",
        "weather clear",
        // a NoAI enderman hit by an arrow teleports away unhurt (projectiles never damage it)
        "summon minecraft:enderman 30.5 -60.0 30.5 {NoAI:1b,Tags:[\"a\"],PersistenceRequired:1b}",
        // carried block round trip
        "summon minecraft:enderman 50.5 -60.0 50.5 {NoAI:1b,Tags:[\"c\"],PersistenceRequired:1b,carriedBlockState:{id:\"minecraft:grass_block\",properties:{snowy:\"true\"}}}",
        // water-sensitive: an enderman in water takes drown damage and teleports
        "fill 40 -61 40 42 -59 42 minecraft:water",
        "summon minecraft:enderman 41.5 -61.0 41.5 {NoAI:1b,Tags:[\"w\"],PersistenceRequired:1b}",
    ]);
    std::thread::sleep(Duration::from_millis(400));
    s.console("summon minecraft:arrow 30.5 -59.0 26.5 {Motion:[0.0d,0.0d,1.5d]}");
    std::thread::sleep(Duration::from_secs(3));
    let mut out = Vec::new();
    let a_pos = numbers(&s.query("data get entity @e[tag=a,limit=1] Pos"));
    let moved = ((a_pos[0] - 30.5).powi(2) + (a_pos[2] - 30.5).powi(2)).sqrt() > 1.0;
    out.push(("arrowed enderman moved".into(), moved.to_string()));
    // projectiles never hurt endermen (an arrow would deal ≥ 3); vanilla occasionally shows 1
    // point of unexplained damage here (see docs/STATUS.md), so only "no arrow damage" is compared
    let a_health = numbers(&s.query("data get entity @e[tag=a,limit=1] Health"));
    out.push(("arrowed enderman not hit by the arrow".into(), (a_health[0] >= 39.0).to_string()));
    out.push(("carried".into(), s.query("data get entity @e[tag=c,limit=1] carriedBlockState")));
    let w_health = numbers(&s.query("data get entity @e[tag=w,limit=1] Health"));
    let w_pos = numbers(&s.query("data get entity @e[tag=w,limit=1] Pos"));
    let w_moved = ((w_pos[0] - 41.5).powi(2) + (w_pos[2] - 41.5).powi(2)).sqrt() > 1.0;
    out.push(("water enderman hurt".into(), (w_health[0] < 40.0).to_string()));
    out.push(("water enderman moved".into(), w_moved.to_string()));
    out
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn enderman_teleports_match_vanilla() {
    let base = run_dir();
    let only_mcrs = std::env::var_os("A2_ONLY_MCRS").is_some();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25808u16), ("mcrs", 25809)] {
        if only_mcrs && name == "vanilla" {
            continue;
        }
        let dir = tempfile::tempdir_in(&base).unwrap();
        let Some(mut s) = (if name == "vanilla" { Server::vanilla(dir.path(), port) } else { Server::mcrs(dir.path(), port) }) else {
            eprintln!("skipping: put the official server.jar at the repository root");
            return;
        };
        let _w = Watcher::join(port);
        std::thread::sleep(Duration::from_secs(2));
        let r = enderman_scenario(&mut s);
        for (k, v) in &r {
            eprintln!("{name}: {k} = {v}");
        }
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let last = results.last().unwrap();
    assert_eq!(last[0].1, "true", "the arrowed enderman did not teleport");
    assert_eq!(last[1].1, "true", "projectiles must not hurt endermen");
    if results.len() == 2 {
        assert_eq!(results[0], results[1], "vanilla vs mcrs");
    }
}

/// Diagnostic: run `A2_PROBE` (commands separated by `;`; `?cmd` = print the query answer) on
/// the official server (`A2_PROBE_MCRS=1`: on mcrs).
#[test]
#[ignore = "diagnostic; launches a server"]
fn a2_probe() {
    let Ok(script) = std::env::var("A2_PROBE") else { return };
    let base = run_dir();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let mcrs = std::env::var_os("A2_PROBE_MCRS").is_some();
    let Some(mut s) = (if mcrs { Server::mcrs(dir.path(), 25819) } else { Server::vanilla(dir.path(), 25819) }) else { return };
    let _w = Watcher::join(25819);
    std::thread::sleep(Duration::from_secs(2));
    for c in script.split(';').map(str::trim).filter(|c| !c.is_empty()) {
        if let Some(q) = c.strip_prefix('?') {
            eprintln!("PROBE {q} => {}", s.query(q));
        } else if let Some(ms) = c.strip_prefix("sleep ") {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap_or(1000)));
        } else {
            s.console(c);
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    s.stop();
}
