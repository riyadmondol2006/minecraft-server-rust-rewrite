//! Robustness: random and mutated inputs must never panic any decoder (errors are fine).

use mc_protocol::codec::WriteExt;
use mc_protocol::frame::{Compressor, FrameDecoder};
use mc_protocol::packets::{config, encode_packet, handshake, login, play, split_id, status};

/// xorshift64* — deterministic, no dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = (self.next() as usize) % (max + 1);
        (0..n).map(|_| self.next() as u8).collect()
    }
}

fn decode_all(id: i32, body: &[u8]) {
    let _ = handshake::Serverbound::decode(id, body);
    let _ = status::Serverbound::decode(id, body);
    let _ = status::Clientbound::decode(id, body);
    let _ = login::Serverbound::decode(id, body);
    let _ = login::Clientbound::decode(id, body);
    let _ = config::Serverbound::decode(id, body);
    let _ = config::Clientbound::decode(id, body);
    let _ = play::Serverbound::decode(id, body);
    let _ = play::Clientbound::decode(id, body);
}

#[test]
fn random_bodies_never_panic() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for id in -1..150 {
        for _ in 0..300 {
            let b = rng.bytes(256);
            decode_all(id, &b);
        }
    }
}

#[test]
fn mutated_valid_packets_never_panic() {
    let samples: Vec<Vec<u8>> = vec![
        encode_packet(&handshake::Intention { protocol_version: 777, host: "localhost".into(), port: 25565, intent: 2 }),
        encode_packet(&login::LoginStart { name: "Steve".into(), profile_id: uuid::Uuid::nil() }),
        encode_packet(&play::Chat {
            message: "hello".into(),
            timestamp: 1,
            salt: 2,
            signature: Some(vec![7; 256]),
            last_seen: play::LastSeenUpdate { offset: 0, acknowledged: 5, checksum: 1 },
        }),
        encode_packet(&play::SetCreativeModeSlot {
            slot: 36,
            item: mc_protocol::types::ItemStack {
                item: 1,
                count: 3,
                added: vec![mc_protocol::types::RawComponent { type_id: 2, data: vec![1, 2, 3] }],
                removed: vec![4],
            },
        }),
        encode_packet(&play::PlayerInfoUpdate {
            actions: 0xFF,
            entries: vec![play::PlayerInfoEntry { name: "A".into(), ..Default::default() }],
        }),
        encode_packet(&play::MoveEntityPosRot {
            id: 1,
            delta: play::VecDelta::Stepped(vec![play::DeltaStep { ticks: 1, xa: 2, ya: 3, za: 4 }]),
            y_rot: 0,
            x_rot: 0,
            on_ground: true,
        }),
    ];
    let mut rng = Rng(42);
    for s in &samples {
        for _ in 0..2000 {
            let mut m = s.clone();
            match rng.next() % 3 {
                0 => {
                    let i = (rng.next() as usize) % m.len();
                    m[i] = rng.next() as u8;
                }
                1 => m.truncate((rng.next() as usize) % m.len()),
                _ => m.extend(rng.bytes(8)),
            }
            if let Ok((id, body)) = split_id(&m) {
                decode_all(id, body);
            }
        }
    }
}

#[test]
fn hostile_frames_and_compression() {
    let mut rng = Rng(7);
    for _ in 0..2000 {
        let mut d = FrameDecoder::new();
        d.feed(&rng.bytes(64));
        while let Ok(Some(_)) = d.next_frame() {}
        let mut c = Compressor::new(64);
        let _ = c.decompress(&rng.bytes(128), true);
        let _ = c.decompress(&rng.bytes(128), false);
    }
    // a declared uncompressed size of 8 MiB with garbage must not allocate unbounded memory
    let mut huge = Vec::new();
    huge.put_varint(8 * 1024 * 1024);
    huge.extend_from_slice(&[0x78, 0x9c, 1, 2, 3]);
    assert!(Compressor::new(64).decompress(&huge, true).is_err());
    // deeply nested NBT component is rejected by the depth limit, not a stack overflow
    let mut deep = vec![0u8]; // dummy id
    for _ in 0..10_000 {
        deep.extend_from_slice(&[9, 9, 0, 0, 0, 1]); // list of lists, 1 element
    }
    let _ = play::Clientbound::decode(mc_data::packets::play::clientbound::SYSTEM_CHAT, &deep[1..]);
}
