//! Differential tick-stepped test of thrown projectiles against the official 26.3 server
//! (gameplay leftovers 2; opt-in: launches Java).
//! `cargo test -p mc-server --test projectile_diff -- --ignored --nocapture --test-threads=1`
//!
//! Both servers get the same superflat world, a watcher client, frozen ticks and the same console
//! script: snowballs (air, into water, into a NoAI zombie), an ownerless ender pearl, an egg, an
//! experience bottle, splash potions (slowness / harming next to NoAI cows) and a lingering potion
//! (poison cloud next to a cow) summoned with fixed motion (NBT summons: no random draws in
//! flight). After every `tick step 1` the projectiles' `Pos` / `Motion` are read back with
//! `data get`; at the end the cows' effects / health and the cloud are compared. Values that use
//! per-entity random seeds (egg chickens, experience orb counts) are not compared.
//! Ports 25920-25921, temp worlds in `run/gameplay-l2/`.

#[path = "a2_common/mod.rs"]
mod common;

use std::path::Path;
use std::time::Duration;

use common::{Server, Watcher, numbers};

fn run_dir() -> std::path::PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-l2");
    std::fs::create_dir_all(&base).unwrap();
    base
}

const SETUP: &[&str] = &[
    "gamerule spawn_mobs false",
    "gamemode creative Watcher",
    // players join at a random column within respawn_radius: pin the watcher so every scene
    // chunk is entity-ticking on both servers
    "tp Watcher 50 -50 50",
    "time set 18000",
    "weather clear",
    "tick freeze",
    // a water pool in the grass layer (frozen: no flow)
    "fill 40 -61 28 46 -61 34 minecraft:water",
    // targets
    "summon minecraft:zombie 70.5 -60.0 30.5 {NoAI:1b,Tags:[\"z\"]}",
    "summon minecraft:cow 50.5 -60.0 30.5 {NoAI:1b,Tags:[\"cow1\"]}",
    "summon minecraft:cow 56.5 -60.0 30.5 {NoAI:1b,Tags:[\"cow2\"]}",
    "summon minecraft:cow 62.5 -60.0 36.5 {NoAI:1b,Tags:[\"cow3\"]}",
    // the owner of the returning trident
    "summon minecraft:zombie 80.5 -60.0 44.5 {NoAI:1b,Tags:[\"z2\"],UUID:[I;11,22,33,44]}",
];

const PROJECTILES: &[&str] = &[
    // a snowball in the air, landing on the grass
    "summon minecraft:snowball 30.5 -55.0 30.5 {Tags:[\"a\"],Motion:[0.4d,0.3d,0.1d]}",
    // a snowball dropping into the water pool (inertia 0.8 in water), resting on the dirt
    "summon minecraft:snowball 41.5 -58.0 30.5 {Tags:[\"b\"],Motion:[0.1d,-0.2d,0.05d]}",
    // an ownerless ender pearl (discarded on impact)
    "summon minecraft:ender_pearl 30.5 -55.0 36.5 {Tags:[\"c\"],Motion:[0.2d,0.5d,-0.1d]}",
    // an egg
    // (far from the other paths: a hatched chicken would be a target)
    "summon minecraft:egg 36.5 -55.0 70.5 {Tags:[\"d\"],Motion:[0.1d,0.2d,0.3d]}",
    // an experience bottle (gravity 0.07)
    "summon minecraft:experience_bottle 36.5 -55.0 36.5 {Tags:[\"e\"],Motion:[0.0d,0.3d,0.0d]}",
    // a snowball hitting the NoAI zombie from the side (knockback from a 0-damage hit)
    "summon minecraft:snowball 67.5 -59.0 30.5 {Tags:[\"f\"],Motion:[0.6d,0.05d,0.0d]}",
    // splash slowness landing 2.3 blocks from cow1
    "summon minecraft:splash_potion 52.8 -57.0 30.5 {Tags:[\"g\"],Motion:[0.0d,-0.1d,0.0d],Item:{id:\"minecraft:splash_potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:slowness\"}}}}",
    // splash harming landing 1.6 blocks from cow2
    "summon minecraft:splash_potion 58.1 -57.0 30.5 {Tags:[\"h\"],Motion:[0.0d,-0.1d,0.0d],Item:{id:\"minecraft:splash_potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:harming\"}}}}",
    // a thrown trident (water inertia 0.99 unused here) sticking in the ground
    "summon minecraft:trident 30.5 -55.0 42.5 {Tags:[\"j\"],Motion:[0.5d,0.3d,0.0d],pickup:1b}",
    // a loyalty III trident that already dealt damage returning to its zombie owner
    "summon minecraft:trident 86.5 -58.0 44.5 {Tags:[\"k\"],DealtDamage:1b,Owner:[I;11,22,33,44],item:{id:\"minecraft:trident\",count:1,components:{\"minecraft:enchantments\":{\"minecraft:loyalty\":3}}}}",
    // lingering poison next to cow3
    "summon minecraft:lingering_potion 63.7 -57.0 36.5 {Tags:[\"i\"],Motion:[0.0d,-0.1d,0.0d],Item:{id:\"minecraft:lingering_potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:poison\"}}}}",
];

