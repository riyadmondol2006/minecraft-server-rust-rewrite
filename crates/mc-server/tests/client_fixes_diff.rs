//! Differential test of the gameplay fixes found with real clients (docs/client-compatibility.md):
//! the same console commands and protocol-client session on the official 26.3 server and on mcrs.
//! Opt-in (launches Java):
//! `cargo test -p mc-server --test client_fixes_diff -- --ignored --nocapture --test-threads=1`
//!
//! Checked on both servers: `/give` feedback text with translated item names, the advancement
//! chat line *before* the `/give` feedback, `/tp` feedback with `%f` coordinates, `/execute in
//! <dim> run tp <target> <x y z> <yaw pitch>` (dimension + rotation), the recipe book entries a
//! client receives when a recipe unlocks (display ids + notification / highlight flags), a new
//! chicken's egg timer (`EggLayTime` 6000..12000). Ports 25925-25926, worlds in
//! `run/gameplay-l2/`.

#[path = "a2_common/mod.rs"]
mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, numbers};
use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play;

fn run_dir() -> std::path::PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-l2");
    std::fs::create_dir_all(&base).unwrap();
    base
}

struct Side {
    srv: Server,
    c: Client,
    /// raw RecipeBookAdd bodies received by the client
    recipe_adds: Vec<Vec<u8>>,
}

impl Side {
    fn start(vanilla: bool, port: u16, dir: &Path) -> Option<Side> {
        let mut srv = if vanilla { Server::vanilla(dir, port)? } else { Server::mcrs(dir, port)? };
        srv.script(&["gamerule spawn_mobs false", "gamerule advance_time false"]);
        let mut log = SessionLog::default();
        let c = Client::join("127.0.0.1", port, "Tester", &mut log).expect("join");
        let mut s = Side { srv, c, recipe_adds: Vec::new() };
        s.pump(2000);
        s.recipe_adds.clear();
        Some(s)
    }
    /// Read packets for `ms`, answering keep-alives / teleports, keeping RecipeBookAdd bodies.
    fn pump(&mut self, ms: u64) {
        self.c.set_timeout(Some(Duration::from_millis(50)));
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            match self.c.recv() {
                Ok(Some((id, body))) => {
                    if id == mc_data::packets::play::clientbound::RECIPE_BOOK_ADD {
                        self.recipe_adds.push(body.clone());
                    }
                    if let Ok(p) = play::Clientbound::decode(id, &body) {
                        match p {
                            play::Clientbound::KeepAlive(k) => {
                                let _ = self.c.send(&play::KeepAlivePlay { id: k.id });
                            }
                            play::Clientbound::PlayerPosition(t) => {
                                let _ = self.c.send(&play::AcceptTeleportation {
                                    id: t.teleport_id,
                                    x: t.change.pos.x,
                                    y: t.change.pos.y,
                                    z: t.change.pos.z,
                                    y_rot: t.change.y_rot,
                                    x_rot: t.change.x_rot,
                                });
                                let _ = self.c.send(&play::PlayerLoaded {});
                            }
                            play::Clientbound::ChunkBatchFinished(_) => {
                                let _ = self.c.send(&play::ChunkBatchReceived { desired_chunks_per_tick: 64.0 });
                            }
                            play::Clientbound::PingPlay(p) => {
                                let _ = self.c.send(&play::PongPlay { id: p.id });
                            }
                            _ => {}
                        }
                    }
                }
                Ok(None) => {}
                Err(_) => {}
            }
            let _ = self.c.send(&play::ClientTickEnd {});
        }
    }
    /// Run a console command and return the console lines it produced (within `ms`).
    fn console_lines(&mut self, cmd: &str, ms: u64) -> Vec<String> {
        self.srv.drain();
        let start = self.srv.log.len();
        self.srv.console(cmd);
        self.pump(ms);
        self.srv.drain();
        let out = self.srv.log[start..].to_vec();
        if std::env::var_os("FIX_DEBUG").is_some() {
            for l in &out {
                eprintln!("[{}] {cmd} → {l}", self.srv.name);
            }
        }
        out
    }
}

