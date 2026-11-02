//! Differential test of player interactions (gameplay leftovers): the same protocol-level
//! clicks (`UseItemOn` / `UseItem`) by a test client on the official 26.3 server and on mcrs,
//! both under `/tick freeze`, then every block state of the scenario box (region files after
//! `save-all flush`) and the held item after every step (`data get entity … SelectedItem`) are
//! compared. Opt-in (launches both servers):
//!
//! `cargo test -p mc-server --test interact_diff -- --ignored --nocapture --test-threads=1`
//!
//! Ports 25900-25901, temp worlds in `run/gameplay-leftovers/`.

#[path = "a2_common/mod.rs"]
mod a2_common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use a2_common::Server;
use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play;
use mc_protocol::types::{BlockPos, Direction, Hand};

fn run_root() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-leftovers");
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// One server with the test client.
struct Side {
    srv: Server,
    c: Client,
    log: SessionLog,
    dir: PathBuf,
    seq: i32,
}

impl Side {
    fn start(vanilla: bool, port: u16) -> Option<Side> {
        let dir = run_root().join(if vanilla { "interact-vanilla" } else { "interact-mcrs" });
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut srv = if vanilla { Server::vanilla(&dir, port)? } else { Server::mcrs(&dir, port)? };
        for c in
            ["gamerule spawn_mobs false", "gamerule advance_time false", "gamerule advance_weather false", "gamerule random_tick_speed 0"]
        {
            srv.console(c);
        }
        let mut log = SessionLog::default();
        let c = Client::join("127.0.0.1", port, "Tester", &mut log).expect("join");
        let mut s = Side { srv, c, log, dir, seq: 0 };
        s.pump(1500);
        // fire resistance: vanilla sometimes ignites the non-moving test client around the fire /
        // lava steps (open question, see STATUS); fire damage to players is covered by
        // `block::behaviours::fire` tests, so it is kept out of this comparison
        s.srv.script(&["tick freeze", "gamemode survival Tester", "effect give Tester minecraft:fire_resistance infinite 0 true"]);
        s.pump(300);
        Some(s)
    }

    fn pump(&mut self, ms: u64) {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            let _ = self.c.play_for(Duration::from_millis(50), &mut self.log);
            let _ = self.c.send(&play::ClientTickEnd {});
        }
    }

    fn console(&mut self, cmds: &[&str]) {
        self.srv.script(cmds);
        self.pump(250);
    }

    /// The test client stands at `(x, y, z)` looking at yaw/pitch.
    fn tp(&mut self, x: f64, y: f64, z: f64, yaw: f32, pitch: f32) {
        self.console(&[&format!("tp Tester {x} {y} {z} {yaw} {pitch}")]);
    }

    /// Clear the inventory and put `item` in hotbar slot 0 (selected).
    fn hold(&mut self, item: &str) {
        self.console(&["clear Tester", &format!("give Tester {item}")]);
        let _ = self.c.send(&play::SetCarriedItem { slot: 0 });
        self.pump(150);
    }

    fn click(&mut self, pos: (i32, i32, i32), face: Direction) {
        self.seq += 1;
        let (dx, dy, dz) = face.offset();
        let cursor = (0.5 + dx as f32 * 0.5, 0.5 + dy as f32 * 0.5, 0.5 + dz as f32 * 0.5);
        let hit = play::BlockHit { pos: BlockPos::new(pos.0, pos.1, pos.2), face, cursor, inside: false, world_border: false };
        let _ = self.c.send(&play::UseItemOn { hand: Hand::Main, hit, sequence: self.seq });
        self.pump(300);
    }

    fn use_in_air(&mut self, yaw: f32, pitch: f32) {
        self.seq += 1;
        let _ = self.c.send(&play::UseItem { hand: Hand::Main, sequence: self.seq, y_rot: yaw, x_rot: pitch });
        self.pump(300);
    }

    fn held(&mut self) -> String {
        let item = self.srv.query("data get entity Tester SelectedItem");
        let health = self.srv.query("data get entity Tester Health");
        let pos = self.srv.query("data get entity Tester Pos");
        format!("{item} health {health} pos {pos}")
    }

    fn snapshot(&mut self, min: (i32, i32, i32), max: (i32, i32, i32), biomes: &Vec<String>) -> Vec<String> {
        self.srv.drain();
        self.srv.console("save-all flush");
        self.srv.wait_for("Saved the game", Duration::from_secs(30));
        let region = mc_anvil::RegionStorage::new(self.dir.join("world/dimensions/minecraft/overworld/region"), false);
        let mut out = Vec::new();
        let mut chunks = std::collections::HashMap::new();
        for cx in (min.0 >> 4)..=(max.0 >> 4) {
            for cz in (min.2 >> 4)..=(max.2 >> 4) {
                let nbt = region.read(cx, cz).expect("region read").expect("chunk present");
                chunks.insert((cx, cz), mc_anvil::ChunkData::from_nbt(nbt, -64, 384, biomes).expect("chunk nbt"));
            }
        }
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                for z in min.2..=max.2 {
                    let c = &chunks[&(x >> 4, z >> 4)];
                    out.push(format!("{x} {y} {z} {}", c.chunk.get_block((x & 15) as u32, y, (z & 15) as u32)));
                }
            }
        }
        out
    }
}

