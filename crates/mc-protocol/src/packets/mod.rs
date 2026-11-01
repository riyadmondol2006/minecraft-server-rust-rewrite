//! Packet definitions per connection phase. Ids come from `mc_data::packets` (generated from the
//! vanilla `packets.json` report). Field layouts follow each packet's vanilla `STREAM_CODEC`.

pub mod config;
pub mod handshake;
pub mod login;
pub mod play;
pub mod status;

use crate::codec::{Decode, Encode, Result, WriteExt};

/// A packet with a fixed id in its phase/direction.
pub trait Packet: Encode + Decode {
    const ID: i32;
    /// Vanilla resource name, e.g. `minecraft:keep_alive`.
    const NAME: &'static str;
}

/// Serialize `id + body` (the uncompressed packet payload, before framing).
pub fn encode_packet<P: Packet>(p: &P) -> Vec<u8> {
    let mut w = Vec::with_capacity(32);
    w.put_varint(P::ID);
    p.encode(&mut w);
    w
}

/// Split a packet payload into (id, body).
pub fn split_id(payload: &[u8]) -> Result<(i32, &[u8])> {
    let mut r = crate::codec::Reader::new(payload);
    let id = r.varint()?;
    Ok((id, r.peek_rest()))
}

/// Decode a full packet body, rejecting trailing bytes like vanilla.
pub fn decode_body<P: Packet>(body: &[u8]) -> Result<P> {
    let mut r = crate::codec::Reader::new(body);
    let p = P::decode(&mut r)?;
    r.finish(P::NAME)?;
    Ok(p)
}

/// Declare a packet struct whose wire format is the listed fields in order.
#[macro_export]
macro_rules! packet {
    ($(#[$m:meta])* $name:ident = $id:path, $res:literal { $($body:tt)* }) => {
        $crate::wire_struct! { $(#[$m])* pub struct $name { $($body)* } }
        impl $crate::packets::Packet for $name {
            const ID: i32 = $id;
            const NAME: &'static str = concat!("minecraft:", $res);
        }
    };
}

/// Implement [`Packet`] for a struct with hand-written `Encode`/`Decode`.
#[macro_export]
macro_rules! impl_packet {
    ($name:ident = $id:path, $res:literal) => {
        impl $crate::packets::Packet for $name {
            const ID: i32 = $id;
            const NAME: &'static str = concat!("minecraft:", $res);
        }
    };
}

/// An enum over the packets of one phase/direction, decoded by id. Ids that exist in the phase
/// but are not listed decode to `Unhandled(id)`; ids outside the phase are an error.
#[macro_export]
macro_rules! packet_enum {
    ($(#[$m:meta])* $name:ident, $phase:literal, $names:path { $($v:ident),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug)]
        pub enum $name {
            $($v($v),)*
            /// A packet valid in this phase that mcrs does not decode.
            Unhandled(i32),
        }
        impl $name {
            pub fn decode(id: i32, body: &[u8]) -> $crate::codec::Result<Self> {
                $(
                    if id == <$v as $crate::packets::Packet>::ID {
                        return Ok($name::$v($crate::packets::decode_body::<$v>(body)?));
                    }
                )*
                if id >= 0 && (id as usize) < $names.len() {
                    Ok($name::Unhandled(id))
                } else {
                    Err($crate::codec::ProtoError::UnknownPacket { phase: $phase, id })
                }
            }
            pub fn name(&self) -> &'static str {
                match self {
                    $($name::$v(_) => <$v as $crate::packets::Packet>::NAME,)*
                    $name::Unhandled(id) => $names.get(*id as usize).copied().unwrap_or("?"),
                }
            }
        }
    };
}
