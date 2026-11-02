//! Combat / living-entity end-to-end tests against the real `mcrs` binary (agent A): damage and
//! the health packet, mob effects, /kill → death screen → respawn, fall damage from the
//! client's moves, a summoned zombie chasing and hitting a survival player, player attacks on
//! a mob, food exhaustion. Needs the official `server.jar` at the repository root (skipped
//! otherwise). Ports 25800-25809.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb};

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
                "online-mode=false\nserver-port={port}\nwhite-list=false\nview-distance=4\nsimulation-distance=4\n\
                 level-seed=42\nlevel-type=minecraft\\:flat\nspawn-protection=0\nenforce-secure-profile=false\ndifficulty=normal\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("mcrs.toml"), "[skins]\nenabled = false\n").unwrap();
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

fn join(port: u16, name: &str) -> (Client, SessionLog) {
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let c = Client::join("127.0.0.1", port, name, &mut log).unwrap_or_else(|e| panic!("{name} join failed: {e}"));
    (c, log)
}

/// Run the client for about `ms`, sending a ClientTickEnd every 50 ms like a real client.
fn run(c: &mut (Client, SessionLog), ms: u64) {
    let steps = (ms / 50).max(1);
    for _ in 0..steps {
        c.0.play_for(Duration::from_millis(50), &mut c.1).expect("play");
        c.0.send(&play::ClientTickEnd {}).unwrap();
        assert!(c.1.disconnect.is_none(), "unexpected disconnect: {:?}", c.1.disconnect);
    }
}

/// Packets the test client does not decode are counted under their namespaced registry name.
fn count(log: &SessionLog, name: &str) -> usize {
    log.count("play", name) + log.count("play", &format!("minecraft:{name}"))
}

fn last_health(log: &SessionLog) -> Option<(f32, i32, f32)> {
    log.packets.iter().rev().find_map(|p| match p {
        Cb::SetHealth(h) => Some((h.health, h.food, h.saturation)),
        _ => None,
    })
}

fn move_to(c: &mut Client, x: f64, y: f64, z: f64, on_ground: bool) {
    c.send(&play::MovePlayerPos { x, y, z, flags: on_ground as u8 }).unwrap();
}

fn entity_type(name: &str) -> i32 {
    mc_data::registries::ENTITY_TYPE.id_of(name).unwrap() as i32
}

