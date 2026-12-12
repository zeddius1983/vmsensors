//! Configuration schema and loader for `vmsensors-win` (`%ProgramData%\vmsensors\guest.toml`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use vmsensors_protocol::VIRTIO_PORT_NAME;

pub const DEFAULT_STALENESS_MS: u64 = 5000;
pub const DEFAULT_RECONNECT_MIN_MS: u64 = 500;
pub const DEFAULT_RECONNECT_MAX_MS: u64 = 5000;

/// Top-level Windows guest service configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestConfig {
    /// Virtio-serial device path (e.g. `\\.\Global\org.vmsensors.v1`).
    pub port_path: String,
    /// Clear/zero active counters if no valid frame arrives within this window (ms).
    pub staleness_ms: u64,
    /// Initial reconnect backoff delay after a transport error (ms).
    pub reconnect_min_ms: u64,
    /// Maximum reconnect backoff delay (ms).
    pub reconnect_max_ms: u64,
    /// Enable optional HWiNFO64 Custom Sensors registry export (Phase 4).
    pub hwinfo_export: bool,
}

impl Default for GuestConfig {
    fn default() -> Self {
        Self {
            port_path: format!(r"\\.\Global\{VIRTIO_PORT_NAME}"),
            staleness_ms: DEFAULT_STALENESS_MS,
            reconnect_min_ms: DEFAULT_RECONNECT_MIN_MS,
            reconnect_max_ms: DEFAULT_RECONNECT_MAX_MS,
            hwinfo_export: false,
        }
    }
}

impl GuestConfig {
    /// Returns the default config path (`%ProgramData%\vmsensors\guest.toml` on Windows).
    #[must_use]
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("vmsensors").join("guest.toml")
    }

    /// Loads configuration from `path` if provided, or falls back to default path / defaults.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let cfg = match path {
            Some(p) => {
                let raw = std::fs::read_to_string(p)
                    .with_context(|| format!("failed to read config file {}", p.display()))?;
                toml::from_str(&raw)
                    .with_context(|| format!("failed to parse TOML config {}", p.display()))?
            }
            None => {
                let default_path = Self::default_path();
                if default_path.exists() {
                    let raw = std::fs::read_to_string(&default_path).with_context(|| {
                        format!("failed to read default config {}", default_path.display())
                    })?;
                    toml::from_str(&raw).with_context(|| {
                        format!("failed to parse default config {}", default_path.display())
                    })?
                } else {
                    Self::default()
                }
            }
        };

        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates bounds and invariants.
    pub fn validate(&self) -> Result<()> {
        if self.port_path.trim().is_empty() {
            bail!("port_path must not be empty");
        }
        if self.staleness_ms < 500 {
            bail!("staleness_ms must be >= 500 (got {})", self.staleness_ms);
        }
        if self.reconnect_min_ms < 50 {
            bail!(
                "reconnect_min_ms must be >= 50 (got {})",
                self.reconnect_min_ms
            );
        }
        if self.reconnect_max_ms < self.reconnect_min_ms {
            bail!(
                "reconnect_max_ms ({}) must be >= reconnect_min_ms ({})",
                self.reconnect_max_ms,
                self.reconnect_min_ms
            );
        }
        Ok(())
    }

    #[must_use]
    pub fn staleness_duration(&self) -> Duration {
        Duration::from_millis(self.staleness_ms)
    }

    #[must_use]
    pub fn reconnect_min_duration(&self) -> Duration {
        Duration::from_millis(self.reconnect_min_ms)
    }

    #[must_use]
    pub fn reconnect_max_duration(&self) -> Duration {
        Duration::from_millis(self.reconnect_max_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = GuestConfig::default();
        cfg.validate().expect("default config should be valid");
        assert_eq!(cfg.port_path, r"\\.\Global\org.vmsensors.v1");
        assert_eq!(cfg.staleness_ms, 5000);
        assert!(!cfg.hwinfo_export);
    }

    #[test]
    fn parses_toml_overrides() {
        let raw = r#"
port_path = '\\.\Global\org.vmsensors.v1'
staleness_ms = 3000
reconnect_min_ms = 250
reconnect_max_ms = 4000
hwinfo_export = true
"#;
        let cfg: GuestConfig = toml::from_str(raw).expect("valid TOML");
        cfg.validate().expect("valid config");
        assert_eq!(cfg.port_path, r"\\.\Global\org.vmsensors.v1");
        assert_eq!(cfg.staleness_ms, 3000);
        assert_eq!(cfg.reconnect_min_ms, 250);
        assert_eq!(cfg.reconnect_max_ms, 4000);
        assert!(cfg.hwinfo_export);
    }

    #[test]
    fn rejects_invalid_backoff_bounds() {
        let cfg = GuestConfig {
            reconnect_min_ms: 2000,
            reconnect_max_ms: 500,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }
}
