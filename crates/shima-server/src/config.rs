//! `data/config.toml`: server settings. Written with defaults on first run.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 8420;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Address to listen on. `127.0.0.1` keeps shima private to this PC;
    /// `0.0.0.0` makes it reachable from phones and other devices on the LAN.
    pub host: IpAddr,
    pub port: u16,
    /// Extra hostnames (besides `localhost` and raw IP addresses) that browsers
    /// may use to reach the server, e.g. `["mypc.local", "mypc.tailnet.ts.net"]`.
    /// Requests with any other `Host` header are rejected (DNS-rebinding defense).
    pub allowed_hosts: Vec<String>,
    /// How long a login stays valid.
    pub session_days: u32,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_PORT,
            allowed_hosts: Vec::new(),
            session_days: 30,
        }
    }
}

const HEADER: &str = "\
# shima configuration.
#
# [server].host: 127.0.0.1 = only this PC; 0.0.0.0 = reachable from your LAN (phone etc.).
# Every device must log in. The first account can only be created from this PC.
";

impl Config {
    /// Load the config, creating it with defaults if it doesn't exist.
    pub fn load_or_create(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                let body = toml::to_string_pretty(&config)?;
                crate::storage::write_atomic_sync(path, format!("{HEADER}\n{body}").as_bytes())?;
                tracing::info!("wrote default config to {}", path.display());
                Ok(config)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}
