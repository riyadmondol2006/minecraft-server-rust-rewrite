//! Differential tests against the official 26.3 server (`#[ignore]`; needs Java 25 and
//! `server.jar` at the repository root). The same `/setblock` + `/fill` scenarios run on
//! vanilla (`java -jar server.jar nogui`, console commands, `/tick freeze` + `/tick step 1`,
//! `save-all flush` + region files read with mc-anvil) and on mcrs (the real `Game`
//! in-process, see [`super::testkit`]); every block state of each scenario's box is compared
//! after every tick.
//!
//! Run: `cargo test -p mc-server --lib -- --ignored block::difftest --nocapture`.
//! The vanilla server runs in `run/gameplay-b/vanilla/` on port 25820 and is stopped (and its
//! world deleted) at the end.
//!
//! OWNERSHIP: agent B (test-only).

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use mc_data::BlockState;
use mc_world::ChunkPos;

use super::testkit::{TestWorld, jar};

/// The forced area shared by all scenarios (chunks -3..=3).
const AREA: (i32, i32, i32, i32) = (-48, -48, 63, 63);

/// One differential scenario.
pub struct Scenario {
    pub name: &'static str,
    /// inclusive box compared every tick
    pub min: (i32, i32, i32),
    pub max: (i32, i32, i32),
    pub setup: Vec<String>,
    /// commands run right before stepping to the given tick (1-based)
    pub actions: Vec<(usize, Vec<String>)>,
    pub ticks: usize,
    /// compare only from this tick on (random-delay fluids: lava)
    pub compare_from: usize,
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// The scenarios (each in its own part of the forced area).
pub fn scenarios() -> Vec<Scenario> {
    let y = -60;
    vec![
        // a redstone block placed at the head of a 16-long wire line, then removed
        Scenario {
            name: "wire_line",
            min: (-40, y - 1, -40),
            max: (-20, y + 1, -38),
            setup: s(&["fill -38 -60 -39 -21 -60 -39 redstone_wire"]),
            actions: vec![(2, s(&["setblock -39 -60 -39 redstone_block"])), (10, s(&["setblock -39 -60 -39 air"]))],
            ticks: 20,
            compare_from: 0,
        },
        // repeater line with mixed delays into lamps
        Scenario {
            name: "repeater_line",
            min: (-40, y - 1, -30),
            max: (-20, y + 1, -28),
            setup: s(&[
                "setblock -38 -60 -29 repeater[facing=west,delay=1]",
                "setblock -37 -60 -29 repeater[facing=west,delay=2]",
                "setblock -36 -60 -29 repeater[facing=west,delay=3]",
                "setblock -35 -60 -29 repeater[facing=west,delay=4]",
                "setblock -34 -60 -29 redstone_wire",
                "setblock -33 -60 -29 redstone_wire",
                "setblock -32 -60 -29 repeater[facing=west,delay=1]",
                "setblock -31 -60 -29 redstone_lamp",
                "setblock -30 -60 -29 redstone_torch",
            ]),
            actions: vec![(2, s(&["setblock -39 -60 -29 redstone_block"])), (30, s(&["setblock -39 -60 -29 air"]))],
            ticks: 60,
            compare_from: 0,
        },
        // torch inverter chain on blocks + torch burnout clock (torch on a block powered by a
        // wire loop from its own output)
        Scenario {
            name: "torch_chain_burnout",
            min: (-40, y - 1, -20),
            max: (-24, y + 3, -14),
            setup: s(&[
                "fill -38 -60 -18 -30 -60 -18 stone",
                "setblock -38 -59 -18 redstone_wire",
                "setblock -37 -60 -17 redstone_wall_torch[facing=south]",
                "setblock -36 -59 -18 redstone_torch",
                "setblock -35 -60 -17 redstone_wall_torch[facing=south]",
                "setblock -34 -59 -18 redstone_torch",
                // burnout: torch on stone, wire from its top back into the stone
                "setblock -28 -60 -16 stone",
                "setblock -28 -59 -16 redstone_torch",
                "setblock -27 -60 -16 redstone_wire",
                "setblock -27 -59 -16 stone",
                "setblock -28 -58 -16 redstone_wire",
            ]),
            actions: vec![(2, s(&["setblock -39 -59 -18 redstone_block"])), (40, s(&["setblock -39 -59 -18 air"]))],
            ticks: 70,
            compare_from: 0,
        },
        // comparators: compare / subtract with a side input, and reading a cauldron level
        Scenario {
            name: "comparators",
            min: (-40, y - 1, -10),
            max: (-24, y + 1, -4),
            setup: s(&[
                "setblock -36 -60 -8 comparator[facing=west,mode=subtract]",
                "setblock -37 -60 -8 redstone_wire",
                "setblock -36 -60 -7 redstone_wire",
                "setblock -36 -60 -6 redstone_wire",
                "setblock -35 -60 -8 redstone_wire",
                "setblock -34 -60 -8 redstone_wire",
                "setblock -30 -60 -8 comparator[facing=west]",
                "setblock -31 -60 -8 water_cauldron[level=2]",
                "setblock -29 -60 -8 redstone_wire",
                "setblock -28 -60 -8 redstone_wire",
                "setblock -27 -60 -8 redstone_wire",
            ]),
            actions: vec![
                (2, s(&["setblock -38 -60 -8 redstone_block"])),
                (8, s(&["setblock -36 -60 -5 redstone_block"])),
                (16, s(&["setblock -36 -60 -5 air"])),
            ],
            ticks: 30,
            compare_from: 0,
        },
        // observers: a facing pair (clock) and a chain
        Scenario {
            name: "observers",
            min: (-40, y - 1, 0),
            max: (-24, y + 2, 6),
            setup: s(&[
                "setblock -36 -60 2 observer[facing=east]",
                "setblock -35 -60 2 observer[facing=west]",
                "setblock -30 -60 4 observer[facing=west]",
                "setblock -29 -60 4 observer[facing=west]",
                "setblock -28 -60 4 observer[facing=west]",
                "setblock -27 -60 4 redstone_lamp",
            ]),
            actions: vec![(2, s(&["setblock -31 -60 4 stone"]))],
            ticks: 30,
            compare_from: 0,
        },
        // pistons: push a line of 12, sticky pull, piston + slime branch, 0-tick pulse
        Scenario {
            name: "pistons",
            min: (-10, y - 1, -40),
            max: (16, y + 3, -30),
            setup: s(&[
                "setblock -8 -60 -38 piston[facing=east]",
                "fill -7 -60 -38 4 -60 -38 stone",
                "setblock -8 -60 -35 sticky_piston[facing=east]",
                "setblock -7 -60 -35 slime_block",
                "setblock -7 -59 -35 stone",
                "setblock -7 -60 -34 cobblestone",
                "setblock -6 -60 -35 oak_planks",
                "setblock -8 -60 -32 sticky_piston[facing=east]",
                "setblock -7 -60 -32 stone",
            ]),
            actions: vec![
                (2, s(&["setblock -9 -60 -38 redstone_block", "setblock -9 -60 -35 redstone_block", "setblock -9 -60 -32 redstone_block"])),
                (12, s(&["setblock -9 -60 -35 air", "setblock -9 -60 -38 air"])),
                // a one-tick pulse on the sticky piston: power and remove in the same tick
                (20, s(&["setblock -9 -60 -32 air"])),
            ],
            ticks: 32,
            compare_from: 0,
        },
        // water on a step (slope search and falling water) — deterministic
        Scenario {
            name: "water_flow",
            min: (20, y - 2, -40),
            max: (44, y + 3, -20),
            setup: s(&[
                "fill 22 -60 -38 42 -60 -22 stone",
                "fill 30 -60 -32 34 -60 -28 air",
                "fill 23 -59 -37 27 -59 -33 stone",
                "setblock 25 -58 -35 water",
                "setblock 36 -59 -25 water",
                "setblock 37 -59 -26 water",
            ]),
            actions: vec![],
            ticks: 80,
            compare_from: 0,
        },
        // vegetation survival (VegetationBlock.updateShape → canSurvive / mayPlaceOn tags, crop and
        // mushroom light, attached stems, double plants): grounds swapped / neighbours poked
        Scenario {
            name: "plant_survival",
            min: (-10, y - 2, -20),
            max: (16, y + 2, -12),
            setup: s(&[
                // row z = -18 (grounds first, then plants)
                "setblock -6 -61 -18 farmland",
                "setblock -4 -61 -18 farmland",
                "setblock 1 -61 -18 sand",
                "setblock 3 -61 -18 stone",
                "setblock 5 -61 -18 water",
                "setblock 7 -61 -18 stone",
                "setblock 11 -61 -18 soul_sand",
                "setblock 13 -61 -18 crimson_nylium",
                "setblock 15 -61 -18 soul_sand",
                "setblock -8 -60 -18 poppy",
                "setblock -6 -60 -18 wheat[age=5]",
                "setblock -4 -60 -18 attached_pumpkin_stem[facing=east]",
                "setblock -3 -60 -18 pumpkin",
                "setblock -1 -60 -18 tall_grass[half=lower]",
                "setblock -1 -59 -18 tall_grass[half=upper]",
                "setblock 1 -60 -18 dead_bush",
                "setblock 3 -60 -18 red_mushroom",
                "setblock 5 -60 -18 lily_pad",
                "setblock 7 -60 -18 sea_pickle[waterlogged=false,pickles=2]",
                "setblock 9 -60 -18 sweet_berry_bush[age=2]",
                "setblock 11 -60 -18 nether_wart",
                "setblock 13 -60 -18 crimson_fungus",
                "setblock 15 -60 -18 wither_rose",
                // row z = -14
                "setblock -8 -61 -14 farmland",
                "setblock -6 -61 -14 stone",
                "setblock -2 -61 -14 farmland",
                "setblock 0 -61 -14 farmland",
                "setblock 2 -61 -14 podzol",
                "setblock -8 -60 -14 torchflower_crop",
                "setblock -6 -60 -14 leaf_litter[segment_amount=2]",
                "setblock -4 -60 -14 oak_sapling",
                "setblock -2 -60 -14 carrots[age=3]",
                "setblock 0 -60 -14 pumpkin_stem[age=7]",
                "setblock 2 -60 -14 brown_mushroom",
                "setblock 4 -60 -14 pink_petals[flower_amount=3]",
            ]),
            actions: vec![(
                2,
                s(&[
                    "setblock -8 -61 -18 stone",
                    "setblock -6 -61 -18 dirt",
                    "setblock -3 -60 -18 air",
                    "setblock -1 -60 -18 air",
                    "setblock 1 -61 -18 stone",
                    "setblock 4 -60 -18 stone",
                    "setblock 5 -61 -18 stone",
                    "setblock 7 -61 -18 air",
                    "setblock 9 -61 -18 stone",
                    "setblock 11 -61 -18 sand",
                    "setblock 13 -61 -18 stone",
                    "setblock 15 -61 -18 netherrack",
                    "setblock -8 -61 -14 dirt",
                    "setblock -6 -61 -14 air",
                    "setblock -4 -61 -14 stone",
                    "setblock -2 -61 -14 dirt",
                    "setblock 1 -60 -14 stone",
                    "setblock 3 -60 -14 stone",
                    "setblock 4 -61 -14 sand",
                ]),
            )],
            ticks: 6,
            compare_from: 0,
        },
        // leaves distance (scheduled ticks along a chain, then the log removed), farmland under
        // a solid block (scheduled tick → dirt), snow layers losing their support
        Scenario {
            name: "leaves_farmland_snow",
            min: (-10, y - 2, 10),
            max: (16, y + 3, 20),
            setup: s(&[
                "setblock -8 -60 12 oak_log",
                "fill -7 -60 12 4 -60 12 oak_leaves[persistent=false,distance=7]",
                "fill -8 -59 12 -8 -57 12 birch_leaves[persistent=false,distance=7]",
                "setblock 8 -61 12 farmland",
                "setblock 10 -61 12 farmland",
                "setblock 12 -60 12 snow[layers=3]",
                "setblock 14 -61 12 stone_slab[type=bottom]",
                "setblock 14 -60 12 snow",
                "setblock -6 -61 16 farmland[moisture=7]",
                "setblock -6 -60 16 wheat[age=2]",
            ]),
            actions: vec![
                (
                    3,
                    s(&[
                        "setblock 8 -60 12 stone",
                        "setblock 10 -60 12 oak_fence_gate",
                        "setblock 12 -61 12 air",
                        "setblock 15 -60 12 stone",
                        "setblock -6 -60 16 stone",
                    ]),
                ),
                (12, s(&["setblock -8 -60 12 air"])),
            ],
            ticks: 25,
            compare_from: 0,
        },
        // columns and attachments: cactus / sugar cane / bamboo losing their ground (scheduled
        // destruction), ladders, lanterns, carpets, cocoa, dead coral wall fans, concrete powder
        // next to water, a sponge soaking up a pool
        Scenario {
            name: "attachments",
            min: (20, y - 2, 10),
            max: (44, y + 3, 28),
            setup: s(&[
                "setblock 22 -61 12 sand",
                "setblock 22 -60 12 cactus",
                "setblock 22 -59 12 cactus",
                "setblock 25 -61 12 sand",
                "setblock 26 -61 12 water",
                "setblock 25 -60 12 sugar_cane",
                "setblock 25 -59 12 sugar_cane",
                "setblock 28 -60 12 stone",
                "setblock 28 -60 13 ladder[facing=south]",
                "setblock 31 -58 12 stone",
                "setblock 31 -59 12 lantern[hanging=true]",
                "setblock 34 -60 12 white_carpet",
                "setblock 37 -60 12 white_concrete_powder",
                "setblock 40 -60 12 bamboo",
                "setblock 40 -59 12 bamboo",
                "setblock 22 -60 24 stone",
                "setblock 22 -60 25 dead_tube_coral_wall_fan[facing=south,waterlogged=false]",
                "setblock 26 -60 24 jungle_log",
                "setblock 26 -60 25 cocoa[facing=north]",
                "fill 31 -61 20 35 -61 24 water",
            ]),
            actions: vec![
                (
                    2,
                    s(&[
                        "setblock 22 -61 12 stone",
                        "setblock 25 -61 12 stone",
                        "setblock 28 -60 12 air",
                        "setblock 31 -58 12 air",
                        "setblock 34 -61 12 air",
                        "setblock 38 -60 12 water",
                        "setblock 40 -61 12 stone",
                        "setblock 22 -60 24 air",
                        "setblock 26 -60 24 air",
                    ]),
                ),
                (4, s(&["setblock 33 -60 22 sponge"])),
            ],
            ticks: 12,
            compare_from: 0,
        },
        // rails: RailState connections (line, corner, T junction switched by a lever), slopes,
        // powered / activator rail power along 9 rails, rails dropping without rigid support
        Scenario {
            name: "rails",
            min: (-40, y - 2, 10),
            max: (-24, y + 2, 28),
            setup: s(&[
                "setblock -38 -60 12 rail",
                "setblock -37 -60 12 rail",
                "setblock -36 -60 12 rail",
                "setblock -36 -60 13 rail",
                "setblock -34 -60 15 rail",
                "setblock -33 -60 15 rail",
                "setblock -32 -60 15 rail",
                "setblock -33 -60 16 rail",
                "fill -38 -60 18 -29 -60 18 powered_rail[shape=east_west]",
                "fill -38 -60 20 -29 -60 20 activator_rail[shape=east_west]",
                "setblock -36 -60 24 stone",
                "setblock -37 -60 24 rail",
                "setblock -36 -59 24 rail",
                "setblock -35 -59 24 stone",
                "setblock -35 -58 24 rail",
            ]),
            actions: vec![
                (
                    2,
                    s(&[
                        "setblock -33 -60 14 lever[face=floor,facing=north,powered=true]",
                        "setblock -39 -60 18 redstone_block",
                        "setblock -28 -60 20 redstone_block",
                    ]),
                ),
                (5, s(&["setblock -33 -60 14 lever[face=floor,facing=north,powered=false]", "setblock -38 -61 12 air"])),
                (7, s(&["setblock -39 -60 18 air"])),
            ],
            ticks: 10,
            compare_from: 0,
        },
        // lava flows (random spread delays: only the settled result is compared) and the
        // lava / water interactions
        Scenario {
            name: "lava_settled",
            min: (20, y - 1, -10),
            max: (44, y + 2, 6),
            setup: s(&["setblock 26 -60 -4 lava", "setblock 38 -60 -4 lava", "setblock 38 -60 2 water", "setblock 30 -59 2 lava"]),
            actions: vec![],
            ticks: 400,
            compare_from: 400,
        },
    ]
}

// ---- vanilla server driver --------------------------------------------------------------------

struct Vanilla {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    dir: std::path::PathBuf,
    /// last output lines (diagnostics)
    recent: std::collections::VecDeque<String>,
    /// delete the server directory on shutdown (kept after a failure)
    clean: bool,
}

impl Drop for Vanilla {
    fn drop(&mut self) {
        // never leave the JVM running (panics included)
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            self.shutdown();
        }
    }
}