/// One scripted step: console setup, held item, then a client action.
enum Act {
    On((i32, i32, i32), Direction),
    Air(f32, f32),
}

struct Step {
    name: &'static str,
    setup: Vec<String>,
    item: Option<&'static str>,
    at: (f64, f64, f64, f32, f32),
    act: Act,
}

fn steps() -> Vec<Step> {
    let y = -61; // grass surface of the default flat preset
    let st = |name, setup: &[String], item, at, act| Step { name, setup: setup.to_vec(), item, at, act };
    let f = |s: &str| s.to_owned();
    vec![
        st("hoe on grass (top)", &[], Some("minecraft:iron_hoe"), (2.5, -60.0, 0.5, 0.0, 60.0), Act::On((2, y, 2), Direction::Up)),
        st("hoe on grass from below", &[], None, (2.5, -60.0, 0.5, 0.0, 60.0), Act::On((3, y, 2), Direction::Down)),
        st(
            "hoe on grass under stone",
            &[f("setblock 4 -60 2 minecraft:stone")],
            None,
            (3.5, -60.0, 0.5, 0.0, 60.0),
            Act::On((4, y, 2), Direction::Up),
        ),
        st(
            "hoe on coarse dirt (side)",
            &[f("setblock 5 -61 2 minecraft:coarse_dirt")],
            None,
            (5.5, -60.0, 0.5, 0.0, 60.0),
            Act::On((5, y, 2), Direction::North),
        ),
        st(
            "hoe on rooted dirt",
            &[f("setblock 6 -61 2 minecraft:rooted_dirt")],
            None,
            (6.5, -60.0, 0.5, 0.0, 60.0),
            Act::On((6, y, 2), Direction::Up),
        ),
        st("shovel on grass", &[], Some("minecraft:stone_shovel"), (2.5, -60.0, 2.5, 0.0, 60.0), Act::On((2, y, 4), Direction::Up)),
        st("shovel on farmland", &[], None, (2.5, -60.0, 2.5, 0.0, 60.0), Act::On((2, y, 2), Direction::Up)),
        st(
            "axe strips a log",
            &[f("setblock 2 -60 6 minecraft:oak_log[axis=x]")],
            Some("minecraft:diamond_axe"),
            (2.5, -60.0, 4.5, 0.0, 30.0),
            Act::On((2, -60, 6), Direction::Up),
        ),
        st(
            "axe scrapes copper stairs",
            &[f("setblock 3 -60 6 minecraft:weathered_cut_copper_stairs[facing=east,half=top]")],
            None,
            (3.5, -60.0, 4.5, 0.0, 30.0),
            Act::On((3, -60, 6), Direction::Up),
        ),
        st(
            "axe removes wax",
            &[
                f("setblock 4 -60 6 minecraft:waxed_exposed_copper_door[half=lower,facing=south]"),
                f("setblock 4 -59 6 minecraft:waxed_exposed_copper_door[half=upper,facing=south]"),
            ],
            None,
            (4.5, -60.0, 4.5, 0.0, 30.0),
            Act::On((4, -60, 6), Direction::North),
        ),
        st(
            "axe on plain copper",
            &[f("setblock 5 -60 6 minecraft:copper_block")],
            None,
            (5.5, -60.0, 4.5, 0.0, 30.0),
            Act::On((5, -60, 6), Direction::Up),
        ),
        st("honeycomb waxes copper", &[], Some("minecraft:honeycomb 4"), (5.5, -60.0, 4.5, 0.0, 30.0), Act::On((5, -60, 6), Direction::Up)),
        st(
            "flint and steel on stone",
            &[f("setblock 2 -61 8 minecraft:stone")],
            Some("minecraft:flint_and_steel"),
            (2.5, -60.0, 6.5, 0.0, 60.0),
            Act::On((2, y, 8), Direction::Up),
        ),
        st(
            "flint and steel lights a campfire",
            &[f("setblock 3 -60 8 minecraft:campfire[lit=false]")],
            None,
            (3.5, -60.0, 6.5, 0.0, 30.0),
            Act::On((3, -60, 8), Direction::Up),
        ),
        st(
            "flint and steel lights a portal",
            &[f("fill 5 -60 8 8 -56 8 minecraft:obsidian"), f("fill 6 -59 8 7 -57 8 minecraft:air")],
            None,
            (6.5, -60.0, 6.5, 0.0, 30.0),
            Act::On((6, -60, 8), Direction::Up),
        ),
        st(
            "fire charge",
            &[f("setblock 10 -61 8 minecraft:stone")],
            Some("minecraft:fire_charge 3"),
            (10.5, -60.0, 6.5, 0.0, 60.0),
            Act::On((10, y, 8), Direction::Up),
        ),
        st(
            "water bottle makes mud",
            &[f("setblock 12 -61 8 minecraft:dirt")],
            Some("minecraft:potion[potion_contents={potion:\"minecraft:water\"}]"),
            (12.5, -60.0, 6.5, 0.0, 60.0),
            Act::On((12, y, 8), Direction::Up),
        ),
        st(
            "empty bucket takes a source",
            &[f("setblock 2 -61 10 minecraft:water"), f("setblock 2 -60 10 minecraft:air")],
            Some("minecraft:bucket"),
            (2.5, -59.8, 10.5, 0.0, 90.0),
            Act::Air(0.0, 90.0),
        ),
        st("water bucket places it back", &[], None, (2.5, -59.8, 10.5, 0.0, 90.0), Act::Air(0.0, 90.0)),
        // creative: vanilla ignites this non-moving test client although the lava is 1.3 blocks
        // below its feet (open question, see STATUS); creative players take no lava damage
        st(
            "lava bucket into a pit (creative)",
            &[f("fill 4 -62 10 4 -61 10 minecraft:air"), f("setblock 4 -63 10 minecraft:stone"), f("gamemode creative Tester")],
            Some("minecraft:lava_bucket"),
            (4.5, -59.8, 10.5, 0.0, 90.0),
            Act::Air(0.0, 90.0),
        ),
        st(
            "water bucket waterlogs a slab",
            &[f("gamemode survival Tester"), f("setblock 6 -60 10 minecraft:oak_slab")],
            Some("minecraft:water_bucket"),
            (6.5, -58.8, 10.5, 0.0, 90.0),
            Act::Air(0.0, 90.0),
        ),
        st("empty bucket un-waterlogs it", &[], None, (6.5, -58.8, 10.5, 0.0, 90.0), Act::Air(0.0, 90.0)),
        st(
            "bucket on flowing water",
            &[f("setblock 8 -61 10 minecraft:water[level=3]")],
            Some("minecraft:bucket"),
            (8.5, -59.8, 10.5, 0.0, 90.0),
            Act::Air(0.0, 90.0),
        ),
        st(
            "glass bottle fills",
            &[f("setblock 10 -61 10 minecraft:water")],
            Some("minecraft:glass_bottle 2"),
            (10.5, -59.8, 10.5, 0.0, 90.0),
            Act::Air(0.0, 90.0),
        ),
        st(
            "powder snow bucket",
            &[],
            Some("minecraft:powder_snow_bucket"),
            (12.5, -60.0, 8.5, 0.0, 60.0),
            Act::On((12, y, 10), Direction::Up),
        ),
    ]
}