const TRACKED: &[&str] = &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"];

fn scenario(s: &mut Server) -> Vec<(String, Vec<f64>)> {
    s.script(&SETUP[..4]);
    // let the watcher's new area load before the fill (it fails on unloaded chunks)
    std::thread::sleep(Duration::from_millis(2500));
    s.script(&SETUP[4..]);
    std::thread::sleep(Duration::from_millis(400));
    s.drain();
    s.console("execute if block 43 -61 31 minecraft:water");
    let pool = s.wait_for("Test ", Duration::from_secs(10));
    assert!(pool.contains("passed"), "{}: the water pool was not placed: {pool}", s.name);
    s.script(PROJECTILES);
    std::thread::sleep(Duration::from_millis(400));
    let mut out = Vec::new();
    let mut gone: Vec<&str> = Vec::new();
    for step in 0..45 {
        s.console("tick step 1");
        std::thread::sleep(Duration::from_millis(220));
        for &tag in TRACKED {
            if gone.contains(&tag) {
                continue;
            }
            for key in ["Pos", "Motion"] {
                let r = s.query(&format!("data get entity @e[tag={tag},limit=1] {key}"));
                if r == "<none>" {
                    gone.push(tag);
                    out.push((format!("t{step} {tag} gone"), vec![-1.0]));
                    break;
                }
                out.push((format!("t{step} {tag} {key} {r}"), numbers(&r)));
            }
        }
        // the zombie hit by snowball f
        for key in ["Motion", "Health", "HurtTime"] {
            let r = s.query(&format!("data get entity @e[tag=z,limit=1] {key}"));
            out.push((format!("t{step} z {key} {r}"), numbers(&r)));
        }
        // the lingering cloud
        let r = s.query("data get entity @e[type=minecraft:area_effect_cloud,limit=1] Radius");
        out.push((format!("t{step} cloud Radius {r}"), numbers(&r)));
    }
    for (tag, path) in [
        ("cow1", "active_effects[0].id"),
        ("cow1", "active_effects[0].duration"),
        ("cow1", "active_effects[0].amplifier"),
        ("cow2", "Health"),
        ("cow2", "HurtTime"),
        ("cow3", "active_effects[0].duration"),
        ("cow3", "active_effects[0].amplifier"),
        ("cow3", "Health"),
    ] {
        let r = s.query(&format!("data get entity @e[tag={tag},limit=1] {path}"));
        let nums = if path.ends_with(".id") { vec![(r.contains("slowness") as i32) as f64] } else { numbers(&r) };
        out.push((format!("end {tag} {path} {r}"), nums));
    }
    for key in ["Duration", "WaitTime", "RadiusOnUse", "RadiusPerTick", "Age"] {
        let r = s.query(&format!("data get entity @e[type=minecraft:area_effect_cloud,limit=1] {key}"));
        out.push((format!("end cloud {key} {r}"), numbers(&r)));
    }
    out
}

/// The label without the value (`t3 a Pos`), used to pair the answers of both servers.
fn key(label: &str) -> String {
    label.split_whitespace().take(3).collect::<Vec<_>>().join(" ")
}