impl Vanilla {
    fn start(dir: &std::path::Path, port: u16) -> Vanilla {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "level-type=minecraft\\:flat\nlevel-seed=1\ngenerate-structures=false\nonline-mode=false\nserver-port={port}\nview-distance=4\nsimulation-distance=4\nspawn-protection=0\nmax-tick-time=-1\npause-when-empty-seconds=-1\ndifficulty=peaceful\nmanagement-server-enabled=false\n"
            ),
        )
        .unwrap();
        let jar = jar().expect("server.jar");
        let mut child = Command::new("/usr/bin/java")
            .args(["-Xmx2G", "-jar"])
            .arg(&jar)
            .arg("nogui")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("java");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let mut v = Vanilla { child, stdin, lines: rx, dir: dir.to_path_buf(), recent: Default::default(), clean: false };
        v.wait_for(|l| l.contains("Done ("), Duration::from_secs(180)).expect("vanilla server start");
        v
    }
    fn cmd(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }
    fn wait_for(&mut self, pred: impl Fn(&str) -> bool, timeout: Duration) -> Option<String> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            match self.lines.recv_timeout(Duration::from_millis(50)) {
                Ok(l) => {
                    if self.recent.len() >= 20 {
                        self.recent.pop_front();
                    }
                    self.recent.push_back(l.clone());
                    if pred(&l) {
                        return Some(l);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return None,
            }
        }
        None
    }
    /// Drain pending output, run a command and wait for a line containing `expect`.
    fn cmd_expect(&mut self, line: &str, expect: &str) -> String {
        while self.lines.try_recv().is_ok() {}
        self.cmd(line);
        match self.wait_for(|l| l.contains(expect), Duration::from_secs(60)) {
            Some(l) => l,
            None => panic!(
                "vanilla: no '{expect}' after '{line}'; recent output:\n{}",
                self.recent.iter().cloned().collect::<Vec<_>>().join("\n")
            ),
        }
    }
    fn game_time(&mut self) -> i64 {
        // 26.3: "The game time is N tick(s)"
        let l = self.cmd_expect("time query gametime", "The game time is ");
        l.rsplit("The game time is ").next().and_then(|t| t.split_whitespace().next()).and_then(|t| t.parse().ok()).expect("game time")
    }
    /// `/tick step 1` and wait until the stepped tick ran.
    fn step(&mut self) {
        let t = self.game_time();
        self.cmd_expect("tick step 1", "Stepping 1 tick");
        let end = Instant::now() + Duration::from_secs(30);
        while self.game_time() <= t {
            assert!(Instant::now() < end, "vanilla tick step did not run");
        }
    }
    /// Block states in a box after `save-all flush` (region files).
    fn snapshot(&mut self, min: (i32, i32, i32), max: (i32, i32, i32), biomes: &Vec<String>) -> Vec<BlockState> {
        self.cmd_expect("save-all flush", "Saved the game");
        let region = mc_anvil::RegionStorage::new(self.dir.join("world/dimensions/minecraft/overworld/region"), false);
        let mut chunks = std::collections::HashMap::new();
        for cx in (min.0 >> 4)..=(max.0 >> 4) {
            for cz in (min.2 >> 4)..=(max.2 >> 4) {
                let nbt = region.read(cx, cz).expect("region read").expect("chunk present");
                let data = mc_anvil::ChunkData::from_nbt(nbt, -64, 384, biomes).expect("chunk nbt");
                chunks.insert(ChunkPos::new(cx, cz), data);
            }
        }
        let mut out = Vec::new();
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                for z in min.2..=max.2 {
                    let c = &chunks[&ChunkPos::new(x >> 4, z >> 4)];
                    out.push(c.chunk.get_block((x & 15) as u32, y, (z & 15) as u32));
                }
            }
        }
        out
    }
    fn stop(mut self) {
        self.clean = true;
        self.shutdown();
    }
    fn shutdown(&mut self) {
        let _ = writeln!(self.stdin, "stop");
        let _ = self.stdin.flush();
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.clean {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn mcrs_snapshot(w: &TestWorld, min: (i32, i32, i32), max: (i32, i32, i32)) -> Vec<BlockState> {
    let mut out = Vec::new();
    for x in min.0..=max.0 {
        for y in min.1..=max.1 {
            for z in min.2..=max.2 {
                out.push(w.block(x, y, z));
            }
        }
    }
    out
}

/// Result of one scenario: (compared ticks, ticks with the whole box identical, compared block
/// states, differing block states, first differences).
pub struct Report {
    pub name: &'static str,
    pub ticks: usize,
    pub exact_ticks: usize,
    pub blocks: usize,
    pub diff_blocks: usize,
    pub first: Vec<String>,
}

fn positions(min: (i32, i32, i32), max: (i32, i32, i32)) -> Vec<(i32, i32, i32)> {
    let mut v = Vec::new();
    for x in min.0..=max.0 {
        for y in min.1..=max.1 {
            for z in min.2..=max.2 {
                v.push((x, y, z));
            }
        }
    }
    v
}

/// Run all scenarios on both servers and compare.
pub fn run_all(scenarios: &[Scenario]) -> Vec<Report> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-b/vanilla");
    let mut w = TestWorld::flat(3).expect("server.jar");
    let biomes = w.g.shared.data.biome_names.clone();
    let mut v = Vanilla::start(&root, 25820);
    for c in ["gamerule random_tick_speed 0", "gamerule spawn_mobs false", "gamerule advance_weather false", "gamerule advance_time false"]
    {
        v.cmd(c);
    }
    v.cmd_expect(&format!("forceload add {} {} {} {}", AREA.0, AREA.1, AREA.2, AREA.3), "force loaded");
    // a failing `execute if` prints nothing on the 26.3 console: poll for "Test passed"
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        while v.lines.try_recv().is_ok() {}
        v.cmd(&format!("execute if loaded {} -60 {} if loaded {} -60 {}", AREA.0, AREA.1, AREA.2, AREA.3));
        if v.wait_for(|l| l.contains("Test passed"), Duration::from_secs(2)).is_some() {
            break;
        }
        assert!(Instant::now() < end, "vanilla forceload did not load");
    }
    v.cmd_expect("tick freeze", "frozen");
    w.run("tick freeze");
    let mut reports = Vec::new();
    for sc in scenarios {
        for c in &sc.setup {
            v.cmd(c);
            w.run(c);
        }
        let pos = positions(sc.min, sc.max);
        let mut rep = Report { name: sc.name, ticks: 0, exact_ticks: 0, blocks: 0, diff_blocks: 0, first: Vec::new() };
        for t in 0..=sc.ticks {
            if t > 0 {
                if let Some((_, cmds)) = sc.actions.iter().find(|a| a.0 == t) {
                    for c in cmds {
                        v.cmd(c);
                        w.run(c);
                    }
                }
                v.step();
                w.run("tick step 1");
                w.tick();
            }
            if t < sc.compare_from {
                continue;
            }
            let a = v.snapshot(sc.min, sc.max, &biomes);
            let b = mcrs_snapshot(&w, sc.min, sc.max);
            let mut diffs = 0;
            for (i, (x, y)) in a.iter().zip(&b).enumerate() {
                if x != y {
                    diffs += 1;
                    if rep.first.len() < 12 {
                        let p = pos[i];
                        rep.first.push(format!("tick {t} at {p:?}: vanilla {x} mcrs {y}"));
                    }
                }
            }
            rep.ticks += 1;
            rep.blocks += a.len();
            rep.diff_blocks += diffs;
            if diffs == 0 {
                rep.exact_ticks += 1;
            }
        }
        println!(
            "[difftest] {:22} ticks {:4}  exact {:4} ({:6.2} %)  blocks {:7}  differing {:5} ({:7.4} % match)",
            rep.name,
            rep.ticks,
            rep.exact_ticks,
            100.0 * rep.exact_ticks as f64 / rep.ticks.max(1) as f64,
            rep.blocks,
            rep.diff_blocks,
            100.0 * (1.0 - rep.diff_blocks as f64 / rep.blocks.max(1) as f64)
        );
        for f in &rep.first {
            println!("[difftest]     {f}");
        }
        reports.push(rep);
    }
    v.stop();
    reports
}

#[test]
#[ignore]
fn vanilla_block_scenarios() {
    if jar().is_none() {
        return;
    }
    let reports = run_all(&scenarios());
    let total: usize = reports.iter().map(|r| r.ticks).sum();
    let exact: usize = reports.iter().map(|r| r.exact_ticks).sum();
    println!("[difftest] total: {exact}/{total} ticks identical");
}
