//! Clientbound play packets for items and menus that mc-protocol does not define (wire formats
//! from the 26.3 `STREAM_CODEC`s).
//!
//! OWNERSHIP: agent C.

use mc_data::packets::play::clientbound as cb;
use mc_protocol::codec::VarInt;
use mc_protocol::packet;

packet! {
    /// vanilla ClientboundOpenBookPacket (`hand`: InteractionHand ordinal)
    OpenBook = cb::OPEN_BOOK, "open_book" { hand: i32 as VarInt }
}
packet! {
    /// vanilla ClientboundCooldownPacket (cooldown group id, ticks)
    Cooldown = cb::COOLDOWN, "cooldown" { group: String, duration: i32 as VarInt }
}
