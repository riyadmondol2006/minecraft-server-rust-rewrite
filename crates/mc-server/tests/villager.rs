//! Villager behaviour against the official 26.3 server (agent A2; opt-in: launches Java and
//! mcrs). `cargo test -p mc-server --test villager -- --ignored --nocapture`
//!
//! Scenarios compare outcomes that do not depend on per-entity random seeds: job-site claiming
//! and profession assignment, bed claiming, the trades of a fixed-seed librarian, gossip/NBT
//! round trips. Ports 25800-25805.

mod a2_common;

use std::time::Duration;

use a2_common::{Server, Watcher, run_dir};

/// Job site + bed claiming: a villager next to a lectern becomes a librarian and remembers the
/// lectern as its job site; with a bed it claims it as home.
fn job_site_scenario(s: &mut Server) -> Vec<(String, String)> {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamerule spawn_wandering_traders false",
        "gamemode creative Watcher",
        "time set 2000",
        "weather clear",
        "setblock 30 -60 30 minecraft:lectern",
        "setblock 36 -60 34 minecraft:white_bed[part=foot,facing=south]",
        "setblock 36 -60 35 minecraft:white_bed[part=head,facing=south]",
        "summon minecraft:villager 33.5 -60.0 30.5 {Tags:[\"v\"],VillagerData:{profession:\"minecraft:none\",level:1,type:\"minecraft:plains\"}}",
    ]);
    // ~25 s of game time
    std::thread::sleep(Duration::from_secs(25));
    let mut out = Vec::new();
    for path in
        ["VillagerData.profession", "Brain.memories.\"minecraft:job_site\".value.pos", "Brain.memories.\"minecraft:home\".value.pos"]
    {
        let r = s.query(&format!("data get entity @e[tag=v,limit=1] {path}"));
        out.push((path.to_owned(), r));
    }
    // offers are generated lazily (WorkAtPoi → shouldRestock → getOffers) from the
    // `trade_set/librarian/level_1` random sequence, seeded by the world seed: deterministic
    let mut offers = "<none>".to_owned();
    for _ in 0..30 {
        offers = s.query("data get entity @e[tag=v,limit=1] Offers.Recipes");
        if offers != "<none>" {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    out.push(("Offers.Recipes".into(), offers));
    out
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn job_site_and_bed_claiming_match_vanilla() {
    let base = run_dir();
    let only_mcrs = std::env::var_os("A2_ONLY_MCRS").is_some();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25800u16), ("mcrs", 25801)] {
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
        let r = job_site_scenario(&mut s);
        for (k, v) in &r {
            eprintln!("{name}: {k} = {v}");
        }
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let last = results.last().unwrap();
    assert!(last[0].1.contains("librarian"), "mcrs villager did not become a librarian: {:?}", last[0]);
    assert!(last[1].1.contains("30") && last[1].1.contains("-60"), "job site memory: {:?}", last[1]);
    assert!(last[2].1.contains("36"), "home memory: {:?}", last[2]);
    if results.len() == 2 {
        assert_eq!(results[0], results[1], "vanilla vs mcrs");
    }
}

/// Golem summoning and village defence: three villagers that slept recently panic at a zombie,
/// summon an iron golem (vanilla `VillagerPanicTrigger` → `spawnGolemIfNeeded(level, t, 3)`),
/// and the golem kills the zombie.
fn golem_scenario(s: &mut Server) -> Vec<(String, String)> {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamerule spawn_wandering_traders false",
        "gamemode creative Watcher",
        "time set 18000",
        "weather clear",
    ]);
    for (i, x) in [30.5, 31.5, 32.5].iter().enumerate() {
        s.console(&format!(
            "summon minecraft:villager {x} -60.0 30.5 {{Tags:[\"v{i}\"],VillagerData:{{profession:\"minecraft:none\",level:1,type:\"minecraft:plains\"}},Brain:{{memories:{{\"minecraft:last_slept\":{{value:99999999L}}}}}}}}"
        ));
        std::thread::sleep(Duration::from_millis(120));
    }
    s.console("summon minecraft:zombie 31.5 -60.0 35.5 {Tags:[\"z\"],NoAI:1b,PersistenceRequired:1b}");
    let mut golem = "<none>".to_owned();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_secs(2));
        golem = s.query("data get entity @e[type=minecraft:iron_golem,limit=1] Health");
        if golem != "<none>" {
            break;
        }
    }
    let mut zombie = "alive".to_owned();
    if golem != "<none>" {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_secs(2));
            if s.query("data get entity @e[tag=z,limit=1] Health") == "<none>" {
                zombie = "dead".into();
                break;
            }
        }
    }
    let golem_present = if golem == "<none>" { "no golem" } else { "golem" };
    let player_created = s.query("data get entity @e[type=minecraft:iron_golem,limit=1] PlayerCreated");
    vec![("golem".into(), golem_present.into()), ("PlayerCreated".into(), player_created), ("zombie".into(), zombie)]
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn villagers_summon_a_golem_that_kills_the_zombie() {
    let base = run_dir();
    let only_mcrs = std::env::var_os("A2_ONLY_MCRS").is_some();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25802u16), ("mcrs", 25803)] {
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
        let r = golem_scenario(&mut s);
        for (k, v) in &r {
            eprintln!("{name}: {k} = {v}");
        }
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let last = results.last().unwrap();
    assert_eq!(last[0].1, "golem", "mcrs villagers did not summon a golem");
    assert_eq!(last[2].1, "dead", "the golem did not kill the zombie in mcrs");
    if results.len() == 2 {
        assert_eq!(results[0], results[1], "vanilla vs mcrs");
    }
}

