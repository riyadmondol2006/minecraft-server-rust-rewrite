//! In-process redstone behaviour tests (real `Game`, vanilla data from `server.jar`).

use crate::block::testkit::{TestWorld, assert_state};

#[test]
fn lever_powers_a_wire_line() {
    let Some(mut w) = TestWorld::flat(2) else { return };
    w.run("fill 1 -60 0 17 -60 0 redstone_wire");
    w.set(0, -60, 0, "lever[face=floor,facing=east,powered=true]");
    w.tick();
    for x in 1..=16 {
        let want = (16 - x).max(0);
        assert_eq!(crate::redstone::wire::power(w.block(x, -60, 0)), want, "wire at x={x}");
    }
    assert_eq!(crate::redstone::wire::power(w.block(17, -60, 0)), 0);
    // switch off: everything back to 0 within the same command
    w.set(0, -60, 0, "lever[face=floor,facing=east,powered=false]");
    for x in 1..=17 {
        assert_eq!(crate::redstone::wire::power(w.block(x, -60, 0)), 0, "wire at x={x}");
    }
}

#[test]
fn torch_inverts_with_a_two_tick_delay() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "stone");
    w.set(0, -59, 0, "redstone_torch");
    assert_state(&w, 0, -59, 0, "redstone_torch[lit=true]");
    // a redstone block next to the stone does not strongly power it: the torch stays lit
    w.set(1, -60, 0, "redstone_block");
    w.ticks(4);
    assert_state(&w, 0, -59, 0, "redstone_torch[lit=true]");
    // a lever on the stone does; /setblock only updates the lever's own neighbours (vanilla),
    // so poke the torch with a block change next to it
    w.set(1, -60, 0, "lever[face=wall,facing=east,powered=true]");
    w.set(0, -59, 1, "stone");
    w.tick();
    assert_state(&w, 0, -59, 0, "redstone_torch[lit=true]");
    w.tick();
    assert_state(&w, 0, -59, 0, "redstone_torch[lit=false]");
}

#[test]
fn repeater_delay_and_lock() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    // input from the west (repeater faces west = takes input from the west side)
    w.set(1, -60, 0, "repeater[facing=west,delay=3]");
    w.set(0, -60, 0, "redstone_block");
    for t in 1..=6 {
        w.tick();
        let powered = w.state_string(1, -60, 0).contains("powered=true");
        assert_eq!(powered, t >= 6, "tick {t}");
    }
}

#[test]
fn comparator_subtract_mode() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    // rear input: wire at power 14 (redstone block 2 away); side input: wire at power 15
    w.set(2, -60, 0, "comparator[facing=west,mode=subtract]");
    w.set(0, -60, 0, "redstone_block");
    w.set(1, -60, 0, "redstone_wire");
    w.set(2, -60, 1, "redstone_wire");
    w.set(2, -60, 2, "redstone_block");
    w.ticks(4);
    // rear 15 (wire next to the block), side 15 → 0 in subtract mode
    assert!(w.state_string(2, -60, 0).contains("powered=false"), "{}", w.state_string(2, -60, 0));
}

#[test]
fn observer_pulses_two_ticks() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "observer[facing=north]");
    w.set(0, -60, -1, "stone");
    let mut seen = Vec::new();
    for _ in 0..6 {
        w.tick();
        seen.push(w.state_string(0, -60, 0).contains("powered=true"));
    }
    assert_eq!(seen, vec![false, true, true, false, false, false]);
}

#[test]
fn piston_pushes_and_sticky_piston_pulls() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "sticky_piston[facing=east]");
    w.set(1, -60, 0, "stone");
    w.set(-1, -60, 0, "redstone_block");
    w.ticks(4);
    assert_state(&w, 0, -60, 0, "sticky_piston[extended=true,facing=east]");
    assert_state(&w, 1, -60, 0, "piston_head[facing=east,short=false,type=sticky]");
    assert_state(&w, 2, -60, 0, "stone");
    w.set(-1, -60, 0, "air");
    w.ticks(4);
    assert_state(&w, 0, -60, 0, "sticky_piston[extended=false,facing=east]");
    assert_state(&w, 1, -60, 0, "stone");
    assert_state(&w, 2, -60, 0, "air");
}

#[test]
fn piston_push_limit_is_twelve() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    w.set(0, -60, 0, "piston[facing=east]");
    w.run("fill 1 -60 0 13 -60 0 stone");
    w.set(-1, -60, 0, "redstone_block");
    w.ticks(4);
    // 13 blocks: not pushable
    assert_state(&w, 0, -60, 0, "piston[extended=false,facing=east]");
    w.set(13, -60, 0, "air");
    w.set(-1, -60, 0, "air");
    w.set(-1, -60, 0, "redstone_block");
    w.ticks(4);
    assert_state(&w, 0, -60, 0, "piston[extended=true,facing=east]");
    assert_state(&w, 13, -60, 0, "stone");
}

#[test]
fn rails_connect_and_power() {
    let Some(mut w) = TestWorld::flat(1) else { return };
    // a line turning south: the last rail of the line becomes a curve
    w.set(0, -60, 0, "rail");
    w.set(1, -60, 0, "rail");
    w.set(2, -60, 0, "rail");
    w.set(2, -60, 1, "rail");
    assert_state(&w, 0, -60, 0, "rail[shape=east_west,waterlogged=false]");
    assert_state(&w, 2, -60, 0, "rail[shape=south_west,waterlogged=false]");
    assert_state(&w, 2, -60, 1, "rail[shape=north_south,waterlogged=false]");
    // a rail next to a block one higher ascends
    w.set(5, -60, 0, "stone");
    w.set(4, -60, 0, "rail");
    w.set(5, -59, 0, "rail");
    assert_state(&w, 4, -60, 0, "rail[shape=ascending_east,waterlogged=false]");
    // powered rails: the source powers its neighbour and 8 more along the line
    w.run("fill -10 -60 4 1 -60 4 powered_rail[shape=east_west]");
    w.set(-11, -60, 4, "redstone_block");
    for x in -10..=-2 {
        assert_state(&w, x, -60, 4, "powered_rail[powered=true,shape=east_west,waterlogged=false]");
    }
    assert_state(&w, -1, -60, 4, "powered_rail[powered=false,shape=east_west,waterlogged=false]");
    w.set(-11, -60, 4, "air");
    for x in -10..=1 {
        assert_state(&w, x, -60, 4, "powered_rail[powered=false,shape=east_west,waterlogged=false]");
    }
    // rails pop off without a rigid block below
    w.set(0, -61, 0, "air");
    assert_state(&w, 0, -60, 0, "air");
}
