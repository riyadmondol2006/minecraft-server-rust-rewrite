//! Riding end to end against the real `mcrs` binary (agent A2): a protocol client mounts a
//! minecart with an interact packet (`SetPassengers` with the player), pushes it along the
//! rails with forward input (the cart moves server-side), and dismounts by sneaking
//! (`SetPassengers` without the player + a position teleport). Port 25818.
//! `cargo test -p mc-server --test riding_e2e -- --ignored --nocapture`

mod a2_common;

use std::time::Duration;

use a2_common::{Server, numbers, run_dir};
use mc_protocol::client::{Client, SessionLog};
use mc_protocol::packets::play::{self, Clientbound as Cb};

fn run(c: &mut (Client, SessionLog), ms: u64) {
    for _ in 0..(ms / 50).max(1) {
        c.0.play_for(Duration::from_millis(50), &mut c.1).expect("play");
        c.0.send(&play::ClientTickEnd {}).unwrap();
        assert!(c.1.disconnect.is_none(), "unexpected disconnect: {:?}", c.1.disconnect);
    }
}

#[test]
#[ignore = "launches mcrs; run with --ignored"]
fn ride_a_minecart_end_to_end() {
    let base = run_dir();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let port = 25818;
    let Some(mut s) = Server::mcrs(dir.path(), port) else {
        eprintln!("skipping: put the official server.jar at the repository root");
        return;
    };
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let client = Client::join("127.0.0.1", port, "Rider", &mut log).expect("join");
    let mut c = (client, log);
    run(&mut c, 1500);
    let me = c.1.login.as_ref().expect("login packet").player_id;
    s.script(&["gamerule spawn_mobs false", "gamemode survival Rider", "time set 6000", "tp Rider 0.5 -60 0.5"]);
    run(&mut c, 800);
    // a straight east-west track next to the player, a cart on it
    s.console("fill 1 -60 0 12 -60 0 minecraft:rail");
    run(&mut c, 400);
    s.console("summon minecraft:minecart 2.5 -60 0.5 {Tags:[\"cart\"]}");
    run(&mut c, 800);
    let cart_type = mc_data::registries::ENTITY_TYPE.id_of("minecraft:minecart").unwrap() as i32;
    let cart =
        c.1.packets
            .iter()
            .find_map(|p| match p {
                Cb::AddEntity(e) if e.entity_type == cart_type => Some(e.id),
                _ => None,
            })
            .expect("the minecart is tracked by the client");
    // mount
    c.0.send(&play::Interact {
        entity_id: cart,
        hand: mc_protocol::types::Hand::Main,
        location: mc_protocol::types::Vec3::new(0.0, 0.3, 0.0),
        sneaking: false,
    })
    .unwrap();
    run(&mut c, 500);
    let mounted = c.1.packets.iter().any(|p| matches!(p, Cb::SetPassengers(sp) if sp.vehicle == cart && sp.passengers == vec![me]));
    assert!(mounted, "SetPassengers with the rider after the interact");
    let start = numbers(&s.query("data get entity @e[tag=cart,limit=1] Pos"));
    // face east (yaw -90) and hold forward: the cart gets pushed along the rails
    for _ in 0..40 {
        c.0.send(&play::MovePlayerRot { y_rot: -90.0, x_rot: 0.0, flags: 0 }).unwrap();
        c.0.send(&play::PlayerInput { flags: 1 }).unwrap();
        run(&mut c, 50);
    }
    c.0.send(&play::PlayerInput { flags: 0 }).unwrap();
    run(&mut c, 300);
    let moved = numbers(&s.query("data get entity @e[tag=cart,limit=1] Pos"));
    eprintln!("cart {start:?} → {moved:?}");
    assert!(moved[0] > start[0] + 0.05, "forward input pushed the cart east ({start:?} → {moved:?})");
    // dismount by sneaking
    c.0.send(&play::PlayerInput { flags: 32 }).unwrap();
    run(&mut c, 500);
    let dismounted = c.1.packets.iter().any(|p| matches!(p, Cb::SetPassengers(sp) if sp.vehicle == cart && sp.passengers.is_empty()));
    assert!(dismounted, "SetPassengers without the rider after sneaking");
    assert!(c.1.packets.iter().any(|p| matches!(p, Cb::PlayerPosition(_))), "the dismounted player is teleported next to the cart");
    let problems = s.problems();
    s.stop();
    assert!(problems.is_empty(), "mcrs logged problems: {problems:#?}");
}

/// Bows end to end: draw for one second, release → an arrow entity owned by the player
/// (`AddEntity.data` = owner id), a critical arrow at full draw, one arrow consumed. Port 25819.
#[test]
#[ignore = "launches mcrs; run with --ignored"]
fn shoot_a_bow_end_to_end() {
    let base = run_dir();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let port = 25819;
    let Some(mut s) = Server::mcrs(dir.path(), port) else { return };
    let mut log = SessionLog { keep_packets: true, ..Default::default() };
    let client = Client::join("127.0.0.1", port, "Archer", &mut log).expect("join");
    let mut c = (client, log);
    run(&mut c, 1500);
    let me = c.1.login.as_ref().expect("login packet").player_id;
    s.script(&[
        "gamerule spawn_mobs false",
        "gamemode survival Archer",
        "time set 6000",
        "clear Archer",
        "give Archer minecraft:bow",
        "give Archer minecraft:arrow 3",
    ]);
    run(&mut c, 800);
    c.0.send(&play::SetCarriedItem { slot: 0 }).unwrap();
    run(&mut c, 200);
    c.0.send(&play::UseItem { hand: mc_protocol::types::Hand::Main, sequence: 1, y_rot: 0.0, x_rot: -10.0 }).unwrap();
    run(&mut c, 1100);
    c.0.send(&play::PlayerAction {
        action: play::player_action::RELEASE_USE_ITEM,
        pos: mc_protocol::types::BlockPos::new(0, 0, 0),
        direction: 0,
        sequence: 0,
    })
    .unwrap();
    run(&mut c, 500);
    s.drain();
    let arrow_type = mc_data::registries::ENTITY_TYPE.id_of("minecraft:arrow").unwrap() as i32;
    let arrow = c.1.packets.iter().find_map(|p| match p {
        Cb::AddEntity(e) if e.entity_type == arrow_type => Some(e.data),
        _ => None,
    });
    assert_eq!(arrow, Some(me), "an arrow owned by the archer was spawned");
    let crit = s.query("data get entity @e[type=minecraft:arrow,limit=1] crit");
    assert_eq!(crit, "1b", "full draw shoots a critical arrow");
    let left = s.query("data get entity Archer Inventory[{id:\"minecraft:arrow\"}].count");
    assert_eq!(left, "2", "one arrow consumed");
    let problems = s.problems();
    s.stop();
    assert!(problems.is_empty(), "mcrs logged problems: {problems:#?}");
}
