//! Tick-stepped differential of hoppers, droppers and dispensers (gameplay leftovers): the same
//! console setup on the official 26.3 server and on mcrs under `/tick freeze`, then
//! `/tick step 1` at a time; after every step the `Items` (and hopper `TransferCooldown`) of
//! every container and the state of watched blocks are compared. Opt-in:
//!
//! `cargo test -p mc-server --test container_diff -- --ignored --nocapture --test-threads=1`
//!
//! Ports 25904-25905, temp worlds in `run/gameplay-leftovers/`.

#[path = "a2_common/mod.rs"]
mod a2_common;

use std::path::Path;
use std::time::Duration;

use a2_common::{Server, Watcher};

fn start(vanilla: bool, port: u16) -> Option<(Server, Watcher)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-leftovers").join(if vanilla {
        "containers-vanilla"
    } else {
        "containers-mcrs"
    });
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = if vanilla { Server::vanilla(&dir, port)? } else { Server::mcrs(&dir, port)? };
    s.script(&[
        "gamerule spawn_mobs false",
        "gamerule advance_time false",
        "gamerule advance_weather false",
        "gamerule random_tick_speed 0",
    ]);
    let w = Watcher::join(port);
    std::thread::sleep(Duration::from_secs(3));
    s.script(&["tick freeze"]);
    Some((s, w))
}

const Y: i32 = -60;

/// The scenario: containers at x 0..16, z 2..8 next to the spawn.
fn setup() -> Vec<String> {
    let y = Y;
    let mut v = Vec::new();
    let mut c = |s: String| v.push(s);
    // 1. chest → hopper (down) → hopper (east) → chest
    c(format!(
        "setblock 0 {} 4 minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:cobblestone\",count:20}},{{Slot:5b,id:\"minecraft:dirt\",count:3}}]}}",
        y + 2
    ));
    c(format!("setblock 0 {} 4 minecraft:hopper[facing=down]", y + 1));
    c(format!("setblock 0 {y} 4 minecraft:hopper[facing=east]"));
    c(format!("setblock 1 {y} 4 minecraft:chest"));
    // 2. furnace: input from above, fuel from the side, output pulled from below
    c(format!("setblock 4 {} 4 minecraft:hopper[facing=down]{{Items:[{{Slot:0b,id:\"minecraft:raw_iron\",count:3}}]}}", y + 2));
    c(format!("setblock 4 {} 4 minecraft:furnace[facing=south]", y + 1));
    c(format!("setblock 5 {} 4 minecraft:hopper[facing=west]{{Items:[{{Slot:0b,id:\"minecraft:coal\",count:2}}]}}", y + 1));
    c(format!("setblock 4 {y} 4 minecraft:hopper[facing=down]"));
    c(format!("setblock 4 {} 4 minecraft:barrel", y - 1));
    // 3. brewing stand: reagent from above, fuel from the side, bottles from the other side
    c(format!("setblock 8 {} 4 minecraft:hopper[facing=down]{{Items:[{{Slot:0b,id:\"minecraft:nether_wart\",count:2}}]}}", y + 2));
    c(format!("setblock 8 {} 4 minecraft:brewing_stand", y + 1));
    c(format!(
        "setblock 9 {} 4 minecraft:hopper[facing=west]{{Items:[{{Slot:0b,id:\"minecraft:blaze_powder\",count:1}},{{Slot:1b,id:\"minecraft:dirt\",count:1}}]}}",
        y + 1
    ));
    c(format!("setblock 7 {} 4 minecraft:hopper[facing=east]{{Items:[{{Slot:0b,id:\"minecraft:glass_bottle\",count:2}}]}}", y + 1));
    // 4. dropper into a hopper (triggered later), dispenser with a water bucket
    c(format!("setblock 12 {y} 4 minecraft:dropper[facing=east]{{Items:[{{Slot:4b,id:\"minecraft:gold_ingot\",count:5}}]}}"));
    c(format!("setblock 13 {y} 4 minecraft:hopper[facing=down]"));
    c(format!("setblock 12 {y} 6 minecraft:dispenser[facing=east]{{Items:[{{Slot:2b,id:\"minecraft:water_bucket\",count:1}}]}}"));
    // 5. double chest above a hopper; a hopper pointing into a full chest
    c(format!("setblock 0 {} 8 minecraft:chest[type=right,facing=north]{{Items:[{{Slot:26b,id:\"minecraft:sand\",count:2}}]}}", y + 1));
    c(format!("setblock 1 {} 8 minecraft:chest[type=left,facing=north]{{Items:[{{Slot:0b,id:\"minecraft:gravel\",count:2}}]}}", y + 1));
    c(format!("setblock 0 {y} 8 minecraft:hopper[facing=south]"));
    c(format!("setblock 0 {y} 9 minecraft:hopper[facing=down]"));
    // 6. crafters facing east into chests: 2x2 planks → crafting table; cake (milk buckets
    //    leave empty buckets behind)
    let planks = |s: u8| format!("{{Slot:{s}b,id:\"minecraft:oak_planks\",count:2}}");
    c(format!(
        "setblock 16 {y} 4 minecraft:crafter[orientation=east_up]{{Items:[{},{},{},{}]}}",
        planks(0),
        planks(1),
        planks(3),
        planks(4)
    ));
    c(format!("setblock 17 {y} 4 minecraft:chest"));
    let it = |s: u8, id: &str| format!("{{Slot:{s}b,id:\"minecraft:{id}\",count:1}}");
    let cake = [
        it(0, "milk_bucket"),
        it(1, "milk_bucket"),
        it(2, "milk_bucket"),
        it(3, "sugar"),
        it(4, "egg"),
        it(5, "sugar"),
        it(6, "wheat"),
        it(7, "wheat"),
        it(8, "wheat"),
    ]
    .join(",");
    c(format!("setblock 16 {y} 6 minecraft:crafter[orientation=east_up]{{Items:[{cake}]}}"));
    c(format!("setblock 17 {y} 6 minecraft:chest"));
    v
}

