//! Gameplay end-to-end tests against the real `mcrs` binary: survival break → item drop →
//! pickup, player collision, inventory clicks/drag with state ids, chest open/put/take/persist,
//! falling sand, entity tracking between two clients, Nether change via command.
//! Needs the official `server.jar` at the repository root (skipped otherwise).
//! Ports 25770-25779 (gameplay-architecture range).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb, HashedStack};
use mc_protocol::types::{BlockPos, Direction, Hand, ItemStack};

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
        if !dir.join("server.properties").exists() {
            std::fs::write(
                dir.join("server.properties"),
                format!(
                    "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\n\
                     level-seed=42\nlevel-type=minecraft\\:flat\nspawn-protection=0\nenforce-secure-profile=false\n"
                ),
            )
            .unwrap();
        }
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
        s.wait_for("Done (", Duration::from_secs(90));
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

fn join(port: u16, name: &str) -> (Client, SessionLog) {
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let c = Client::join("127.0.0.1", port, name, &mut log).unwrap_or_else(|e| panic!("{name} join failed: {e}"));
    (c, log)
}

fn tick(c: &mut Client, log: &mut SessionLog, ms: u64) {
    c.play_for(Duration::from_millis(ms), log).expect("play");
    assert!(log.disconnect.is_none(), "unexpected disconnect: {:?}", log.disconnect);
}

/// Run both clients for about `ms`.
fn both(a: &mut (Client, SessionLog), b: &mut (Client, SessionLog), ms: u64) {
    let steps = (ms / 100).max(1);
    for _ in 0..steps {
        tick(&mut a.0, &mut a.1, 50);
        tick(&mut b.0, &mut b.1, 50);
    }
}

fn has<F: Fn(&Cb) -> bool>(log: &SessionLog, f: F) -> bool {
    log.packets.iter().any(f)
}

fn item(name: &str) -> i32 {
    mc_data::registries::ITEM.id_of(name).unwrap() as i32
}
fn state(s: &str) -> i32 {
    mc_data::BlockState::parse(s).unwrap().0 as i32
}
fn entity_type(name: &str) -> i32 {
    mc_data::registries::ENTITY_TYPE.id_of(name).unwrap() as i32
}

/// Last state id the server sent for container `id`.
fn last_state_id(log: &SessionLog, id: i32) -> i32 {
    log.packets
        .iter()
        .rev()
        .find_map(|p| match p {
            Cb::ContainerSetSlot(s) if s.container_id == id => Some(s.state_id),
            Cb::ContainerSetContent(s) if s.container_id == id => Some(s.state_id),
            _ => None,
        })
        .expect("a state id")
}

fn hashed(item: i32, count: i32) -> Option<HashedStack> {
    Some(HashedStack { item, count, added: vec![], removed: vec![] })
}

#[allow(clippy::too_many_arguments)] // mirrors the packet fields
fn click(
    c: &mut Client,
    container: i32,
    state_id: i32,
    slot: i16,
    button: i8,
    input: i32,
    changed: Vec<(i16, Option<HashedStack>)>,
    carried: Option<HashedStack>,
) {
    c.send(&play::ContainerClick { container_id: container, state_id, slot, button, input, changed, carried }).unwrap();
}

fn use_on(c: &mut Client, pos: BlockPos, face: Direction, seq: i32) {
    c.send(&play::UseItemOn {
        hand: Hand::Main,
        hit: play::BlockHit { pos, face, cursor: (0.5, 1.0, 0.5), inside: false, world_border: false },
        sequence: seq,
    })
    .unwrap();
}

fn act(c: &mut Client, action: i32, pos: BlockPos, seq: i32) {
    c.send(&play::PlayerAction { action, pos, direction: 1, sequence: seq }).unwrap();
}

fn move_to(c: &mut Client, x: f64, y: f64, z: f64) {
    c.send(&play::MovePlayerPos { x, y, z, flags: 1 }).unwrap();
    c.send(&play::ClientTickEnd {}).unwrap();
}

