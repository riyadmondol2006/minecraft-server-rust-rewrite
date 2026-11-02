//! Configuration phase. vanilla: network/protocol/configuration, network/protocol/common.

use uuid::Uuid;

use crate::codec::{ByteArray, Decode, Encode, ListOf, OptionOf, ProtoError, Reader, RestBytes, Result, Str, VarInt, WriteExt};
use crate::packet;
use crate::text::Component;
use crate::wire_struct;
use mc_data::packets::configuration::{clientbound as cb, serverbound as sb};

wire_struct! {
    /// vanilla: KnownPack
    pub struct KnownPack { namespace: String, id: String, version: String }
}

impl KnownPack {
    /// vanilla: KnownPack.vanilla("core") for this game version.
    pub fn vanilla_core() -> Self {
        KnownPack { namespace: "minecraft".into(), id: "core".into(), version: mc_data::GAME_VERSION.into() }
    }
}

/// vanilla: RegistrySynchronization.PackedRegistryEntry
#[derive(Clone, Debug, PartialEq)]
pub struct RegistryEntry {
    pub id: String,
    /// `None` when the client already has the entry from a known pack.
    pub data: Option<mc_nbt::Tag>,
}

impl Encode for RegistryEntry {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_str(&self.id);
        match &self.data {
            Some(t) => {
                w.put_bool(true);
                w.put_nbt(t);
            }
            None => w.put_bool(false),
        }
    }
}
impl Decode for RegistryEntry {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.string(32767)?;
        let data = if r.bool()? { Some(r.nbt()?.ok_or_else(|| ProtoError::Other("empty registry entry tag".into()))?) } else { None };
        Ok(RegistryEntry { id, data })
    }
}

wire_struct! {
    /// One tag of a registry in `ClientboundUpdateTagsPacket` (entries are protocol ids).
    pub struct TagEntry { name: String, entries: Vec<i32> as ListOf<VarInt> }
}
wire_struct! {
    /// vanilla: TagNetworkSerialization.NetworkPayload keyed by registry.
    pub struct RegistryTags { registry: String, tags: Vec<TagEntry> }
}

wire_struct! {
    /// vanilla: ClientInformation (shared with play's ServerboundClientInformationPacket)
    pub struct ClientInformation {
        language: String as Str<16>,
        view_distance: i8,
        chat_visibility: i32 as VarInt,
        chat_colors: bool,
        model_customisation: u8,
        main_hand: i32 as VarInt,
        text_filtering_enabled: bool,
        allows_listing: bool,
        particle_status: i32 as VarInt,
    }
}

impl Default for ClientInformation {
    /// vanilla: ClientInformation.createDefault
    fn default() -> Self {
        ClientInformation {
            language: "en_us".into(),
            view_distance: 2,
            chat_visibility: 0,
            chat_colors: true,
            model_customisation: 0,
            main_hand: 1,
            text_filtering_enabled: false,
            allows_listing: false,
            particle_status: 0,
        }
    }
}

// ---- clientbound --------------------------------------------------------------------------

