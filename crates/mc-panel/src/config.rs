//! Panel configuration (`<data-dir>/panel.toml`) and command-line parsing.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    /// Generate and persist a self-signed certificate (default).
    SelfSigned,
    /// Use `tls-cert` / `tls-key` PEM files.
    Files,
    /// Plain HTTP. Only allowed on loopback unless `allow-insecure-remote-http` is set
    /// (e.g. behind a TLS-terminating reverse proxy).
    Off,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PanelConfig {
    pub bind: SocketAddr,
    pub tls: TlsMode,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    /// Extra DNS names / IPs for the self-signed certificate.
    pub tls_names: Vec<String>,
    pub allow_insecure_remote_http: bool,
    /// Trust `X-Forwarded-For` (only enable behind your own reverse proxy).
    pub trust_proxy_headers: bool,
    /// Where new instances are created by default.
    pub instances_dir: Option<PathBuf>,
    /// Directory with benchmark result JSON files.
    pub bench_dir: Option<PathBuf>,
    /// Management-protocol ports handed to new instances.
    pub rpc_port_range: (u16, u16),
    pub max_upload_mb: u64,
    pub max_world_import_mb: u64,
    /// Maximum uncompressed size of an imported world archive.
    pub max_world_uncompressed_mb: u64,
    pub metrics_interval_secs: u64,
}

impl Default for PanelConfig {
    fn default() -> Self {
        PanelConfig {
            bind: "127.0.0.1:8601".parse().expect("static"),
            tls: TlsMode::SelfSigned,
            tls_cert: None,
            tls_key: None,
            tls_names: Vec::new(),
            allow_insecure_remote_http: false,
            trust_proxy_headers: false,
            instances_dir: None,
            bench_dir: None,
            rpc_port_range: (25900, 25999),
            max_upload_mb: 512,
            max_world_import_mb: 8192,
            max_world_uncompressed_mb: 32768,
            metrics_interval_secs: 5,
        }
    }
}

impl PanelConfig {
    pub fn load(data_dir: &Path) -> anyhow::Result<PanelConfig> {
        let p = data_dir.join("panel.toml");
        if !p.exists() {
            let cfg = PanelConfig::default();
            std::fs::write(&p, format!("# mcrs-panel configuration (see docs/panel.md)\n{}", toml::to_string_pretty(&cfg)?))?;
            return Ok(cfg);
        }
        Ok(toml::from_str(&std::fs::read_to_string(&p)?)?)
    }

    pub fn instances_dir(&self, data_dir: &Path) -> PathBuf {
        self.instances_dir.clone().unwrap_or_else(|| data_dir.join("instances"))
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.tls == TlsMode::Off && !self.bind.ip().is_loopback() && !self.allow_insecure_remote_http {
            anyhow::bail!(
                "refusing plain HTTP on non-loopback address {} (set allow-insecure-remote-http = true only behind a TLS reverse proxy)",
                self.bind
            );
        }
        if self.tls == TlsMode::Files && (self.tls_cert.is_none() || self.tls_key.is_none()) {
            anyhow::bail!("tls = \"files\" requires tls-cert and tls-key");
        }
        anyhow::ensure!(self.rpc_port_range.0 <= self.rpc_port_range.1, "invalid rpc-port-range");
        Ok(())
    }
}

pub struct Cli {
    pub data_dir: PathBuf,
    pub bind: Option<SocketAddr>,
    pub tls: Option<TlsMode>,
    pub command: Option<String>,
    pub args: Vec<String>,
}

pub const USAGE: &str = "\
mcrs-panel — web dashboard and supervisor for Minecraft server instances

USAGE:
    mcrs-panel [--data-dir DIR] [--bind ADDR:PORT] [--tls self-signed|files|off]
    mcrs-panel reset-password <username> [--data-dir DIR]
    mcrs-panel nbt-dump <file>

OPTIONS:
    --data-dir DIR   Panel state (database, config, backups). Default: ./panel-data
    --bind ADDR      Listen address (overrides panel.toml). Default: 127.0.0.1:8601
    --tls MODE       TLS mode (overrides panel.toml). Default: self-signed
    -h, --help       Show this help
";

pub fn parse_cli(args: impl Iterator<Item = String>) -> Result<Cli, String> {
    let mut cli = Cli { data_dir: PathBuf::from("panel-data"), bind: None, tls: None, command: None, args: Vec::new() };
    let mut it = args.skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Err(USAGE.to_string()),
            "--data-dir" => cli.data_dir = it.next().ok_or("--data-dir needs a value")?.into(),
            "--bind" => cli.bind = Some(it.next().ok_or("--bind needs a value")?.parse().map_err(|e| format!("--bind: {e}"))?),
            "--tls" => {
                cli.tls = Some(match it.next().as_deref() {
                    Some("self-signed") => TlsMode::SelfSigned,
                    Some("files") => TlsMode::Files,
                    Some("off") => TlsMode::Off,
                    _ => return Err("--tls must be self-signed, files or off".into()),
                })
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{USAGE}")),
            _ if cli.command.is_none() => cli.command = Some(a),
            _ => cli.args.push(a),
        }
    }
    Ok(cli)
}
