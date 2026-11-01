//! Built-in skin restoring for mcrs — a native equivalent of the SkinRestorer Fabric mod
//! (MIT, by Lionarius), independent of any server internals.
//!
//! * [`config`] — `[skins]` configuration, validation, defaults;
//! * [`store`] — per-player JSON files byte-compatible with the mod;
//! * [`provider`] — Mojang, Ely.by, MineSkin (`web`), collection, empty;
//! * [`logic`] — login decision tree, apply/reset/refresh planning (pure, testable);
//! * [`command`] — `/skin` grammar and permissions;
//! * [`service`] — the facade the server holds;
//! * [`property`] — `Property` and texture decoding for previews.
//!
//! See `README.md` for the integration contract.

pub mod cache;
pub mod command;
pub mod config;
pub mod error;
pub mod http;
pub mod logic;
pub mod png;
pub mod property;
pub mod provider;
pub mod service;
pub mod ssrf;
pub mod store;
pub mod value;

pub use command::{CommandError, CommandSyntax, ParseError, SkinCommand};
pub use config::{ConfigError, FieldError, SkinsConfig};
pub use error::SkinError;
pub use logic::{ApplyPlan, LoginEnv};
pub use property::{Property, TexturesInfo, decode_textures, first_textures, replace_textures};
pub use provider::{ParameterType, ProviderRegistry, SkinProvider};
pub use service::{ReloadError, ServiceDirs, SkinDetails, SkinService};
pub use store::{SkinIo, SkinStore};
pub use value::{SkinContext, SkinValue, SkinVariant};
