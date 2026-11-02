//! Menu end-to-end tests against the real `mcrs` binary with the protocol test client:
//! inventory 2×2 crafting, crafting table, furnace smelting, anvil rename (cost + xp), enchanting
//! table (seeded offers, lapis, levels) and brewing.
//! Needs the official `server.jar` at the repository root (skipped otherwise).
//! Port 25841 (agent C range 25840-25859).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb};
use mc_protocol::types::{BlockPos, Direction, Hand};

fn vanilla_jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.is_file().then(|| p.canonicalize().unwrap())
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Server {
    fn start(dir: &Path, port: u16, jar: &Path) -> Server {
        std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
        std::fs::write(
            dir.join("server.properties"),
            format!(
                "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=3\nsimulation-distance=3\n\
                 level-seed=42\nlevel-type=minecraft\\:flat\nspawn-protection=0\nenforce-secure-profile=false\n"
            ),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_mcrs"))
            .arg("--vanilla")
            .arg(jar)
            .arg("--threads")
            .arg("2")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn mcrs");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                println!("[mcrs] {l}");
                let _ = tx.send(l);
            }
        });
        let s = Server { child, stdin, lines: rx };
        s.wait_for("Done (", Duration::from_secs(120));
        s
    }
    fn wait_for(&self, needle: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(200))
                && l.contains(needle)
            {
                return l;
            }
        }
        panic!("timed out waiting for log line containing {needle:?}");
    }
    fn console(&mut self, cmd: &str) {
        writeln!(self.stdin, "{cmd}").unwrap();
        self.stdin.flush().unwrap();
    }
    fn stop(mut self) {
        self.console("stop");
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Ok(Some(st)) = self.child.try_wait() {
                assert!(st.success(), "mcrs exited with {st}");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        panic!("mcrs did not stop within 30 s");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

struct P {
    c: Client,
    log: SessionLog,
    /// last state id per container (kept across `clear`)
    sids: std::collections::HashMap<i32, i32>,
}

impl P {
    fn tick(&mut self, ms: u64) {
        self.c.play_for(Duration::from_millis(ms), &mut self.log).expect("play");
        assert!(self.log.disconnect.is_none(), "unexpected disconnect: {:?}", self.log.disconnect);
        for p in &self.log.packets {
            match p {
                Cb::ContainerSetSlot(s) => {
                    self.sids.insert(s.container_id, s.state_id);
                }
                Cb::ContainerSetContent(c) => {
                    self.sids.insert(c.container_id, c.state_id);
                }
                _ => {}
            }
        }
    }
    fn cmd(&mut self, s: &str) {
        self.c.command(s).unwrap();
        self.tick(300);
    }
    fn has(&self, f: impl Fn(&Cb) -> bool) -> bool {
        self.log.packets.iter().any(f)
    }
    fn clear(&mut self) {
        self.log.packets.clear();
        self.log.system_messages.clear();
    }
    /// Last state id the server sent for container `id`.
    fn state_id(&self, id: i32) -> i32 {
        self.sids.get(&id).copied().unwrap_or(0)
    }
    /// A click; the client prediction is left empty (the server resyncs what differs).
    fn click(&mut self, container: i32, slot: i16, button: i8, input: i32) {
        let state_id = self.state_id(container);
        self.c
            .send(&play::ContainerClick { container_id: container, state_id, slot, button, input, changed: vec![], carried: None })
            .unwrap();
        self.tick(150);
    }
    /// PICKUP from `from`, PICKUP into `to` (whole stack).
    fn move_stack(&mut self, container: i32, from: i16, to: i16) {
        self.click(container, from, 0, 0);
        self.click(container, to, 0, 0);
    }
    fn use_on(&mut self, pos: BlockPos, seq: i32) {
        self.c
            .send(&play::UseItemOn {
                hand: Hand::Main,
                hit: play::BlockHit { pos, face: Direction::Up, cursor: (0.5, 1.0, 0.5), inside: false, world_border: false },
                sequence: seq,
            })
            .unwrap();
        self.tick(400);
    }
    /// The container id of the last OpenScreen of menu type `menu`.
    fn opened(&self, menu: &str) -> i32 {
        let id = mc_data::registries::MENU.id_of(menu).unwrap() as i32;
        self.log
            .packets
            .iter()
            .rev()
            .find_map(|p| match p {
                Cb::OpenScreen(o) if o.menu == id => Some(o.container_id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {menu} screen opened"))
    }
    fn data(&self, container: i32, id: i16) -> Option<i16> {
        self.log.packets.iter().rev().find_map(|p| match p {
            Cb::ContainerSetData(d) if d.container_id == container && d.id == id => Some(d.value),
            _ => None,
        })
    }
    fn slot_is(&self, container: i32, slot: i16, item: &str, count: i32) -> bool {
        let it = mc_data::registries::ITEM.id_of(item).unwrap() as i32;
        self.has(|p| match p {
            Cb::ContainerSetSlot(s) => s.container_id == container && s.slot == slot && s.item.item == it && s.item.count == count,
            Cb::ContainerSetContent(c) => {
                c.container_id == container && c.items.get(slot as usize).is_some_and(|s| s.item == it && s.count == count)
            }
            _ => false,
        })
    }
    fn in_slots(&self, container: i32, range: std::ops::Range<i16>, item: &str, count: i32) -> bool {
        range.into_iter().any(|s| self.slot_is(container, s, item, count))
    }
    fn said(&self, needle: &str) -> bool {
        self.log.system_messages.iter().any(|m| m.contains(needle))
    }
    fn level(&self) -> i32 {
        self.log
            .packets
            .iter()
            .rev()
            .find_map(|p| match p {
                Cb::SetExperience(x) => Some(x.level),
                _ => None,
            })
            .unwrap_or(-1)
    }
    fn slots_dbg(&self) -> Vec<String> {
        self.log
            .packets
            .iter()
            .filter_map(|p| match p {
                Cb::ContainerSetSlot(s) => Some(format!("set {} #{} {}x{}", s.container_id, s.slot, s.item.item, s.item.count)),
                Cb::ContainerSetContent(c) => Some(format!(
                    "content {} {:?}",
                    c.container_id,
                    c.items.iter().enumerate().filter(|(_, s)| s.count > 0).map(|(i, s)| (i, s.item, s.count)).collect::<Vec<_>>()
                )),
                Cb::SetCursorItem(c) => Some(format!("cursor {}x{}", c.item.item, c.item.count)),
                _ => None,
            })
            .chain(self.log.decode_errors.iter().map(|e| format!("decode error {e:?}")))
            .chain(self.log.system_messages.iter().cloned())
            .collect()
    }
    fn close(&mut self, container: i32) {
        self.c.send(&play::ContainerClose { container_id: container }).unwrap();
        self.tick(200);
    }
}

#[test]
fn menus_end_to_end() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // a world data pack: a macro function and a #minecraft:load function
    let pack = dir.path().join("world/datapacks/mcrs_test");
    std::fs::create_dir_all(pack.join("data/mcrs/function")).unwrap();
    std::fs::create_dir_all(pack.join("data/minecraft/tags/function")).unwrap();
    std::fs::write(pack.join("pack.mcmeta"), r#"{"pack":{"description":"mcrs e2e","min_format":121,"max_format":121}}"#).unwrap();
    std::fs::write(pack.join("data/mcrs/function/greet.mcfunction"), "# greets\n$say Hello $(who) \\\n  from a macro\n").unwrap();
    std::fs::write(
        pack.join("data/mcrs/function/init.mcfunction"),
        "scoreboard objectives add loaded dummy\nscoreboard players set boot loaded 7\n",
    )
    .unwrap();
    std::fs::write(pack.join("data/minecraft/tags/function/load.json"), r#"{"values":["mcrs:init"]}"#).unwrap();
    let port = 25841;
    let mut srv = Server::start(dir.path(), port, &jar);
    // vanilla PlayerSpawnFinder spreads new players over `respawn_radius` (default 10) blocks;
    // this test needs everyone on the spawn block (qa agent, docs/qa-findings.md QA-3)
    srv.console("gamerule respawn_radius 0");
    srv.wait_for("is now set to", Duration::from_secs(10));
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let c = Client::join("127.0.0.1", port, "Alice", &mut log).expect("join");
    let mut a = P { c, log, sids: Default::default() };
    a.tick(2500);
    srv.console("op Alice");
    a.tick(300);
    a.cmd("gamemode survival");
    a.cmd("clear");

    // ---- inventory 2×2 crafting: one oak log → 4 planks, shift-click the result ---------------
    a.clear();
    a.cmd("give Alice minecraft:oak_log 1");
    // hotbar 0 = inventory menu slot 36 → crafting grid slot 1
    a.move_stack(0, 36, 1);
    assert!(a.slot_is(0, 0, "minecraft:oak_planks", 4), "2×2 result: 4 oak planks: {:?}", a.slots_dbg());
    a.clear();
    a.click(0, 0, 0, 1); // QUICK_MOVE the result
    a.tick(200);
    assert!(
        a.slot_is(0, 1, "minecraft:air", 0)
            || a.has(|p| matches!(p, Cb::ContainerSetSlot(s) if s.container_id == 0 && s.slot == 1 && s.item.count == 0)),
        "the log is consumed"
    );
    assert!(a.in_slots(0, 9..45, "minecraft:oak_planks", 4), "the planks land in the inventory: {:?}", a.slots_dbg());

    // ---- crafting table: 2 planks (vertical) → 4 sticks ---------------------------------------
    a.cmd("clear");
    let table = BlockPos::new(1, -60, 1);
    a.cmd("setblock 1 -60 1 minecraft:crafting_table");
    a.cmd("give Alice minecraft:oak_planks 2");
    a.clear();
    a.use_on(table, 1);
    let id = a.opened("minecraft:crafting");
    // hotbar 0 is slot 37 in the crafting menu (result 0, grid 1-9, main 10-36, hotbar 37-45):
    // put one plank in grid slot 1 (right click) and the other in slot 4
    a.click(id, 37, 0, 0);
    a.click(id, 1, 1, 0);
    a.click(id, 4, 1, 0);
    assert!(a.slot_is(id, 0, "minecraft:stick", 4), "table result: 4 sticks");
    a.click(id, 0, 0, 1);
    assert!(a.in_slots(id, 10..46, "minecraft:stick", 4), "sticks moved to the inventory: {:?}", a.slots_dbg());
    a.close(id);

    // ---- furnace: raw gold + coal → gold ingot (tick sprint; 1.0 xp → always one orb) -----------------------------------
    a.cmd("clear");
    let furnace = BlockPos::new(2, -60, 1);
    a.cmd("setblock 2 -60 1 minecraft:furnace[facing=north]");
    a.cmd("give Alice minecraft:raw_gold 1");
    a.cmd("give Alice minecraft:coal 1");
    a.clear();
    a.use_on(furnace, 2);
    let id = a.opened("minecraft:furnace");
    // slots: 0 ingredient, 1 fuel, 2 result, main 3-29, hotbar 30-38
    a.move_stack(id, 30, 0);
    a.move_stack(id, 31, 1);
    a.cmd("tick sprint 260");
    a.tick(4000);
    if !a.slot_is(id, 2, "minecraft:gold_ingot", 1) {
        let dbg = a.slots_dbg();
        a.cmd("data get block 2 -60 1");
        panic!(
            "smelted gold ingot in the result slot: {dbg:?} data={:?} {:?}",
            (0..4).map(|i| a.data(id, i)).collect::<Vec<_>>(),
            a.log.system_messages
        );
    }
    assert!(a.data(id, 1) == Some(1600), "lit total time of coal = 1600: {:?}", a.data(id, 1));
    assert!(a.data(id, 3) == Some(200), "cooking total time = 200: {:?}", a.data(id, 3));
    // take it: the recipe's experience pops out as an orb
    a.clear();
    a.click(id, 2, 0, 1);
    a.tick(300);
    assert!(a.has(|p| matches!(p, Cb::AddEntity(e) if e.entity_type == mc_data::registries::ENTITY_TYPE.id_of("minecraft:experience_orb").unwrap() as i32)), "smelting xp orb");
    a.close(id);

    // ---- anvil: rename a sword for 1 level ----------------------------------------------------
    a.cmd("clear");
    a.clear();
    a.cmd("xp set Alice 3 levels");
    assert_eq!(a.level(), 3, "xp set: {:?}", a.log.system_messages);
    let anvil = BlockPos::new(3, -60, 1);
    a.cmd("setblock 3 -60 1 minecraft:anvil");
    a.cmd("give Alice minecraft:diamond_sword 1");
    a.clear();
    a.use_on(anvil, 3);
    let id = a.opened("minecraft:anvil");
    // slots: 0 input, 1 addition, 2 result, main 3-29, hotbar 30-38
    a.move_stack(id, 30, 0);
    a.c.send(&play::RenameItem { name: "Blade".into() }).unwrap();
    a.tick(300);
    assert_eq!(a.data(id, 0), Some(1), "renaming costs one level");
    a.clear();
    a.click(id, 2, 0, 1); // shift-click the renamed sword
    a.tick(300);
    assert_eq!(a.level(), 2, "one level was paid: {:?}", a.slots_dbg());
    a.close(id);
    a.clear();
    a.cmd("data get entity Alice Inventory");
    assert!(a.said("Blade"), "the sword is named: {:?}", a.log.system_messages);

    // ---- enchanting table: the offers for the player's seed, lapis + levels paid --------------
    a.cmd("clear");
    a.cmd("xp set Alice 30 levels");
    let table = BlockPos::new(4, -60, 1);
    a.cmd("setblock 4 -60 1 minecraft:enchanting_table");
    a.cmd("give Alice minecraft:iron_pickaxe 1");
    a.cmd("give Alice minecraft:lapis_lazuli 3");
    a.clear();
    a.use_on(table, 4);
    let id = a.opened("minecraft:enchantment");
    // slots: 0 item, 1 lapis, main 2-28, hotbar 29-37
    a.move_stack(id, 29, 0);
    a.move_stack(id, 30, 1);
    a.tick(300);
    let res = mc_server::item::resources::install_vanilla_for_tests().expect("vanilla data");
    let pick = mc_server::item::ItemStack::of("minecraft:iron_pickaxe", 1).unwrap();
    // a new player's enchantment seed is 0 (vanilla: XpSeed is only randomised on load)
    let (costs, clues, levels) = mc_server::menu::enchanting::offers(0, 0, &pick);
    for i in 0..3 {
        assert_eq!(a.data(id, i as i16), Some(costs[i] as i16), "cost {i}");
        assert_eq!(a.data(id, 4 + i as i16), Some(clues[i] as i16), "clue {i}");
        assert_eq!(a.data(id, 7 + i as i16), Some(levels[i] as i16), "level clue {i}");
    }
    assert_eq!(a.data(id, 3), Some(0), "the seed slot");
    let _ = res;
    a.clear();
    a.c.send(&play::ContainerButtonClick { container_id: id, button_id: 0 }).unwrap();
    a.tick(400);
    assert_eq!(a.level(), 29, "the first offer costs one level");
    assert!(a.slot_is(id, 1, "minecraft:lapis_lazuli", 2), "one lapis paid");
    a.close(id);

    // ---- brewing stand: water bottle + nether wart → awkward potion ---------------------------
    a.cmd("clear");
    let stand = BlockPos::new(5, -60, 1);
    a.cmd("setblock 5 -60 1 minecraft:brewing_stand");
    a.cmd("give Alice minecraft:potion[minecraft:potion_contents={potion:\"minecraft:water\"}] 1");
    a.cmd("give Alice minecraft:nether_wart 1");
    a.cmd("give Alice minecraft:blaze_powder 1");
    a.clear();
    a.use_on(stand, 5);
    let id = a.opened("minecraft:brewing_stand");
    // slots: bottles 0-2, ingredient 3, fuel 4, main 5-31, hotbar 32-40
    a.move_stack(id, 32, 0);
    a.move_stack(id, 33, 3);
    a.move_stack(id, 34, 4);
    a.tick(300);
    assert_eq!(a.data(id, 1), Some(19), "blaze powder gives 20 uses, one started");
    a.cmd("tick sprint 450");
    a.tick(4000);
    a.close(id);
    a.clear();
    a.cmd("data get block 5 -60 1 Items");
    assert!(a.said("minecraft:awkward"), "the water bottle became an awkward potion: {:?}", a.log.system_messages);

    // ---- eating: a golden apple (can always eat) applies its effects after 32 ticks ----------
    a.cmd("clear");
    a.cmd("give Alice minecraft:golden_apple 2");
    a.c.send(&play::SetCarriedItem { slot: 0 }).unwrap();
    a.clear();
    a.c.send(&play::UseItem { hand: Hand::Main, sequence: 9, y_rot: 0.0, x_rot: 0.0 }).unwrap();
    a.tick(2500);
    a.clear();
    a.cmd("data get entity Alice active_effects");
    assert!(a.said("minecraft:absorption") && a.said("minecraft:regeneration"), "golden apple effects: {:?}", a.log.system_messages);
    a.clear();
    a.cmd("data get entity Alice Inventory");
    assert!(a.said("count: 1") && a.said("minecraft:golden_apple"), "one apple left: {:?}", a.log.system_messages);

    // ---- data-pack functions: #minecraft:load ran at startup; a macro function ---------------
    a.clear();
    a.cmd("scoreboard players get boot loaded");
    assert!(a.said("7"), "the load function set the score: {:?}", a.log.system_messages);
    a.clear();
    a.cmd("function mcrs:greet {who:\"Alice\"}");
    a.tick(300);
    // vanilla SayCommand: a `say_command` chat message (unsigned → disguised chat)
    assert!(
        a.has(|p| matches!(p, Cb::DisguisedChat(c) if c.message.to_plain() == "Hello Alice from a macro")),
        "macro function output: {:?}",
        a.log.system_messages
    );
    a.clear();
    a.cmd("function mcrs:greet");
    assert!(
        a.said("commands.function.error.missing_arguments") || a.log.system_messages.iter().any(|m| m.contains("Missing arguments")),
        "a macro needs arguments: {:?}",
        a.log.system_messages
    );

    // ---- advancements: a crafting table in the inventory grants story/root (+ toast packet) ---
    let before = a.log.count("play", "minecraft:update_advancements");
    a.cmd("give Alice minecraft:crafting_table 1");
    a.tick(1000);
    assert!(a.log.count("play", "minecraft:update_advancements") > before, "an UpdateAdvancements packet after the first advancement");
    a.clear();
    a.cmd("advancement test Alice minecraft:story/root");
    srv.stop();
    let file = std::fs::read_dir(dir.path().join("world/advancements"))
        .expect("advancements dir")
        .next()
        .expect("a progress file")
        .unwrap()
        .path();
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(json["minecraft:story/root"]["done"], serde_json::json!(true), "story/root saved as done: {json}");
    assert!(json["DataVersion"].is_number());
}
