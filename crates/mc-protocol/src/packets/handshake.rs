//! Handshake phase. vanilla: network/protocol/handshake.

use crate::codec::{Str, VarInt};
use crate::packet;
use mc_data::packets::handshake::serverbound as sb;

/// vanilla: ClientIntent ids
pub const INTENT_STATUS: i32 = 1;
pub const INTENT_LOGIN: i32 = 2;
pub const INTENT_TRANSFER: i32 = 3;

packet! {
    /// vanilla: ClientIntentionPacket
    Intention = sb::INTENTION, "intention" {
        protocol_version: i32 as VarInt,
        host: String as Str<255>,
        port: u16,
        intent: i32 as VarInt,
    }
}

crate::packet_enum!(Serverbound, "handshake", sb::NAMES { Intention });
