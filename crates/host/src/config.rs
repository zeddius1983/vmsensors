//! Configuration schema and loader for `vmsensors-host` (`/etc/vmsensors/host.toml`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/vmsensors/host.toml";
pub const DEFAULT_SOCKET_DIR: &str = "/run/vmsensors";
pub const DEFAULT_INTERVAL_MS: u64 = 1000;
pub const DEFAULT_SOCKET_SCAN_MS: u64 = 2000;
pub const DEFAULT_WRITE_TIMEOUT_MS: u64 = 500;
pub const DEFAULT_ZENSMU_BINARY: &str = "zensmu";
pub const DEFAULT_ZENSMU_TIMEOUT_MS: u64 = 500;
pub const DEFAULT_HWMON_RESCAN_SECS: u64 = 30;

/// Top-level daemon configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostConfig {
    /// Directory watched for QEMU-bound `*.sock` files.
    pub socket_dir: PathBuf,
    /// Telemetry polling interval in milliseconds.
    pub interval_ms: u64,
    /// How frequently to scan `socket_dir` for newly started VMs (ms).
    pub socket_scan_ms: u64,
    /// Per-VM socket write timeout in milliseconds.
    pub write_timeout_ms: u64,
    /// `cpufreq` sysfs collector configuration.
    pub cpufreq: CpuFreqConfig,
    /// `zensmu` collector configuration.
    pub zensmu: ZensmuConfig,
    /// `/sys/class/hwmon` collector configuration.
    pub hwmon: HwmonConfig,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            socket_dir: PathBuf::from(DEFAULT_SOCKET_DIR),
            interval_ms: DEFAULT_INTERVAL_MS,
            socket_scan_ms: DEFAULT_SOCKET_SCAN_MS,
            write_timeout_ms: DEFAULT_WRITE_TIMEOUT_MS,
            cpufreq: CpuFreqConfig::default(),
            zensmu: ZensmuConfig::default(),
            hwmon: HwmonConfig::default(),
        }
    }
}

/// Configuration for the `/sys/devices/system/cpu/cpu*/cpufreq` collector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CpuFreqConfig {
    /// Enable reading `scaling_cur_freq` from sysfs.
    pub enabled: bool,
    /// Skip cores listed in `/sys/devices/system/cpu/nohz_full` and `isolated`.
    ///
    /// Prevents `amd-pstate-epp` / `acpi-cpufreq` sysfs reads from sending IPIs
    /// (`smp_call_function_single`) to isolated VM cores.
    pub skip_isolated: bool,
}

impl Default for CpuFreqConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            skip_isolated: true,
        }
    }
}

/// Configuration for the optional `zensmu` collector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZensmuConfig {
    /// `None` = auto-detect on `PATH`, `Some(true)` = force enable, `Some(false)` = disable.
    pub enabled: Option<bool>,
    /// Binary name or absolute path to `zensmu`.
    pub binary: String,
    /// Hard timeout per `zensmu telemetry --json` invocation in milliseconds.
    pub timeout_ms: u64,
}

impl Default for ZensmuConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            binary: DEFAULT_ZENSMU_BINARY.to_string(),
            timeout_ms: DEFAULT_ZENSMU_TIMEOUT_MS,
        }
    }
}

/// Configuration for `/sys/class/hwmon` discovery, filtering, and friendly labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HwmonConfig {
    /// Optional glob allowlist matched against sensor `id` (e.g. `"nvme*:*"`, `"nct6775:fan*"`).
    /// Empty means allow all sensors unless excluded by `deny`.
    pub allow: Vec<String>,
    /// Glob denylist matched against sensor `id`.
    pub deny: Vec<String>,
    /// Custom display labels keyed by sensor `id` (e.g. `"nct6775:fan1" = "AIO Pump"`).
    pub labels: HashMap<String, String>,
    /// How often to re-scan `/sys/class/hwmon` for added/removed chips (seconds).
    pub rescan_secs: u64,
}

impl Default for HwmonConfig {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            labels: HashMap::new(),
            rescan_secs: DEFAULT_HWMON_RESCAN_SECS,
        }
    }
}

impl HostConfig {
    /// Loads configuration from `path` if provided, or falls back to defaults.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let cfg = match path {
            Some(p) => {
                let raw = std::fs::read_to_string(p)
                    .with_context(|| format!("failed to read config file {}", p.display()))?;
                toml::from_str(&raw)
                    .with_context(|| format!("failed to parse TOML config {}", p.display()))?
            }
            None => {
                let default_path = Path::new(DEFAULT_CONFIG_PATH);
                if default_path.exists() {
                    let raw = std::fs::read_to_string(default_path).with_context(|| {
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

    /// Validates configuration bounds and glob syntax.
    pub fn validate(&self) -> Result<()> {
        if !(100..=60_000).contains(&self.interval_ms) {
            bail!(
                "interval_ms must be between 100 and 60000 (got {})",
                self.interval_ms
            );
        }
        if !(200..=60_000).contains(&self.socket_scan_ms) {
            bail!(
                "socket_scan_ms must be between 200 and 60000 (got {})",
                self.socket_scan_ms
            );
        }
        if self.write_timeout_ms == 0 {
            bail!("write_timeout_ms must be > 0");
        }
        if self.zensmu.timeout_ms == 0 {
            bail!("zensmu.timeout_ms must be > 0");
        }
        for pat in self.hwmon.allow.iter().chain(&self.hwmon.deny) {
            glob::Pattern::new(pat)
                .with_context(|| format!("invalid hwmon glob pattern: {pat:?}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toml_with_overrides() {
        let raw = r#"
socket_dir = "/tmp/vmsensors"
interval_ms = 500

[zensmu]
enabled = true
binary = "/usr/local/bin/zensmu"
timeout_ms = 400

[hwmon]
allow = ["nvme*:*", "nct6775:fan*"]
deny = ["nct6775:fan5"]
rescan_secs = 60

[hwmon.labels]
"nct6775:fan1" = "AIO Pump"
"#;

        let cfg: HostConfig = toml::from_str(raw).expect("valid TOML");
        cfg.validate().expect("valid config");
        assert_eq!(cfg.socket_dir, PathBuf::from("/tmp/vmsensors"));
        assert_eq!(cfg.interval_ms, 500);
        assert_eq!(cfg.zensmu.enabled, Some(true));
        assert_eq!(cfg.zensmu.binary, "/usr/local/bin/zensmu");
        assert_eq!(
            cfg.hwmon.labels.get("nct6775:fan1").map(String::as_str),
            Some("AIO Pump")
        );
    }

    #[test]
    fn rejects_invalid_interval() {
        let cfg = HostConfig {
            interval_ms: 10,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }
}
