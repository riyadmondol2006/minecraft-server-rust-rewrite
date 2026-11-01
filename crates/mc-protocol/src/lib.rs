//! Minecraft Java Edition 26.3 network protocol (protocol 777).
//!
//! * [`codec`]: VarInt/VarLong, bounded strings/arrays, field codecs, the [`wire_struct!`] macro.
//! * [`frame`]: varint21 framing and zlib compression with vanilla limits.
//! * [`crypto`]: RSA key exchange, AES/CFB8, server-id hash.
//! * [`auth`]: Mojang session server (`hasJoined`), feature `auth`.
//! * [`text`]: chat components (JSON and NBT).
//! * [`packets`]: packet structs per phase; ids from `mc_data::packets`.
//!
//! Decoding never panics on hostile input and every allocation is bounded by the frame size.

#[cfg(feature = "auth")]
pub mod auth;
pub mod client;
pub mod codec;
pub mod crypto;
pub mod frame;
pub mod packets;
pub mod profile;
pub mod text;
pub mod types;

pub use codec::{Decode, Encode, ProtoError, Reader, Result, WriteExt};
pub use packets::{Packet, encode_packet};
pub use profile::{GameProfile, Property};
pub use text::Component;

/// Protocol version spoken by this crate.
pub const PROTOCOL_VERSION: i32 = mc_data::PROTOCOL_VERSION;