/// Compare answers by label; a value one server has and the other lacks is a mismatch.
fn compare(v: &[(String, Vec<f64>)], m: &[(String, Vec<f64>)]) -> usize {
    let mut mismatches = 0;
    let mm: std::collections::HashMap<String, &(String, Vec<f64>)> = m.iter().map(|x| (key(&x.0), x)).collect();
    let vm: std::collections::HashMap<String, &(String, Vec<f64>)> = v.iter().map(|x| (key(&x.0), x)).collect();
    for a in v {
        match mm.get(&key(&a.0)) {
            Some(b) if b.1 == a.1 => {}
            other => {
                mismatches += 1;
                if mismatches <= 60 {
                    eprintln!("MISMATCH\n  vanilla: {}\n  mcrs:    {}", a.0, other.map(|b| b.0.as_str()).unwrap_or("<missing>"));
                }
            }
        }
    }
    for b in m {
        if !vm.contains_key(&key(&b.0)) {
            mismatches += 1;
            if mismatches <= 60 {
                eprintln!("MISMATCH (only mcrs): {}", b.0);
            }
        }
    }
    if std::env::var_os("PROJ_DUMP").is_some() {
        for a in v {
            eprintln!("V {}", a.0);
        }
        for b in m {
            eprintln!("M {}", b.0);
        }
    }
    mismatches
}

#[test]
#[ignore = "launches the official server (Java); run with --ignored"]
fn thrown_projectiles_match_vanilla() {
    let base = run_dir();
    let vdir = tempfile::tempdir_in(&base).unwrap();
    let mdir = tempfile::tempdir_in(&base).unwrap();
    let Some(mut vanilla) = Server::vanilla(vdir.path(), 25920) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let mut mcrs = Server::mcrs(mdir.path(), 25921).unwrap();
    let _wv = Watcher::join(25920);
    let _wm = Watcher::join(25921);
    std::thread::sleep(Duration::from_secs(3));
    let v = scenario(&mut vanilla);
    let m = scenario(&mut mcrs);
    let mismatches = compare(&v, &m);
    eprintln!("{} values compared, {mismatches} mismatches", v.len());
    // the scenario did something in vanilla: the slowness potion reached cow1, the cloud exists
    assert!(v.iter().any(|(l, n)| l.starts_with("end cow1 active_effects[0].id") && n == &vec![1.0]), "vanilla cow1 got slowness");
    let problems = mcrs.problems();
    vanilla.stop();
    mcrs.stop();
    assert!(problems.is_empty(), "mcrs errors: {problems:?}");
    assert_eq!(mismatches, 0, "thrown projectiles differ from vanilla");
}

// ---- player throws (protocol client) ----------------------------------------------------------

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play;
use mc_protocol::types::Hand;

struct Thrower {
    srv: Server,
    c: Client,
    log: SessionLog,
    seq: i32,
}

impl Thrower {
    fn start(vanilla: bool, port: u16, dir: &Path) -> Option<Thrower> {
        let mut srv = if vanilla { Server::vanilla(dir, port)? } else { Server::mcrs(dir, port)? };
        srv.script(&["gamerule spawn_mobs false", "gamerule advance_time false", "time set 6000", "weather clear"]);
        let mut log = SessionLog::default();
        let c = Client::join("127.0.0.1", port, "Thrower", &mut log).expect("join");
        let mut t = Thrower { srv, c, log, seq: 0 };
        t.pump(1500);
        Some(t)
    }
    fn pump(&mut self, ms: u64) {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            let _ = self.c.play_for(Duration::from_millis(50), &mut self.log);
            let _ = self.c.send(&play::ClientTickEnd {});
            self.log.packets.clear();
        }
    }
    fn console(&mut self, cmds: &[&str]) {
        self.srv.script(cmds);
        self.pump(300);
    }
    fn use_item(&mut self, yaw: f32, pitch: f32) {
        self.seq += 1;
        let _ = self.c.send(&play::UseItem { hand: Hand::Main, sequence: self.seq, y_rot: yaw, x_rot: pitch });
        self.pump(1500);
    }
    fn state(&mut self) -> (f64, f64, i32) {
        let health = numbers(&self.srv.query("data get entity Thrower Health")).first().copied().unwrap_or(-1.0);
        let y = numbers(&self.srv.query("data get entity Thrower Pos")).get(1).copied().unwrap_or(0.0);
        let held = self.srv.query("data get entity Thrower SelectedItem.count");
        (health, y, numbers(&held).first().map(|v| *v as i32).unwrap_or(0))
    }
}