/// Infection and cure: on hard difficulty a zombie that kills a (NoAI) librarian turns it into a
/// zombie villager keeping its villager data; a zombie villager whose cure is about to finish
/// (`ConversionTime`) becomes a villager again with nausea.
fn zombie_villager_scenario(s: &mut Server) -> Vec<(String, String)> {
    s.script(&[
        "gamerule spawn_mobs false",
        "gamerule spawn_wandering_traders false",
        "gamemode creative Watcher",
        "difficulty hard",
        "time set 18000",
        "weather clear",
        "summon minecraft:villager 30.5 -60.0 30.5 {Tags:[\"lib\"],NoAI:1b,VillagerData:{profession:\"minecraft:librarian\",level:2,type:\"minecraft:taiga\"},Xp:12}",
        "summon minecraft:zombie 33.5 -60.0 30.5 {Tags:[\"z\"],PersistenceRequired:1b}",
        "summon minecraft:zombie_villager 40.5 -60.0 40.5 {Tags:[\"cure\"],NoAI:1b,PersistenceRequired:1b,ConversionTime:40,VillagerData:{profession:\"minecraft:farmer\",level:3,type:\"minecraft:desert\"},Xp:70}",
    ]);
    let mut out = Vec::new();
    let mut zv = "<none>".to_owned();
    for _ in 0..30 {
        std::thread::sleep(Duration::from_secs(1));
        zv = s.query("data get entity @e[type=minecraft:zombie_villager,tag=lib,limit=1] VillagerData");
        if zv != "<none>" {
            break;
        }
    }
    out.push(("infected VillagerData".into(), zv));
    out.push(("infected Xp".into(), s.query("data get entity @e[type=minecraft:zombie_villager,tag=lib,limit=1] Xp")));
    out.push(("librarian left".into(), s.query("data get entity @e[type=minecraft:villager,tag=lib,limit=1] Health")));
    out.push(("cured VillagerData".into(), s.query("data get entity @e[type=minecraft:villager,tag=cure,limit=1] VillagerData")));
    out.push(("cured Xp".into(), s.query("data get entity @e[type=minecraft:villager,tag=cure,limit=1] Xp")));
    out.push(("cured nausea".into(), s.query("data get entity @e[type=minecraft:villager,tag=cure,limit=1] active_effects[0].id")));
    out
}

#[test]
#[ignore = "launches the official server and mcrs; run with --ignored"]
fn zombie_villager_infection_and_cure_match_vanilla() {
    let base = run_dir();
    let only_mcrs = std::env::var_os("A2_ONLY_MCRS").is_some();
    let mut results = Vec::new();
    for (name, port) in [("vanilla", 25804u16), ("mcrs", 25805)] {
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
        let r = zombie_villager_scenario(&mut s);
        for (k, v) in &r {
            eprintln!("{name}: {k} = {v}");
        }
        let problems = s.problems();
        s.stop();
        assert!(problems.is_empty(), "{name} logged problems: {problems:#?}");
        results.push(r);
    }
    let last = results.last().unwrap();
    assert!(last[0].1.contains("librarian"), "mcrs: the librarian was not infected: {:?}", last[0]);
    assert!(last[3].1.contains("farmer"), "mcrs: the zombie villager was not cured: {:?}", last[3]);
    if results.len() == 2 {
        assert_eq!(results[0], results[1], "vanilla vs mcrs");
    }
}
