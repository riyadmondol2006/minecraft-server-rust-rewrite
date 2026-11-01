# mc-protocol

Minecraft Java Edition **26.3** (protocol 777) wire protocol, written from the vanilla
`STREAM_CODEC`s of the decompiled 26.3 sources.

* `codec` — `Reader` (bounded cursor), `Encode`/`Decode`, `WriteExt`, VarInt/VarLong, Java-style
  bounded strings, field codecs (`VarInt`, `Str<N>`, `ByteArray<N>`, `ListOf<C>`, `OptVarInt`, ...)
  and the `wire_struct!` macro.
* `frame` — varint21 framing, zlib compression with vanilla limits (2 MiB frames, 8 MiB
  uncompressed, threshold validation).
* `crypto` — RSA-1024 key pair, AES-128/CFB8 stream cipher, signed-SHA-1 server hash.
* `auth` (feature `auth`, default) — `SessionService::has_joined` (Mojang session server).
* `text` — chat components (JSON and network NBT); `set_language` installs `en_us.json` for
  console rendering.
* `types` — BlockPos, Direction, Vec3, LpVec3, BitSet, ItemStack (opaque component bytes).
* `packets::{handshake,status,login,config,play}` — packet structs declared with `packet!`
  (field-by-field wire layout) plus per-phase enums (`Serverbound`/`Clientbound::decode(id, body)`;
  untyped packets decode to `Unhandled(id)`). Adding a packet is one `packet! { Name = id, "name"
  { field: Type as Codec, ... } }` block plus a line in the enum.
* `client` — blocking test client (offline and online key exchange) used by the integration and
  differential tests; `examples/probe.rs` joins any server and decodes everything it sends.

Decoding never panics on hostile input and allocations are bounded by the frame (see
`tests/fuzz.rs`). `cargo test -p mc-protocol`.