#[test]
fn combat_end_to_end() {
    let Some(jar) = vanilla_jar() else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let port = 25800;
    let mut srv = Server::start(dir.path(), port, &jar);
    // vanilla PlayerSpawnFinder spreads new players over `respawn_radius` (default 10) blocks;
    // this test needs everyone on the spawn block (qa agent, docs/qa-findings.md QA-3)
    srv.console("gamerule respawn_radius 0");
    srv.wait_for("is now set to", Duration::from_secs(10));
    let mut ann = join(port, "Ann");
    run(&mut ann, 2000);
    let ann_id = ann.1.login.as_ref().unwrap().player_id;
    srv.console("op Ann");
    srv.console("gamerule spawn_mobs false");
    // deterministic health checks (natural regeneration is checked separately below)
    srv.console("gamerule natural_health_regeneration false");
    run(&mut ann, 300);
    // stand on the flat world surface
    move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
    run(&mut ann, 300);

    // ---- /damage → SetHealth ------------------------------------------------------------------
    let (h0, food0, _) = last_health(&ann.1).expect("initial SetHealth");
    assert_eq!(h0, 20.0);
    assert_eq!(food0, 20);
    srv.console("damage Ann 5");
    run(&mut ann, 400);
    let (h, _, _) = last_health(&ann.1).unwrap();
    assert_eq!(h, 15.0, "generic damage 5 on a full-health player");
    assert!(count(&ann.1, "damage_event") >= 1, "damage event sent");
    // `minecraft:generic` is in #no_knockback: vanilla sends no hurt animation for it
    assert_eq!(count(&ann.1, "hurt_animation"), 0, "no knockback/indicateDamage for generic damage");

    // ---- effects ------------------------------------------------------------------------------
    srv.console("effect give Ann minecraft:speed 10 1");
    run(&mut ann, 300);
    assert!(count(&ann.1, "update_mob_effect") >= 1, "UpdateMobEffect for speed");
    assert!(count(&ann.1, "update_attributes") >= 1, "speed modifies movement_speed");
    srv.console("effect clear Ann");
    run(&mut ann, 300);
    assert!(count(&ann.1, "remove_mob_effect") >= 1, "RemoveMobEffect after clear");
    // instant health heals immediately (amplifier 0: 4 HP)
    srv.console("effect give Ann minecraft:instant_health 1 0");
    run(&mut ann, 300);
    let (h, _, _) = last_health(&ann.1).unwrap();
    assert_eq!(h, 19.0, "instant health +4");

    // ---- fall damage from the client's own moves ----------------------------------------------
    // climb 10 blocks like a client would (one block per tick; moving up resets the fall
    // distance), then fall back down
    for i in 1..=10 {
        move_to(&mut ann.0, 0.5, -60.0 + i as f64, 0.5, false);
        run(&mut ann, 50);
    }
    for i in 1..=10 {
        let y = -50.0 - i as f64;
        move_to(&mut ann.0, 0.5, y, 0.5, y <= -60.0);
        run(&mut ann, 50);
    }
    run(&mut ann, 300);
    let (h, _, _) = last_health(&ann.1).unwrap();
    // fall distance 10 → ceil(10 - 3) = 7 damage
    assert_eq!(h, 12.0, "fall damage of a 10-block fall");

    // ---- natural regeneration from saturation (vanilla FoodData.tick: every 10 ticks heal
    // min(saturation, 6) / 6 and add that much exhaustion) ---------------------------------------
    srv.console("gamerule natural_health_regeneration true");
    run(&mut ann, 1200);
    let (h2, food2, sat2) = last_health(&ann.1).unwrap();
    assert!(h2 > 12.0, "saturation regeneration heals ({h2})");
    assert!(sat2 < 5.0 && food2 == 20, "regeneration costs saturation first ({food2}, {sat2})");
    srv.console("gamerule natural_health_regeneration false");
    run(&mut ann, 200);

    // ---- /kill → death screen → respawn -------------------------------------------------------
    srv.console("kill Ann");
    run(&mut ann, 500);
    assert_eq!(last_health(&ann.1).unwrap().0, 0.0, "dead");
    assert!(count(&ann.1, "player_combat_kill") >= 1, "death screen packet");
    let respawns = count(&ann.1, "respawn");
    ann.0.send(&play::ClientCommand { action: 0 }).unwrap();
    run(&mut ann, 1500);
    assert!(count(&ann.1, "respawn") > respawns, "respawn packet after PERFORM_RESPAWN");
    assert_eq!(last_health(&ann.1).unwrap().0, 20.0, "respawned at full health");
    move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
    run(&mut ann, 500);

    // ---- a zombie chases and hits a survival player (night: no sun burning) -------------------
    srv.console("time set night");
    srv.console("summon minecraft:zombie 6.5 -60 0.5");
    run(&mut ann, 600);
    let zombie_type = entity_type("minecraft:zombie");
    let zombie = ann
        .1
        .packets
        .iter()
        .find_map(|p| match p {
            Cb::AddEntity(e) if e.entity_type == zombie_type => Some(e.id),
            _ => None,
        })
        .expect("the zombie is tracked by the player");
    let before = last_health(&ann.1).unwrap().0;
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end && last_health(&ann.1).unwrap().0 >= before {
        // stay put (the client keeps sending its position like a real client)
        move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
        run(&mut ann, 200);
    }
    let after = last_health(&ann.1).unwrap().0;
    assert!(after < before, "the zombie reached and hit the player ({before} → {after})");
    // normal difficulty: zombie attack damage 3 (mob_attack scales with difficulty only on
    // easy/hard), no armor → exactly 3
    assert_eq!(before - after, 3.0, "zombie melee damage on normal difficulty");
    assert!(count(&ann.1, "hurt_animation") >= 1, "mob attacks knock back and indicate damage");
    assert!(
        ann.1.packets.iter().any(|p| matches!(p, Cb::MoveEntityPos(m) if m.id == zombie)
            || matches!(p, Cb::MoveEntityPosRot(m) if m.id == zombie)
            || matches!(p, Cb::EntityPositionSync(m) if m.id == zombie)),
        "zombie movement is synced"
    );

    // ---- the player attacks the zombie ---------------------------------------------------------
    let dmg_before = count(&ann.1, "damage_event");
    ann.0.send(&play::Attack { entity_id: zombie }).unwrap();
    run(&mut ann, 300);
    assert!(count(&ann.1, "damage_event") > dmg_before, "attacking the zombie damages it");
    srv.console("kill @e[type=minecraft:zombie]");
    run(&mut ann, 1600);
    assert!(
        ann.1.packets.iter().any(|p| matches!(p, Cb::RemoveEntities(r) if r.ids.contains(&zombie))),
        "the dead zombie is removed after its death animation"
    );

    // ---- a creeper targets the player, swells for 30 ticks and explodes ------------------------
    // resistance III (−60 %) keeps the player alive at point-blank range
    srv.console("effect give Ann minecraft:resistance 120 2");
    run(&mut ann, 300);
    let before = last_health(&ann.1).unwrap().0;
    let explodes = count(&ann.1, "explode");
    let creeper_type = entity_type("minecraft:creeper");
    srv.console("summon minecraft:creeper 3.0 -60 0.5");
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end && count(&ann.1, "explode") == explodes {
        move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
        run(&mut ann, 200);
    }
    assert!(count(&ann.1, "explode") > explodes, "the creeper swelled and exploded");
    // refill the crater under the player right away and resend the position (the server
    // recomputes "floating" only from move packets; 80 floating ticks = kick)
    srv.console("fill -8 -64 -8 8 -61 8 minecraft:dirt");
    run(&mut ann, 200);
    move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
    run(&mut ann, 400);
    let creeper = ann
        .1
        .packets
        .iter()
        .find_map(|p| match p {
            Cb::AddEntity(e) if e.entity_type == creeper_type => Some(e.id),
            _ => None,
        })
        .expect("the creeper was tracked");
    assert!(
        ann.1.packets.iter().any(|p| matches!(p, Cb::RemoveEntities(r) if r.ids.contains(&creeper))),
        "the creeper is discarded when it explodes"
    );
    let after = last_health(&ann.1).unwrap().0;
    assert!(after < before && after > 0.0, "the explosion hurt the player ({before} → {after})");
    // mob griefing is on: the flat world's blocks around the creeper are destroyed and drop items
    let item_type = entity_type("minecraft:item");
    assert!(ann.1.packets.iter().any(|p| matches!(p, Cb::AddEntity(e) if e.entity_type == item_type)), "destroyed blocks drop items");

    // ---- a skeleton draws its bow and shoots the player -----------------------------------------
    srv.console("effect give Ann minecraft:resistance 120 2");
    run(&mut ann, 300);
    let arrow_type = entity_type("minecraft:arrow");
    let skeleton_type = entity_type("minecraft:skeleton");
    let before = last_health(&ann.1).unwrap().0;
    srv.console("summon minecraft:skeleton 0.5 -60 9.5");
    let end = Instant::now() + Duration::from_secs(25);
    while Instant::now() < end && last_health(&ann.1).unwrap().0 >= before {
        move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
        run(&mut ann, 200);
    }
    let skeleton = ann.1.packets.iter().find_map(|p| match p {
        Cb::AddEntity(e) if e.entity_type == skeleton_type => Some(e.id),
        _ => None,
    });
    assert!(skeleton.is_some(), "the skeleton is tracked");
    let arrow = ann.1.packets.iter().find_map(|p| match p {
        Cb::AddEntity(e) if e.entity_type == arrow_type => Some((e.id, e.data)),
        _ => None,
    });
    let (_, owner) = arrow.expect("the skeleton shot an arrow");
    // ClientboundAddEntityPacket data of a projectile = its owner's id
    assert_eq!(Some(owner), skeleton, "the arrow is owned by the skeleton");
    let after = last_health(&ann.1).unwrap().0;
    assert!(after < before, "the arrow hit the player ({before} → {after})");
    srv.console("kill @e[type=minecraft:skeleton]");
    run(&mut ann, 300);

    // ---- primed TNT explodes and primes the TNT block next to it (chain reaction) -------------
    let explodes = count(&ann.1, "explode");
    let tnt_type = entity_type("minecraft:tnt");
    srv.console("setblock 2 -61 16 minecraft:tnt");
    srv.console("summon minecraft:tnt 0.5 -60 16.5 {fuse:10s}");
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && count(&ann.1, "explode") < explodes + 2 {
        move_to(&mut ann.0, 0.5, -60.0, 0.5, true);
        run(&mut ann, 200);
    }
    let tnts = ann.1.packets.iter().filter(|p| matches!(p, Cb::AddEntity(e) if e.entity_type == tnt_type)).count();
    assert!(tnts >= 2, "the summoned TNT and the chain-primed block are tracked ({tnts})");
    assert_eq!(count(&ann.1, "explode"), explodes + 2, "both TNT exploded");
    let _ = ann_id;
    srv.stop();
}