#[test]
fn gameplay_core_end_to_end() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let port = 25770;
    let mut srv = Server::start(dir.path(), port, &jar);
    // vanilla PlayerSpawnFinder spreads new players over `respawn_radius` (default 10) blocks;
    // this test needs everyone on the spawn block (qa agent, docs/qa-findings.md QA-3)
    srv.console("gamerule respawn_radius 0");
    srv.wait_for("is now set to", Duration::from_secs(10));
    let mut alice = join(port, "Alice");
    let mut bob = join(port, "Bob");
    both(&mut alice, &mut bob, 2000);
    let alice_id = alice.1.login.as_ref().unwrap().player_id;
    let bob_id = bob.1.login.as_ref().unwrap().player_id;
    srv.console("op Alice");
    both(&mut alice, &mut bob, 300);
    alice.0.command("gamemode creative").unwrap();
    both(&mut alice, &mut bob, 300);

    // ---- survival break → item drop → pickup; the item is tracked by both clients ----------
    let item_type = entity_type("minecraft:item");
    let grass = BlockPos::new(2, -61, 0);
    act(&mut bob.0, play::player_action::START_DESTROY_BLOCK, grass, 1);
    both(&mut alice, &mut bob, 1300);
    act(&mut bob.0, play::player_action::STOP_DESTROY_BLOCK, grass, 2);
    both(&mut alice, &mut bob, 600);
    let at = |p: &Cb, pos: BlockPos, s: i32| matches!(p, Cb::BlockUpdate(b) if b.pos == pos && b.state == s);
    assert!(has(&alice.1, |p| at(p, grass, 0)), "alice should see the broken grass");
    let item_id = bob
        .1
        .packets
        .iter()
        .find_map(|p| match p {
            Cb::AddEntity(e) if e.entity_type == item_type => Some(e.id),
            _ => None,
        })
        .expect("bob should see the dropped item entity");
    assert!(has(&alice.1, |p| matches!(p, Cb::AddEntity(e) if e.id == item_id)), "alice tracks the item too");
    // step into the hole (the item fell onto the dirt below)
    move_to(&mut bob.0, 2.5, -61.0, 0.5);
    both(&mut alice, &mut bob, 1000);
    assert!(
        has(&bob.1, |p| matches!(p, Cb::TakeItemEntity(t) if t.item_id == item_id && t.player_id == bob_id && t.amount == 1)),
        "bob picks the item up"
    );
    assert!(has(&alice.1, |p| matches!(p, Cb::TakeItemEntity(t) if t.item_id == item_id)), "alice sees the pickup");
    assert!(has(&bob.1, |p| matches!(p, Cb::RemoveEntities(r) if r.ids.contains(&item_id))));
    // vanilla loot (blocks/grass_block): dirt without silk touch (agent B: drops via loot tables)
    let grass_item = item("minecraft:dirt");
    assert!(
        has(
            &bob.1,
            |p| matches!(p, Cb::ContainerSetSlot(s) if s.container_id == 0 && s.slot == 36 && s.item.item == grass_item && s.item.count == 1)
        ),
        "the picked-up item lands in the selected hotbar slot"
    );

    // ---- player collision: walking into a block is rolled back --------------------------------
    move_to(&mut bob.0, 2.5, -60.0, 0.5);
    both(&mut alice, &mut bob, 300);
    alice.0.send(&play::SetCreativeModeSlot { slot: 36, item: ItemStack::new(item("minecraft:stone"), 1) }).unwrap();
    alice.0.send(&play::SetCarriedItem { slot: 0 }).unwrap();
    use_on(&mut alice.0, BlockPos::new(4, -61, 0), Direction::Up, 3);
    both(&mut alice, &mut bob, 400);
    assert!(has(&bob.1, |p| at(p, BlockPos::new(4, -60, 0), state("minecraft:stone"))), "bob sees the wall");
    bob.1.packets.clear();
    move_to(&mut bob.0, 4.5, -60.0, 0.5);
    both(&mut alice, &mut bob, 400);
    assert!(
        has(&bob.1, |p| matches!(p, Cb::PlayerPosition(t) if (t.change.pos.x - 2.5).abs() < 1e-9 && t.change.pos.y == -60.0)),
        "moving into the stone must be rolled back"
    );

    // ---- inventory clicks and drag (QUICK_CRAFT) with state ids ------------------------------
    let stone = item("minecraft:stone");
    srv.console("give Bob minecraft:stone 64");
    both(&mut alice, &mut bob, 500);
    assert!(has(&bob.1, |p| matches!(p, Cb::ContainerSetSlot(s) if s.slot == 37 && s.item.item == stone && s.item.count == 64)));
    let sid = last_state_id(&bob.1, 0);
    bob.1.packets.clear();
    // pick up the 64 stone (client prediction: slot empty, carried 64)
    click(&mut bob.0, 0, sid, 37, 0, 0, vec![(37, None)], hashed(stone, 64));
    // drag over slots 9, 10, 11 (charitable split): start, add ×3, end
    click(&mut bob.0, 0, sid, -999, 0, 5, vec![], hashed(stone, 64));
    for s in [9i16, 10, 11] {
        click(&mut bob.0, 0, sid, s, 1, 5, vec![], hashed(stone, 64));
    }
    click(&mut bob.0, 0, sid, -999, 2, 5, vec![(9, hashed(stone, 21)), (10, hashed(stone, 21)), (11, hashed(stone, 21))], hashed(stone, 1));
    both(&mut alice, &mut bob, 300);
    assert!(
        !has(&bob.1, |p| matches!(p, Cb::ContainerSetSlot(_) | Cb::ContainerSetContent(_) | Cb::SetCursorItem(_))),
        "matching predictions need no correction: {:?}",
        bob.1.packets.iter().filter(|p| matches!(p, Cb::ContainerSetSlot(_) | Cb::ContainerSetContent(_))).collect::<Vec<_>>()
    );
    // a stale state id: the click (drop the carried stone into slot 20) still runs, then the
    // whole menu is resent with the next state id
    click(&mut bob.0, 0, (sid + 100) & 0x7FFF, 20, 0, 0, vec![(20, hashed(stone, 1))], None);
    both(&mut alice, &mut bob, 300);
    let content = bob
        .1
        .packets
        .iter()
        .find_map(|p| match p {
            Cb::ContainerSetContent(c) if c.container_id == 0 => Some(c.clone()),
            _ => None,
        })
        .expect("full resync after a stale state id");
    assert_eq!(content.state_id, (sid + 1) & 0x7FFF);
    for (slot, n) in [(9usize, 21), (10, 21), (11, 21), (20, 1)] {
        assert_eq!((content.items[slot].item, content.items[slot].count), (stone, n), "slot {slot}");
    }
    assert!(content.items[37].count == 0 && content.carried.count == 0);

    // ---- chest: open, put, close (lid events), persists across a restart ---------------------
    let chest_pos = BlockPos::new(0, -60, 3);
    alice.0.send(&play::SetCreativeModeSlot { slot: 36, item: ItemStack::new(item("minecraft:chest"), 1) }).unwrap();
    alice.0.send(&play::SetCreativeModeSlot { slot: 37, item: ItemStack::new(item("minecraft:diamond"), 5) }).unwrap();
    both(&mut alice, &mut bob, 300);
    use_on(&mut alice.0, BlockPos::new(0, -61, 3), Direction::Up, 4);
    both(&mut alice, &mut bob, 400);
    assert!(has(
        &bob.1,
        |p| matches!(p, Cb::BlockUpdate(b) if b.pos == chest_pos && mc_data::BlockState::from_id(b.state as u32).is_some_and(|s| s.block().name() == "minecraft:chest"))
    ));
    alice.1.packets.clear();
    bob.1.packets.clear();
    use_on(&mut alice.0, chest_pos, Direction::Up, 5);
    both(&mut alice, &mut bob, 400);
    let open = alice
        .1
        .packets
        .iter()
        .find_map(|p| match p {
            Cb::OpenScreen(o) => Some(o.clone()),
            _ => None,
        })
        .expect("the chest menu opens");
    assert_eq!(open.menu, mc_data::registries::MENU.id_of("minecraft:generic_9x3").unwrap() as i32);
    assert_eq!(open.title.to_plain(), "container.chest");
    let cid = open.container_id;
    assert!(has(&alice.1, |p| matches!(p, Cb::ContainerSetContent(c) if c.container_id == cid && c.items.len() == 63)));
    assert!(has(&bob.1, |p| matches!(p, Cb::BlockEvent(e) if e.pos == chest_pos && e.b0 == 1 && e.b1 == 1)), "lid opens for others");
    let diamond = item("minecraft:diamond");
    let sid = last_state_id(&alice.1, cid);
    // hotbar slot 1 is menu slot 27 + 27 + 1
    click(&mut alice.0, cid, sid, 55, 0, 0, vec![(55, None)], hashed(diamond, 5));
    click(&mut alice.0, cid, sid, 0, 0, 0, vec![(0, hashed(diamond, 5))], None);
    alice.0.send(&play::ContainerClose { container_id: cid }).unwrap();
    both(&mut alice, &mut bob, 400);
    assert!(has(&bob.1, |p| matches!(p, Cb::BlockEvent(e) if e.pos == chest_pos && e.b0 == 1 && e.b1 == 0)), "lid closes");

    // ---- falling sand ---------------------------------------------------------------------------
    alice.0.send(&play::SetCreativeModeSlot { slot: 36, item: ItemStack::new(item("minecraft:stone"), 1) }).unwrap();
    both(&mut alice, &mut bob, 200);
    use_on(&mut alice.0, BlockPos::new(3, -61, 3), Direction::Up, 6);
    both(&mut alice, &mut bob, 300);
    alice.0.send(&play::SetCreativeModeSlot { slot: 36, item: ItemStack::new(item("minecraft:sand"), 1) }).unwrap();
    both(&mut alice, &mut bob, 200);
    use_on(&mut alice.0, BlockPos::new(3, -60, 3), Direction::Up, 7);
    both(&mut alice, &mut bob, 300);
    assert!(has(&bob.1, |p| at(p, BlockPos::new(3, -59, 3), state("minecraft:sand"))), "sand stays on its support");
    bob.1.packets.clear();
    act(&mut alice.0, play::player_action::START_DESTROY_BLOCK, BlockPos::new(3, -60, 3), 8);
    both(&mut alice, &mut bob, 1500);
    let falling = entity_type("minecraft:falling_block");
    assert!(
        has(&bob.1, |p| matches!(p, Cb::AddEntity(e) if e.entity_type == falling && e.data == state("minecraft:sand"))),
        "the sand becomes a falling block entity"
    );
    assert!(has(&bob.1, |p| at(p, BlockPos::new(3, -60, 3), state("minecraft:sand"))), "and lands one block lower");

    // ---- dimension change via command -------------------------------------------------------------
    bob.1.packets.clear();
    alice.1.packets.clear();
    alice.0.command("execute in minecraft:the_nether run tp @s 0.5 100 0.5").unwrap();
    both(&mut alice, &mut bob, 2500);
    assert!(
        has(&alice.1, |p| matches!(p, Cb::Respawn(r) if r.spawn.dimension == "minecraft:the_nether")),
        "alice respawns into the nether"
    );
    assert!(alice.1.chunks.len() > 10, "nether chunks are sent");
    assert!(has(&bob.1, |p| matches!(p, Cb::RemoveEntities(r) if r.ids.contains(&alice_id))), "bob stops tracking alice");

    // ---- restart: the chest kept its diamonds ---------------------------------------------------
    drop(alice);
    drop(bob);
    std::thread::sleep(Duration::from_millis(500));
    srv.stop();
    let _srv2 = {
        let srv = Server::start(dir.path(), port, &jar);
        let mut a = join(port, "Alice");
        tick(&mut a.0, &mut a.1, 2000);
        // back to the overworld next to the chest
        a.0.command("execute in minecraft:overworld run tp @s 0.5 -60 1.5").unwrap();
        tick(&mut a.0, &mut a.1, 2500);
        a.1.packets.clear();
        use_on(&mut a.0, chest_pos, Direction::Up, 1);
        tick(&mut a.0, &mut a.1, 600);
        let open =
            a.1.packets
                .iter()
                .find_map(|p| match p {
                    Cb::OpenScreen(o) => Some(o.container_id),
                    _ => None,
                })
                .expect("the chest opens after the restart");
        let content =
            a.1.packets
                .iter()
                .find_map(|p| match p {
                    Cb::ContainerSetContent(c) if c.container_id == open => Some(c.clone()),
                    _ => None,
                })
                .expect("chest contents");
        assert_eq!((content.items[0].item, content.items[0].count), (diamond, 5), "the diamonds persisted");
        // take them back into hotbar slot 2 (menu slot 56)
        let sid = last_state_id(&a.1, open);
        click(&mut a.0, open, sid, 0, 0, 0, vec![(0, None)], hashed(diamond, 5));
        click(&mut a.0, open, sid, 56, 0, 0, vec![(56, hashed(diamond, 5))], None);
        a.0.send(&play::ContainerClose { container_id: open }).unwrap();
        tick(&mut a.0, &mut a.1, 400);
        a.1.packets.clear();
        use_on(&mut a.0, chest_pos, Direction::Up, 2);
        tick(&mut a.0, &mut a.1, 600);
        let content =
            a.1.packets
                .iter()
                .find_map(|p| match p {
                    Cb::ContainerSetContent(c) if c.items.len() == 63 => Some(c.clone()),
                    _ => None,
                })
                .expect("chest contents again");
        assert_eq!(content.items[0].count, 0, "the chest is empty after taking");
        assert_eq!((content.items[56].item, content.items[56].count), (diamond, 5), "the diamonds are in the hotbar");
        drop(a);
        std::thread::sleep(Duration::from_millis(300));
        srv
    };
    _srv2.stop();
}
