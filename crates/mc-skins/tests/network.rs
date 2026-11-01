//! Live-network checks against Mojang. Ignored by default:
//! `cargo test -p mc-skins --test network -- --ignored --nocapture`

use base64::Engine as _;
use mc_skins::config::SkinsConfig;
use mc_skins::property::decode_textures;
use mc_skins::provider::{ProviderEnv, ProviderRegistry};
use mc_skins::SkinError;

fn registry() -> ProviderRegistry {
    let dir = std::env::temp_dir();
    ProviderRegistry::from_config(&SkinsConfig::default(), &ProviderEnv { skins_config_dir: dir }).unwrap()
}

#[tokio::test]
#[ignore = "needs internet access to Mojang"]
async fn mojang_returns_a_signed_textures_property_for_notch() {
    let reg = registry();
    let mojang = reg.get("mojang").unwrap();
    let prop = mojang.fetch("Notch", None).await.expect("fetch").expect("Notch has textures");
    assert_eq!(prop.name, "textures");
    assert!(!prop.value.is_empty());
    let sig = prop.signature.as_deref().expect("signed (unsigned=false)");
    // Yggdrasil signatures are 512-byte RSA signatures, base64 encoded.
    let raw = base64::engine::general_purpose::STANDARD.decode(sig).expect("signature is base64");
    assert_eq!(raw.len(), 512, "RSA-4096 signature");
    let info = decode_textures(&prop).expect("value decodes");
    let url = info.skin_url.expect("skin url");
    assert!(url.starts_with("http://textures.minecraft.net/") || url.starts_with("https://textures.minecraft.net/"), "{url}");
    assert_eq!(info.profile_name.as_deref(), Some("Notch"));
    println!("Notch: skin={url} model={:?} cape={:?} sig_bytes={}", info.model, info.cape_url, raw.len());
}

#[tokio::test]
#[ignore = "needs internet access to Mojang"]
async fn mojang_unknown_player_is_not_found() {
    let reg = registry();
    let r = reg.get("mojang").unwrap().fetch("zzzzzzzzzzzzzzzz", None).await;
    assert!(matches!(r, Err(SkinError::NotFound(_))), "{r:?}");
}
