//! HTTPS: user-provided PEM files or a persisted self-signed certificate (rcgen).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::config::{PanelConfig, TlsMode};

pub struct TlsFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
    pub fingerprint: String,
    pub generated: bool,
}

fn fingerprint(cert_pem: &str) -> String {
    let der: Vec<u8> = rustls_pki_der(cert_pem).unwrap_or_default();
    let h = Sha256::digest(&der);
    h.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Decode the first CERTIFICATE block of a PEM string.
fn rustls_pki_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let start = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = pem[start..].find("-----END CERTIFICATE-----")? + start;
    let b64: String = pem[start..end].chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

pub fn prepare(cfg: &PanelConfig, data_dir: &Path) -> anyhow::Result<Option<TlsFiles>> {
    match cfg.tls {
        TlsMode::Off => Ok(None),
        TlsMode::Files => {
            let cert = cfg.tls_cert.clone().ok_or_else(|| anyhow::anyhow!("tls-cert missing"))?;
            let key = cfg.tls_key.clone().ok_or_else(|| anyhow::anyhow!("tls-key missing"))?;
            let pem = std::fs::read_to_string(&cert)?;
            Ok(Some(TlsFiles { fingerprint: fingerprint(&pem), cert, key, generated: false }))
        }
        TlsMode::SelfSigned => {
            let dir = data_dir.join("tls");
            std::fs::create_dir_all(&dir)?;
            let cert = dir.join("self-signed-cert.pem");
            let key = dir.join("self-signed-key.pem");
            let mut generated = false;
            if !cert.exists() || !key.exists() {
                let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
                if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
                    let h = h.trim();
                    if !h.is_empty() {
                        names.push(h.to_string());
                    }
                }
                let ip = cfg.bind.ip();
                if !ip.is_unspecified() && !ip.is_loopback() {
                    names.push(ip.to_string());
                }
                names.extend(cfg.tls_names.iter().cloned());
                names.dedup();
                let ck = rcgen::generate_simple_self_signed(names)?;
                std::fs::write(&cert, ck.cert.pem())?;
                write_private(&key, ck.signing_key.serialize_pem().as_bytes())?;
                generated = true;
            }
            let pem = std::fs::read_to_string(&cert)?;
            Ok(Some(TlsFiles { fingerprint: fingerprint(&pem), cert, key, generated }))
        }
    }
}

fn write_private(p: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?;
    f.write_all(data)
}

pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub async fn rustls_config(files: &TlsFiles) -> anyhow::Result<axum_server::tls_rustls::RustlsConfig> {
    Ok(axum_server::tls_rustls::RustlsConfig::from_pem_file(&files.cert, &files.key).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn self_signed_persisted() {
        install_crypto_provider();
        let d = tempfile::tempdir().unwrap();
        let cfg = PanelConfig::default();
        let a = prepare(&cfg, d.path()).unwrap().unwrap();
        assert!(a.generated);
        assert_eq!(a.fingerprint.len(), 32 * 3 - 1);
        let b = prepare(&cfg, d.path()).unwrap().unwrap();
        assert!(!b.generated);
        assert_eq!(a.fingerprint, b.fingerprint);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&a.key).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