/// Script: ender pearl straight down (teleport to the pearl, 5 damage, one pearl used), then a
/// splash potion of healing at the thrower's feet (back to 19 health), then a snowball (one
/// used, no damage).
fn throws(t: &mut Thrower) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    t.console(&["gamemode survival Thrower", "tp Thrower 20.5 -60 20.5 0 90", "clear Thrower", "give Thrower minecraft:ender_pearl 2"]);
    let _ = t.c.send(&play::SetCarriedItem { slot: 0 });
    t.pump(300);
    t.use_item(0.0, 90.0);
    let (h, y, n) = t.state();
    out.push(("pearl health".into(), h));
    // the landing tick (and so the old position) depends on the random throw spread
    out.push(("pearl y within 2 blocks".into(), ((y + 59.0).abs() <= 2.0) as i32 as f64));
    out.push(("pearls left".into(), n as f64));
    t.console(&["clear Thrower", "give Thrower minecraft:splash_potion[minecraft:potion_contents={potion:\"minecraft:healing\"}] 1"]);
    t.use_item(0.0, 90.0);
    let (h, _, n) = t.state();
    out.push(("healing health".into(), h));
    out.push(("potions left".into(), n as f64));
    t.console(&["clear Thrower", "give Thrower minecraft:snowball 16"]);
    t.use_item(0.0, -10.0);
    let (h, _, n) = t.state();
    out.push(("snowball health".into(), h));
    out.push(("snowballs left".into(), n as f64));
    // crossbow with multishot: charge (1.25 s), release, fire three arrows for one
    t.console(&[
        "kill @e[type=minecraft:arrow]",
        "clear Thrower",
        "give Thrower minecraft:crossbow[minecraft:enchantments={\"minecraft:multishot\":1}] 1",
        "give Thrower minecraft:arrow 2",
    ]);
    let _ = t.c.send(&play::SetCarriedItem { slot: 0 });
    t.pump(200);
    t.use_item(0.0, -30.0);
    // RELEASE_USE_ITEM (26.3 action ids: … DROP_ITEM 5, RELEASE_USE_ITEM 6, SWAP 7)
    let _ = t.c.send(&play::PlayerAction { action: 6, pos: mc_protocol::types::BlockPos::new(0, 0, 0), direction: 0, sequence: 0 });
    t.pump(300);
    let charged = t.srv.query("data get entity Thrower SelectedItem.components.\"minecraft:charged_projectiles\"");
    out.push(("charged projectiles".into(), charged.matches("minecraft:arrow").count() as f64));
    out.push(("charged templates without count".into(), if charged.contains("count: 1") { 0.0 } else { 1.0 }));
    let arrows_left =
        numbers(&t.srv.query("data get entity Thrower Inventory[{id:\"minecraft:arrow\"}].count")).first().copied().unwrap_or(0.0);
    out.push(("arrows left after loading".into(), arrows_left));
    t.use_item(0.0, -30.0);
    let dmg = numbers(&t.srv.query("data get entity Thrower SelectedItem.components.\"minecraft:damage\"")).first().copied().unwrap_or(0.0);
    out.push(("crossbow damage after multishot".into(), dmg));
    // crossbow with a firework rocket in the offhand: loads the rocket, durability 3 per rocket
    t.console(&["clear Thrower", "give Thrower minecraft:firework_rocket 4"]);
    let _ = t.c.send(&play::SetCarriedItem { slot: 0 });
    t.pump(200);
    // SWAP_ITEM_WITH_OFFHAND
    let _ = t.c.send(&play::PlayerAction { action: 7, pos: mc_protocol::types::BlockPos::new(0, 0, 0), direction: 0, sequence: 0 });
    t.pump(200);
    t.console(&["give Thrower minecraft:crossbow 1"]);
    t.pump(200);
    t.use_item(0.0, -30.0);
    let _ = t.c.send(&play::PlayerAction { action: 6, pos: mc_protocol::types::BlockPos::new(0, 0, 0), direction: 0, sequence: 0 });
    t.pump(300);
    let charged = t.srv.query("data get entity Thrower SelectedItem.components.\"minecraft:charged_projectiles\"");
    out.push(("charged rockets".into(), charged.matches("minecraft:firework_rocket").count() as f64));
    t.use_item(0.0, -30.0);
    let dmg = numbers(&t.srv.query("data get entity Thrower SelectedItem.components.\"minecraft:damage\"")).first().copied().unwrap_or(0.0);
    out.push(("crossbow damage after rocket".into(), dmg));
    out
}