#[test]
#[ignore = "launches the official server and mcrs"]
fn interactions_match_vanilla() {
    let Some(jar) = a2_common::vanilla_jar() else {
        eprintln!("skipping: server.jar missing");
        return;
    };
    let (data, _) = mc_server::data::GameData::load(&jar).expect("vanilla data");
    let biomes = data.biome_names.clone();
    let mut sides = [Side::start(true, 25900).expect("vanilla"), Side::start(false, 25901).expect("mcrs")];
    let mut mismatches = Vec::new();
    for step in steps() {
        let mut held = Vec::new();
        for s in sides.iter_mut() {
            let setup: Vec<&str> = step.setup.iter().map(|x| x.as_str()).collect();
            if !setup.is_empty() {
                s.console(&setup);
            }
            let (x, y, z, yaw, pitch) = step.at;
            s.tp(x, y, z, yaw, pitch);
            if let Some(item) = step.item {
                s.hold(item);
            }
            match step.act {
                Act::On(p, f) => s.click(p, f),
                Act::Air(yaw, pitch) => s.use_in_air(yaw, pitch),
            }
            held.push(s.held());
        }
        let ok = held[0] == held[1];
        eprintln!("{:<36} held {}", step.name, if ok { "equal" } else { "DIFFERENT" });
        if !ok {
            mismatches.push(format!("{}: held vanilla {} / mcrs {}", step.name, held[0], held[1]));
        }
    }
    let (min, max) = ((0, -62, 0), (14, -55, 12));
    let a = sides[0].snapshot(min, max, &biomes);
    let b = sides[1].snapshot(min, max, &biomes);
    let mut diff = 0;
    for (va, mc) in a.iter().zip(b.iter()) {
        if va != mc {
            diff += 1;
            if diff <= 30 {
                mismatches.push(format!("block: vanilla {va} / mcrs {mc}"));
            }
        }
    }
    eprintln!("{} block states compared, {diff} differ", a.len());
    for s in sides.iter_mut() {
        let problems = s.srv.problems();
        assert!(problems.is_empty(), "{} problems: {problems:?}", s.srv.name);
        s.srv.stop();
    }
    assert!(mismatches.is_empty(), "mismatches:\n{}", mismatches.join("\n"));
}