packet! { CookieRequest = cb::COOKIE_REQUEST, "cookie_request" { key: String } }
packet! {
    /// vanilla: ClientboundCustomPayloadPacket (CONFIG_STREAM_CODEC; brand is a string payload)
    CustomPayload = cb::CUSTOM_PAYLOAD, "custom_payload" { channel: String, data: Vec<u8> as RestBytes<1048576> }
}
packet! { Disconnect = cb::DISCONNECT, "disconnect" { reason: Component } }
packet! { FinishConfiguration = cb::FINISH_CONFIGURATION, "finish_configuration" {} }
packet! { KeepAlive = cb::KEEP_ALIVE, "keep_alive" { id: i64 } }
packet! { Ping = cb::PING, "ping" { id: i32 } }
packet! { ResetChat = cb::RESET_CHAT, "reset_chat" {} }
packet! {
    /// vanilla: ClientboundRegistryDataPacket
    RegistryData = cb::REGISTRY_DATA, "registry_data" { registry: String, entries: Vec<RegistryEntry> }
}
packet! {
    /// vanilla: ClientboundUpdateEnabledFeaturesPacket
    UpdateEnabledFeatures = cb::UPDATE_ENABLED_FEATURES, "update_enabled_features" { features: Vec<String> }
}
packet! {
    /// vanilla: ClientboundUpdateTagsPacket
    UpdateTags = cb::UPDATE_TAGS, "update_tags" { registries: Vec<RegistryTags> }
}
packet! {
    /// vanilla: ClientboundSelectKnownPacks
    SelectKnownPacksC = cb::SELECT_KNOWN_PACKS, "select_known_packs" { packs: Vec<KnownPack> }
}
packet! {
    /// vanilla: ClientboundResourcePackPushPacket
    ResourcePackPush = cb::RESOURCE_PACK_PUSH, "resource_pack_push" {
        id: Uuid,
        url: String,
        hash: String as Str<40>,
        required: bool,
        prompt: Option<Component>,
    }
}
packet! { Transfer = cb::TRANSFER, "transfer" { host: String, port: i32 as VarInt } }
packet! {
    /// vanilla: ClientboundCodeOfConductPacket
    CodeOfConduct = cb::CODE_OF_CONDUCT, "code_of_conduct" { text: String }
}

/// vanilla: ServerLinks.UntrustedEntry — `Either<KnownLinkType, Component>` + link string.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerLink {
    /// `Ok(KnownLinkType id)` (0 = report_bug, 1 = community_guidelines, ...) or a custom label.
    pub kind: std::result::Result<i32, Component>,
    pub link: String,
}

impl Encode for ServerLink {
    fn encode(&self, w: &mut Vec<u8>) {
        // vanilla: ByteBufCodecs.either (true = left = KnownLinkType.STREAM_CODEC, a VarInt id)
        match &self.kind {
            Ok(id) => {
                w.put_bool(true);
                w.put_varint(*id);
            }
            Err(c) => {
                w.put_bool(false);
                c.encode(w);
            }
        }
        w.put_str(&self.link);
    }
}
impl Decode for ServerLink {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let kind = if r.bool()? { Ok(r.varint()?) } else { Err(Component::decode(r)?) };
        Ok(ServerLink { kind, link: r.string(32767)? })
    }
}

packet! {
    /// vanilla: ClientboundServerLinksPacket (sent by `startConfiguration` when the server has links)
    ServerLinks = cb::SERVER_LINKS, "server_links" { links: Vec<ServerLink> }
}

// ---- serverbound --------------------------------------------------------------------------

packet! { ClientInformationS = sb::CLIENT_INFORMATION, "client_information" { info: ClientInformation } }
packet! {
    CookieResponse = sb::COOKIE_RESPONSE, "cookie_response" {
        key: String,
        payload: Option<Vec<u8>> as OptionOf<ByteArray<5120>>,
    }
}
packet! {
    /// vanilla: ServerboundCustomPayloadPacket (DiscardedPayload max 32767)
    CustomPayloadS = sb::CUSTOM_PAYLOAD, "custom_payload" { channel: String, data: Vec<u8> as RestBytes<32767> }
}
packet! { FinishConfigurationS = sb::FINISH_CONFIGURATION, "finish_configuration" {} }
packet! { KeepAliveS = sb::KEEP_ALIVE, "keep_alive" { id: i64 } }
packet! { Pong = sb::PONG, "pong" { id: i32 } }
packet! { ResourcePackResponse = sb::RESOURCE_PACK, "resource_pack" { id: Uuid, action: i32 as VarInt } }
packet! {
    /// vanilla: ServerboundSelectKnownPacks (max 64 packs)
    SelectKnownPacksS = sb::SELECT_KNOWN_PACKS, "select_known_packs" { packs: Vec<KnownPack> as KnownPackList }
}
packet! { AcceptCodeOfConduct = sb::ACCEPT_CODE_OF_CONDUCT, "accept_code_of_conduct" {} }