/// Containers whose `Items` are compared after every tick.
fn containers() -> Vec<(i32, i32, i32)> {
    let y = Y;
    vec![
        (0, y + 2, 4),
        (0, y + 1, 4),
        (0, y, 4),
        (1, y, 4),
        (4, y + 2, 4),
        (4, y + 1, 4),
        (5, y + 1, 4),
        (4, y, 4),
        (4, y - 1, 4),
        (8, y + 2, 4),
        (8, y + 1, 4),
        (9, y + 1, 4),
        (7, y + 1, 4),
        (12, y, 4),
        (13, y, 4),
        (12, y, 6),
        (0, y + 1, 8),
        (1, y + 1, 8),
        (0, y, 8),
        (0, y, 9),
        (16, y, 4),
        (17, y, 4),
        (16, y, 6),
        (17, y, 6),
    ]
}

fn snapshot(s: &mut Server, t: i32) -> Vec<String> {
    let mut out = Vec::new();
    for (x, y, z) in containers() {
        let items = s.query(&format!("data get block {x} {y} {z} Items"));
        out.push(format!("t{t} {x} {y} {z} Items {items}"));
    }
    for (x, y, z) in [(0, Y + 1, 4), (0, Y, 4), (4, Y + 2, 4), (4, Y, 4), (13, Y, 4), (0, Y, 8)] {
        let c = s.query(&format!("data get block {x} {y} {z} TransferCooldown"));
        out.push(format!("t{t} {x} {y} {z} TransferCooldown {c}"));
    }
    for (x, y, z) in [(16, Y, 4), (16, Y, 6)] {
        for key in ["crafting_ticks_remaining", "triggered"] {
            let c = s.query(&format!("data get block {x} {y} {z} {key}"));
            out.push(format!("t{t} {x} {y} {z} {key} {c}"));
        }
    }
    out
}

#[test]
#[ignore = "launches the official server and mcrs"]
fn containers_match_vanilla() {
    if a2_common::vanilla_jar().is_none() {
        eprintln!("skipping: server.jar missing");
        return;
    }
    let (mut v, _wv) = start(true, 25904).expect("vanilla");
    let (mut m, _wm) = start(false, 25905).expect("mcrs");
    for c in setup() {
        v.console(&c);
        m.console(&c);
        std::thread::sleep(Duration::from_millis(60));
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut mismatches = Vec::new();
    let steps = 60;
    let mut last = Vec::new();
    let mut distinct = std::collections::HashSet::new();
    for t in 0..=steps {
        if t == 20 {
            // trigger the dropper, the dispenser and the crafters (they fire 4 ticks later)
            for s in [&mut v, &mut m] {
                s.console(&format!("setblock 11 {} 4 minecraft:redstone_block", Y));
                s.console(&format!("setblock 11 {} 6 minecraft:redstone_block", Y));
                s.console(&format!("setblock 15 {} 4 minecraft:redstone_block", Y));
                s.console(&format!("setblock 15 {} 6 minecraft:redstone_block", Y));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        if t == 35 || t == 45 {
            // release, then re-trigger the crafters: the second craft of the planks
            let b = if t == 35 { "minecraft:air" } else { "minecraft:redstone_block" };
            for s in [&mut v, &mut m] {
                s.console(&format!("setblock 15 {} 4 {b}", Y));
                s.console(&format!("setblock 15 {} 6 {b}", Y));
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let a = snapshot(&mut v, t);
        let b = snapshot(&mut m, t);
        for (x, y) in a.iter().zip(b.iter()) {
            if x != y {
                mismatches.push(format!("vanilla {x}\n   mcrs {y}"));
            }
            // the value part (after the tick label) — counts how much actually changed over time
            distinct.insert(x.split_once(' ').map(|(_, r)| r.to_owned()).unwrap_or_default());
        }
        last = a;
        if t < steps {
            v.console("tick step 1");
            m.console("tick step 1");
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    // the dispenser's water and the final world state
    let water_v = v.query(&format!("execute if block 13 {} 6 minecraft:water run data get block 12 {} 6 Items", Y, Y));
    let water_m = m.query(&format!("execute if block 13 {} 6 minecraft:water run data get block 12 {} 6 Items", Y, Y));
    if water_v != water_m {
        mismatches.push(format!("dispensed water: vanilla {water_v} / mcrs {water_m}"));
    }
    for l in &last {
        eprintln!("final {l}");
    }
    // guard against a vacuous pass: items must really have moved (many distinct states seen)
    let filled = last.iter().filter(|l| l.contains("count:")).count();
    eprintln!("{} distinct container states over {steps} ticks, {filled} non-empty containers at the end", distinct.len());
    assert!(distinct.len() > 40 && filled >= 8, "the scenario did not exercise the containers");
    let problems = m.problems();
    v.stop();
    m.stop();
    assert!(problems.is_empty(), "mcrs problems: {problems:?}");
    for x in mismatches.iter().take(40) {
        eprintln!("{x}");
    }
    assert!(mismatches.is_empty(), "{} mismatches", mismatches.len());
}