/// Raw pump: answer keep-alives / pings / teleports / chunk batches and capture the bodies of
/// the packets with the given ids (the test client does not decode merchant packets).
fn pump_capture(s: &mut Side, ms: u64, ids: &[i32]) -> Vec<(i32, Vec<u8>)> {
    use mc_protocol::packets::play::Clientbound as Cb;
    let mut out = Vec::new();
    s.c.set_timeout(Some(Duration::from_millis(50)));
    let end = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        let Ok(Some((id, body))) = s.c.recv() else { continue };
        if std::env::var_os("GL_DEBUG").is_some() {
            eprintln!("[{}] packet 0x{id:02x} ({} bytes)", s.srv.name, body.len());
        }
        if ids.contains(&id) {
            out.push((id, body.clone()));
        }
        match Cb::decode(id, &body) {
            Ok(Cb::KeepAlive(k)) => {
                let _ = s.c.send(&play::KeepAlivePlay { id: k.id });
            }
            Ok(Cb::PingPlay(p)) => {
                let _ = s.c.send(&play::PongPlay { id: p.id });
            }
            Ok(Cb::ChunkBatchFinished(_)) => {
                let _ = s.c.send(&play::ChunkBatchReceived { desired_chunks_per_tick: 64.0 });
            }
            Ok(Cb::PlayerPosition(t)) => {
                let _ = s.c.send(&play::AcceptTeleportation {
                    id: t.teleport_id,
                    x: t.change.pos.x,
                    y: t.change.pos.y,
                    z: t.change.pos.z,
                    y_rot: t.change.y_rot,
                    x_rot: t.change.x_rot,
                });
            }
            Ok(Cb::AddEntity(a)) => out.push((-1, a.id.to_be_bytes().iter().chain(a.entity_type.to_be_bytes().iter()).copied().collect())),
            _ => {}
        }
    }
    out
}

