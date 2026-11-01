//! Status phase. vanilla: network/protocol/status, network/protocol/ping.

use crate::codec::Str;
use crate::packet;
use mc_data::packets::status::{clientbound as cb, serverbound as sb};

packet! {
    /// vanilla: ServerboundStatusRequestPacket
    StatusRequest = sb::STATUS_REQUEST, "status_request" {}
}
packet! {
    /// vanilla: ServerboundPingRequestPacket
    PingRequest = sb::PING_REQUEST, "ping_request" { time: i64 }
}
packet! {
    /// vanilla: ClientboundStatusResponsePacket — `lenientJson(32767)` of `ServerStatus`.
    StatusResponse = cb::STATUS_RESPONSE, "status_response" { json: String as Str<32767> }
}
packet! {
    /// vanilla: ClientboundPongResponsePacket
    PongResponse = cb::PONG_RESPONSE, "pong_response" { time: i64 }
}

crate::packet_enum!(Serverbound, "status", sb::NAMES { StatusRequest, PingRequest });
crate::packet_enum!(Clientbound, "status", cb::NAMES { StatusResponse, PongResponse });