/// `KnownPack.STREAM_CODEC.apply(ByteBufCodecs.list(64))`
pub struct KnownPackList;
impl crate::codec::FieldCodec<Vec<KnownPack>> for KnownPackList {
    fn enc(v: &Vec<KnownPack>, w: &mut Vec<u8>) {
        v.encode(w);
    }
    fn dec(r: &mut Reader<'_>) -> Result<Vec<KnownPack>> {
        let n = r.count("known packs", 64, 3)?;
        (0..n).map(|_| KnownPack::decode(r)).collect()
    }
}

crate::packet_enum!(
    Serverbound,
    "configuration",
    sb::NAMES {
        ClientInformationS,
        CookieResponse,
        CustomPayloadS,
        FinishConfigurationS,
        KeepAliveS,
        Pong,
        ResourcePackResponse,
        SelectKnownPacksS,
        AcceptCodeOfConduct
    }
);
crate::packet_enum!(
    Clientbound,
    "configuration",
    cb::NAMES {
        CookieRequest,
        CustomPayload,
        Disconnect,
        FinishConfiguration,
        KeepAlive,
        Ping,
        ResetChat,
        RegistryData,
        UpdateEnabledFeatures,
        UpdateTags,
        SelectKnownPacksC,
        Transfer,
        CodeOfConduct,
        ResourcePackPush,
        ServerLinks
    }
);

/// Encode a `minecraft:brand` payload body (a string).
pub fn brand_payload(brand: &str) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_str(brand);
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::{decode_body, encode_packet, split_id};

    #[test]
    fn server_links_wire_format() {
        // vanilla: one BUG_REPORT entry = list size 1, `true` (Either.left), VarInt 0, utf link
        let p = ServerLinks { links: vec![ServerLink { kind: Ok(0), link: "https://a.b/c".into() }] };
        let payload = encode_packet(&p);
        let mut want = vec![cb::SERVER_LINKS as u8, 1, 1, 0, 13];
        want.extend_from_slice(b"https://a.b/c");
        assert_eq!(payload, want);
        let (id, body) = split_id(&payload).unwrap();
        assert_eq!(id, cb::SERVER_LINKS);
        assert_eq!(decode_body::<ServerLinks>(body).unwrap(), p);
        // custom label (Either.right: a text component)
        let p = ServerLinks { links: vec![ServerLink { kind: Err(Component::text("Wiki")), link: "http://x".into() }] };
        let payload = encode_packet(&p);
        let (_, body) = split_id(&payload).unwrap();
        assert_eq!(decode_body::<ServerLinks>(body).unwrap(), p);
        assert_eq!(body[1], 0, "custom labels are Either.right");
    }

    #[test]
    fn unknown_serverbound_packets_are_tolerated() {
        // custom_click_action (id 8) is valid in configuration: decoded as Unhandled, never an error
        assert!(matches!(Serverbound::decode(sb::CUSTOM_CLICK_ACTION, &[1, 2, 3]), Ok(Serverbound::Unhandled(_))));
        // any channel, including Fabric's, decodes as a discarded custom payload
        let mut body = Vec::new();
        body.put_str("fabric:registry/sync/direct");
        body.extend_from_slice(&[0u8; 100]);
        match Serverbound::decode(sb::CUSTOM_PAYLOAD, &body).unwrap() {
            Serverbound::CustomPayloadS(p) => assert_eq!(p.data.len(), 100),
            other => panic!("{other:?}"),
        }
        // vanilla DiscardedPayload limit: 32767 bytes of payload
        let mut big = Vec::new();
        big.put_str("c:register");
        big.extend_from_slice(&vec![0u8; 32768]);
        assert!(Serverbound::decode(sb::CUSTOM_PAYLOAD, &big).is_err());
    }
}
