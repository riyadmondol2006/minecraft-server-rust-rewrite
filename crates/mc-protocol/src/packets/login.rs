//! Login phase. vanilla: network/protocol/login, network/protocol/cookie.

use uuid::Uuid;

use crate::codec::{ByteArray, OptionOf, RestBytes, Str, VarInt};
use crate::packet;
use crate::profile::GameProfile;
use crate::text::{Component, JsonComponent};
use mc_data::packets::login::{clientbound as cb, serverbound as sb};

/// vanilla: FriendlyByteBuf.MAX_COMPONENT_STRING_LENGTH
pub const MAX_COMPONENT_JSON: usize = 262144;
const ANY: usize = crate::frame::MAX_UNCOMPRESSED_LEN;

packet! {
    /// vanilla: ClientboundLoginDisconnectPacket (JSON component)
    LoginDisconnect = cb::LOGIN_DISCONNECT, "login_disconnect" { reason: Component as JsonComponent<MAX_COMPONENT_JSON> }
}
packet! {
    /// vanilla: ClientboundHelloPacket
    Hello = cb::HELLO, "hello" {
        server_id: String as Str<20>,
        public_key: Vec<u8> as ByteArray<ANY>,
        challenge: Vec<u8> as ByteArray<ANY>,
        should_authenticate: bool,
    }
}
packet! {
    /// vanilla: ClientboundLoginFinishedPacket (profile + session id)
    LoginFinished = cb::LOGIN_FINISHED, "login_finished" { profile: GameProfile, session_id: Uuid }
}
packet! {
    /// vanilla: ClientboundLoginCompressionPacket
    LoginCompression = cb::LOGIN_COMPRESSION, "login_compression" { threshold: i32 as VarInt }
}
packet! {
    /// vanilla: ClientboundCustomQueryPacket
    CustomQuery = cb::CUSTOM_QUERY, "custom_query" {
        transaction_id: i32 as VarInt,
        channel: String,
        data: Vec<u8> as RestBytes<1048576>,
    }
}
packet! {
    /// vanilla: ClientboundCookieRequestPacket
    LoginCookieRequest = cb::COOKIE_REQUEST, "cookie_request" { key: String }
}

packet! {
    /// vanilla: ServerboundHelloPacket
    LoginStart = sb::HELLO, "hello" { name: String as Str<16>, profile_id: Uuid }
}
packet! {
    /// vanilla: ServerboundKeyPacket
    Key = sb::KEY, "key" { secret: Vec<u8> as ByteArray<ANY>, challenge: Vec<u8> as ByteArray<ANY> }
}
packet! {
    /// vanilla: ServerboundCustomQueryAnswerPacket (payload kept opaque)
    CustomQueryAnswer = sb::CUSTOM_QUERY_ANSWER, "custom_query_answer" {
        transaction_id: i32 as VarInt,
        data: Vec<u8> as RestBytes<1048576>,
    }
}
packet! {
    /// vanilla: ServerboundLoginAcknowledgedPacket
    LoginAcknowledged = sb::LOGIN_ACKNOWLEDGED, "login_acknowledged" {}
}
packet! {
    /// vanilla: ServerboundCookieResponsePacket (payload max 5 KiB)
    LoginCookieResponse = sb::COOKIE_RESPONSE, "cookie_response" {
        key: String,
        payload: Option<Vec<u8>> as OptionOf<ByteArray<5120>>,
    }
}

crate::packet_enum!(Serverbound, "login", sb::NAMES { LoginStart, Key, CustomQueryAnswer, LoginAcknowledged, LoginCookieResponse });
crate::packet_enum!(
    Clientbound,
    "login",
    cb::NAMES { LoginDisconnect, Hello, LoginFinished, LoginCompression, CustomQuery, LoginCookieRequest }
);
