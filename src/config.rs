use serde::Deserialize;
use config::Config;
use anyhow::Context;

/// Main configuration structure for Forgify
/// Loaded from config.toml at startup
#[derive(Debug, Deserialize, Clone)]
pub struct ForgeConfig {
    /// Server listen address (e.g., "0.0.0.0:8080")
    pub listen_addr: String,
    
    /// SQLite database URL (e.g., "sqlite://forge.db")
    pub database_url: String,
    
    /// Docker socket path (e.g., "/var/run/docker.sock")
    pub docker_socket: String,
    
    /// Directory for cloning and building repositories
    pub build_dir: String,
    
    /// Optional reverse proxy endpoint for configuring domains
    #[allow(dead_code)]
    pub proxy_endpoint: Option<String>,
}

/// Load configuration from config.toml file
pub fn load_config() -> anyhow::Result<ForgeConfig> {
    let cfg = Config::builder()
        .add_source(config::File::with_name("config"))
        .build()
        .context("Failed to load config.toml")?;
    
    let forge_cfg: ForgeConfig = cfg
        .try_deserialize()
        .context("Failed to deserialize config.toml")?;
    
    Ok(forge_cfg)
}