#[test]
#[ignore = "launches the official server (Java); run with --ignored"]
fn player_throws_match_vanilla() {
    let base = run_dir();
    let vdir = tempfile::tempdir_in(&base).unwrap();
    let mdir = tempfile::tempdir_in(&base).unwrap();
    let Some(mut v) = Thrower::start(true, 25922, vdir.path()) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let mut m = Thrower::start(false, 25923, mdir.path()).unwrap();
    let vr = throws(&mut v);
    let mr = throws(&mut m);
    for (a, b) in vr.iter().zip(mr.iter()) {
        eprintln!("{:<22} vanilla {:>8}  mcrs {:>8}", a.0, a.1, b.1);
    }
    let problems = m.srv.problems();
    v.srv.stop();
    m.srv.stop();
    assert!(problems.is_empty(), "mcrs errors: {problems:?}");
    // 20 − 5 (ender pearl) + natural regeneration during the wait
    assert!(vr[0].1 < 20.0, "vanilla: the pearl hurts");
    assert_eq!(vr, mr);
}

// ---- dispensers -------------------------------------------------------------------------------

/// `execute if entity <selector>` → the matching count (0 when the test fails).
fn count(s: &mut Server, selector: &str) -> f64 {
    s.drain();
    s.console(&format!("execute if entity {selector}"));
    let l = s.wait_for("Test ", Duration::from_secs(10));
    if std::env::var_os("PROJ_DUMP").is_some() {
        eprintln!("[{}] {selector} → {l}", s.name);
    }
    // 26.3: "Test passed. Count: N" / "Test failed"
    let low = l.to_lowercase();
    low.rsplit("count: ")
        .next()
        .filter(|_| low.contains("count: "))
        .and_then(|c| c.trim().trim_end_matches(['.', ']']).parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Six upward dispensers (arrow, snowball, egg, splash potion, experience bottle, firework rocket)
/// fired by redstone blocks: one item leaves each, its projectile entity exists right after.
fn dispense(s: &mut Server) -> Vec<(String, f64)> {
    s.script(&["gamerule spawn_mobs false", "time set 6000", "weather clear", "tp Watcher 60 -50 60"]);
    let items = [
        ("minecraft:arrow", "minecraft:arrow"),
        ("minecraft:snowball", "minecraft:snowball"),
        ("minecraft:egg", "minecraft:egg"),
        ("minecraft:splash_potion", "minecraft:splash_potion"),
        ("minecraft:experience_bottle", "minecraft:experience_bottle"),
        ("minecraft:firework_rocket", "minecraft:firework_rocket"),
    ];
    for (k, (item, _)) in items.iter().enumerate() {
        let x = 50 + 4 * k as i32;
        s.console(&format!("setblock {x} -60 50 minecraft:dispenser[facing=up]{{Items:[{{Slot:0b,id:\"{item}\",count:2}}]}}"));
    }
    std::thread::sleep(Duration::from_millis(400));
    for k in 0..items.len() {
        let x = 50 + 4 * k as i32;
        s.console(&format!("setblock {} -60 50 minecraft:redstone_block", x + 1));
    }
    // the 4-tick dispense delay, then a few ticks of flight
    std::thread::sleep(Duration::from_millis(600));
    let mut out = Vec::new();
    for (k, (item, entity)) in items.iter().enumerate() {
        let x = 50 + 4 * k as i32;
        let left = numbers(&s.query(&format!("data get block {x} -60 50 Items[0].count"))).first().copied().unwrap_or(0.0);
        out.push((format!("{item} left"), left));
        let n = count(s, &format!("@e[type={entity},x={x},y=-60,z=50,distance=..40]"));
        out.push((format!("{entity} spawned"), (n >= 1.0) as i32 as f64));
    }
    out
}

#[test]
#[ignore = "launches the official server (Java); run with --ignored"]
fn dispensers_match_vanilla() {
    let base = run_dir();
    let vdir = tempfile::tempdir_in(&base).unwrap();
    let mdir = tempfile::tempdir_in(&base).unwrap();
    let Some(mut vanilla) = Server::vanilla(vdir.path(), 25927) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let mut mcrs = Server::mcrs(mdir.path(), 25928).unwrap();
    let _wv = Watcher::join(25927);
    let _wm = Watcher::join(25928);
    std::thread::sleep(Duration::from_secs(2));
    let v = dispense(&mut vanilla);
    let m = dispense(&mut mcrs);
    for (a, b) in v.iter().zip(m.iter()) {
        eprintln!("{:<32} vanilla {:>4}  mcrs {:>4}", a.0, a.1, b.1);
    }
    let problems = mcrs.problems();
    vanilla.stop();
    mcrs.stop();
    assert!(problems.is_empty(), "mcrs errors: {problems:?}");
    assert!(v.iter().filter(|(l, _)| l.ends_with("spawned")).all(|(_, n)| *n == 1.0), "vanilla spawned every projectile");
    assert_eq!(v, m);
}