#[test]
#[ignore = "launches the official server and mcrs"]
fn trading_matches_vanilla() {
    use mc_data::packets::play::clientbound as cbid;
    let Some(_jar) = a2_common::vanilla_jar() else {
        eprintln!("skipping: server.jar missing");
        return;
    };
    let villager_type = mc_data::registries::ENTITY_TYPE.id_of("minecraft:villager").unwrap() as i32;
    let mut sides = [Side::start(true, 25902).expect("vanilla"), Side::start(false, 25903).expect("mcrs")];
    let mut results: Vec<Vec<String>> = vec![Vec::new(), Vec::new()];
    for (k, s) in sides.iter_mut().enumerate() {
        s.tp(0.5, -60.0, 0.5, -90.0, 0.0);
        s.console(&["clear Tester", "give Tester minecraft:emerald 7", "give Tester minecraft:wheat 40"]);
        s.srv.console(
            "summon minecraft:villager 2.5 -60 0.5 {UUID:[I;1,2,3,4],NoAI:1b,Silent:1b,VillagerData:{profession:\"minecraft:farmer\",level:2,type:\"minecraft:plains\"},Xp:12,\
             Offers:{Recipes:[{buy:{id:\"minecraft:wheat\",count:20},sell:{id:\"minecraft:emerald\",count:1},maxUses:16,xp:2,priceMultiplier:0.05f},\
             {buy:{id:\"minecraft:emerald\",count:1},sell:{id:\"minecraft:bread\",count:6},maxUses:16,xp:1,priceMultiplier:0.05f},\
             {buy:{id:\"minecraft:emerald\",count:3},buyB:{id:\"minecraft:wheat\",count:2},sell:{id:\"minecraft:cake\",count:1},maxUses:12,xp:5,priceMultiplier:0.05f,uses:3}]}}",
        );
        let seen = pump_capture(s, 1500, &[]);
        let vid = seen.iter().filter(|(id, _)| *id == -1).find_map(|(_, b)| {
            let eid = i32::from_be_bytes(b[0..4].try_into().unwrap());
            let ty = i32::from_be_bytes(b[4..8].try_into().unwrap());
            (ty == villager_type).then_some(eid)
        });
        let vid = vid.expect("villager AddEntity");
        let _ = s.c.send(&play::Interact {
            entity_id: vid,
            hand: Hand::Main,
            location: mc_protocol::types::Vec3::new(0.0, 1.0, 0.0),
            sneaking: false,
        });
        let got = pump_capture(s, 1000, &[cbid::OPEN_SCREEN, cbid::MERCHANT_OFFERS]);
        for (id, body) in &got {
            if *id == cbid::OPEN_SCREEN {
                // compared decoded: NBT compound key order is the encoder's map order
                let o: play::OpenScreen = mc_protocol::client::decode(body).expect("open_screen");
                results[k].push(format!("open_screen {} {} {:?}", o.container_id, o.menu, o.title));
            } else {
                results[k].push(format!("merchant_offers {}", body.iter().map(|b| format!("{b:02x}")).collect::<String>()));
            }
        }
        // select the first trade: 20 of the 40 wheat move into the payment slot
        let _ = s.c.send(&play::SelectTrade { item: 0 });
        pump_capture(s, 600, &[]);
        results[k].push(format!("inventory after select {}", s.srv.query("data get entity Tester Inventory")));
        let _ = s.c.send(&play::ContainerClose { container_id: 1 });
        pump_capture(s, 600, &[]);
        results[k].push(format!("inventory after close {}", s.srv.query("data get entity Tester Inventory")));
    }
    for s in sides.iter_mut() {
        let problems = s.srv.problems();
        assert!(problems.is_empty(), "{} problems: {problems:?}", s.srv.name);
        s.srv.stop();
    }
    for (a, b) in results[0].iter().zip(results[1].iter()) {
        eprintln!("vanilla {a}\nmcrs    {b}");
    }
    assert_eq!(results[0], results[1]);
}