/// The text after the log prefix (`[..]: ` / mcrs ` INFO … : `), trimmed.
fn message(line: &str) -> String {
    let l = line.rsplit_once("]: ").map(|x| x.1).unwrap_or(line);
    let l = l.rsplit_once(" INFO ").map(|x| x.1).unwrap_or(l);
    let l = l.split_once(": ").filter(|(a, _)| a.contains("mc_server") || a.contains("mcrs")).map(|x| x.1).unwrap_or(l);
    // vanilla 26.3 logs system messages as "System chat: …"
    let l = l.trim();
    l.strip_prefix("System chat: ").unwrap_or(l).to_owned()
}

/// RecipeBookAdd body → (display ids, flags) of its entries, and the replace flag. Entries are
/// skipped generically by re-encoding: we only read the leading id of each entry through the
/// vanilla layout (id, display, group, category, requirements, flags) — parsed with a small reader.
fn recipe_add_summary(body: &[u8]) -> (Vec<(i32, u8)>, bool) {
    let mut r = Reader { b: body, i: 0 };
    let n = r.varint();
    let mut out = Vec::new();
    for _ in 0..n {
        let id = r.varint();
        r.skip_display();
        let _group = r.varint();
        let _category = r.varint();
        if r.u8() != 0 {
            let k = r.varint();
            for _ in 0..k {
                r.holder_set();
            }
        }
        let flags = r.u8();
        out.push((id, flags));
    }
    let replace = r.u8() != 0;
    (out, replace)
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> u8 {
        let v = self.b[self.i];
        self.i += 1;
        v
    }
    fn varint(&mut self) -> i32 {
        let mut v = 0i32;
        for s in 0..5 {
            let b = self.u8();
            v |= ((b & 0x7F) as i32) << (7 * s);
            if b & 0x80 == 0 {
                break;
            }
        }
        v
    }
    fn holder_set(&mut self) {
        let n = self.varint();
        if n == 0 {
            let len = self.varint() as usize;
            self.i += len;
        } else {
            for _ in 0..n - 1 {
                self.varint();
            }
        }
    }
    fn stack_template(&mut self) {
        self.varint();
        self.varint();
        let added = self.varint();
        let removed = self.varint();
        assert!(added == 0, "component values cannot be skipped by this reader");
        for _ in 0..removed {
            self.varint();
        }
    }
    /// SlotDisplay (types used by the scenario's recipes)
    fn slot(&mut self) {
        let ty = self.varint();
        match mc_data::registries::SLOT_DISPLAY.name_of(ty as u32).unwrap_or("") {
            "minecraft:empty" | "minecraft:any_fuel" => {}
            "minecraft:item" => {
                self.varint();
            }
            "minecraft:item_stack" => self.stack_template(),
            "minecraft:tag" => self.holder_set(),
            "minecraft:with_remainder" | "minecraft:dyed" => {
                self.slot();
                self.slot();
            }
            "minecraft:with_any_potion" => self.slot(),
            "minecraft:composite" => {
                let n = self.varint();
                for _ in 0..n {
                    self.slot();
                }
            }
            other => panic!("slot display {other} not handled by the test reader"),
        }
    }
    fn skip_display(&mut self) {
        let ty = self.varint();
        match mc_data::registries::RECIPE_DISPLAY.name_of(ty as u32).unwrap_or("") {
            "minecraft:crafting_shapeless" => {
                let n = self.varint();
                for _ in 0..n {
                    self.slot();
                }
                self.slot();
                self.slot();
            }
            "minecraft:crafting_shaped" => {
                self.varint();
                self.varint();
                let n = self.varint();
                for _ in 0..n {
                    self.slot();
                }
                self.slot();
                self.slot();
            }
            "minecraft:furnace" => {
                for _ in 0..4 {
                    self.slot();
                }
                self.varint();
                self.i += 4;
            }
            "minecraft:stonecutter" => {
                for _ in 0..3 {
                    self.slot();
                }
            }
            "minecraft:smithing" => {
                for _ in 0..5 {
                    self.slot();
                }
            }
            other => panic!("recipe display {other} not handled"),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Results {
    give_lines: Vec<String>,
    diamond_order: Vec<String>,
    tp_line: Vec<String>,
    execute_tp: Vec<String>,
    nether_rotation: Vec<f64>,
    nether_dimension: String,
    recipe_entries: Vec<(i32, u8)>,
    recipe_replace: Vec<bool>,
    egg_timer_in_range: bool,
}

fn scenario(s: &mut Side) -> Results {
    s.srv.script(&["gamemode survival Tester", "clear Tester"]);
    s.pump(500);
    // (5) translated item names in the give feedback
    let lines = s.console_lines("give Tester minecraft:cobblestone 16", 800);
    let give_lines: Vec<String> = lines.iter().map(|l| message(l)).filter(|m| m.starts_with("Gave ")).collect();
    // (6) the advancement line comes before the give feedback
    let lines = s.console_lines("give Tester minecraft:diamond 1", 800);
    let diamond_order: Vec<String> =
        lines.iter().map(|l| message(l)).filter(|m| m.starts_with("Gave ") || m.contains("advancement")).collect();
    // (4) /tp feedback with %f
    let lines = s.console_lines("tp Tester 0.5 151 0.5", 800);
    let tp_line: Vec<String> = lines.iter().map(|l| message(l)).filter(|m| m.starts_with("Teleported")).collect();
    // (1) execute in <dim> run tp with rotation
    let lines = s.console_lines("execute in minecraft:the_nether run tp Tester 10.5 80 10.5 90 45", 1500);
    let execute_tp: Vec<String> = lines.iter().map(|l| message(l)).filter(|m| m.starts_with("Teleported")).collect();
    let rot = s.srv.query("data get entity Tester Rotation");
    let dim = s.srv.query("data get entity Tester Dimension");
    s.console_lines("execute in minecraft:overworld run tp Tester 0.5 -60 0.5", 1500);
    // (2) a recipe unlocks: the advancement reward sends RecipeBookAdd with the notification flag
    s.recipe_adds.clear();
    s.console_lines("give Tester minecraft:oak_log 1", 1200);
    let mut recipe_entries = Vec::new();
    let mut recipe_replace = Vec::new();
    for b in &s.recipe_adds {
        let (e, r) = recipe_add_summary(b);
        recipe_entries.extend(e);
        recipe_replace.push(r);
    }
    recipe_entries.sort();
    // (3) a new chicken's egg timer
    s.console_lines("summon minecraft:chicken 3.5 -60 3.5", 600);
    let egg = numbers(&s.srv.query("data get entity @e[type=minecraft:chicken,limit=1] EggLayTime")).first().copied().unwrap_or(-1.0);
    Results {
        give_lines,
        diamond_order,
        tp_line,
        execute_tp,
        nether_rotation: numbers(&rot),
        nether_dimension: dim,
        recipe_entries,
        recipe_replace,
        egg_timer_in_range: (6000.0..12000.0).contains(&egg),
    }
}

#[test]
#[ignore = "launches the official server (Java); run with --ignored"]
fn client_fixes_match_vanilla() {
    let base = run_dir();
    let vdir = tempfile::tempdir_in(&base).unwrap();
    let mdir = tempfile::tempdir_in(&base).unwrap();
    let Some(mut v) = Side::start(true, 25925, vdir.path()) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let mut m = Side::start(false, 25926, mdir.path()).unwrap();
    let vr = scenario(&mut v);
    let mr = scenario(&mut m);
    eprintln!("vanilla: {vr:#?}\nmcrs:    {mr:#?}");
    let problems = m.srv.problems();
    v.srv.stop();
    m.srv.stop();
    assert!(problems.is_empty(), "mcrs errors: {problems:?}");
    assert!(!vr.recipe_entries.is_empty(), "vanilla unlocked a recipe");
    assert!(vr.egg_timer_in_range && mr.egg_timer_in_range, "egg timers in 6000..12000");
    assert_eq!(vr, mr);
}
